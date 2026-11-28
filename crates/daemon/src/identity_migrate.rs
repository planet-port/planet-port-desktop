//! identity import 资产迁移:官方 zerotier-one 目录下 planet/网络/moons 的
//! 盘点与迁移执行。成员资格真源 = 身份 + 控制器,官方 networks.d 只是
//! netconf 缓存——迁移只取文件名作为 join 意图,不拷贝任何缓存文件。

use serde_json::{json, Value};

use std::fs;
use std::path::{Path, PathBuf};

use crate::api_net::join_on_planet;
use crate::api_planet::register_planet_bytes;
use crate::state::AppState;

type ApiErr = (axum::http::StatusCode, axum::Json<planet_port_api::types::ApiError>);

/// 扫官方 `<dir>/networks.d/<nwid>.conf` 文件名 → nwid(小写 16 位 hex,
/// 排序)。目录缺失 → 空表;不合式的文件名跳过(官方客户端不会产出,
/// 防的是用户手放的杂物)。
pub fn scan_networks(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(dir.join("networks.d"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|ent| {
            let name = ent.file_name();
            let name = name.to_str()?;
            let stem = name.strip_suffix(".conf")?;
            if stem.len() == 16 && stem.chars().all(|c| c.is_ascii_hexdigit()) {
                Some(stem.to_lowercase())
            } else {
                None
            }
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// moons.d 候选:moon_id 解析失败/非 moon 文件以 None 保留在列表里,
/// 回执如实标注跳过而不是静默丢弃。
pub struct MoonCandidate {
    pub path: PathBuf,
    pub moon_id: Option<String>,
}

/// 扫官方 `<dir>/moons.d/*.moon`;parse_world 判定 WorldKind::Moon 的记
/// 16 位 hex moon_id,其余(损坏/半写/planet 误放)记 None。
pub fn scan_moons(dir: &Path) -> Vec<MoonCandidate> {
    let mut out: Vec<MoonCandidate> = fs::read_dir(dir.join("moons.d"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|ent| {
            let path = ent.path();
            let is_moon_ext = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("moon"));
            if !is_moon_ext {
                return None;
            }
            let moon_id = fs::read(&path)
                .ok()
                .and_then(|b| crate::world::parse_world(&b).ok())
                .filter(|w| w.kind == crate::world::WorldKind::Moon)
                .map(|w| format!("{:016x}", w.world_id));
            Some(MoonCandidate { path, moon_id })
        })
        .collect();
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// ApiErr → 人话消息(迁移回执逐项标注失败原因用)
fn err_msg(e: &ApiErr) -> String {
    e.1.message.clone()
}

/// 迁移段执行(正式导入在门闩释放后调用;身份/模式已就位):
/// a. planet 登记/复用 → b. 逐网络 join → c. 逐 moon 导入。
/// 单项失败记录结果继续,不阻塞其余项、不影响身份段已成功的事实。
pub async fn run(st: &AppState, secret_path: &Path) -> Value {
    let dir = secret_path.parent().unwrap_or_else(|| Path::new("")).to_path_buf();
    // a. planet:官方目录的 planet 文件缺失即没有可迁移的 planet,
    // 网络/moons 亦无从挂靠,直接回执 none
    let Some(op) = crate::api_identity::official_planet_info(secret_path) else {
        return json!({
            "planet": {"action": "none", "reason": "noPlanetFile"},
            "networks": [],
            "moons": [],
        });
    };
    let world_id = op["worldId"].as_u64().unwrap_or(0);
    // 锁纪律:短临界区取 id 即放,不跨 join 的 await
    let existing_pid: Option<String> = {
        let reg = st.registry.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        reg.planets.iter().find(|e| e.world_id == world_id).map(|e| e.id.clone())
    };
    let (pid, planet_receipt) = match existing_pid {
        Some(pid) => {
            let receipt = json!({"action": "reused", "id": pid});
            (pid, receipt)
        }
        None => {
            let path = op["path"].as_str().unwrap_or_default().to_string();
            let registered = (|| -> Result<(String, String), String> {
                let bytes = fs::read(&path).map_err(|e| e.to_string())?;
                let info = crate::world::parse_world(&bytes).map_err(|e| e.to_string())?;
                let name = if op["official"].as_bool().unwrap_or(false) {
                    "official".to_string()
                } else {
                    format!("official-{world_id}")
                };
                let id = register_planet_bytes(st, &bytes, &info, Some(&name), None)
                    .map_err(|e| err_msg(&e))?;
                Ok((id, name))
            })();
            match registered {
                Ok((id, name)) => {
                    st.events.push(
                        &id,
                        "planetImported",
                        &format!("planet \"{name}\" imported (identity migration)"),
                    );
                    let receipt = json!({"action": "registered", "id": id, "name": name});
                    (id, receipt)
                }
                Err(e) => {
                    return json!({
                        "planet": {"action": "failed", "reason": e},
                        "networks": [],
                        "moons": [],
                    });
                }
            }
        }
    };
    // b. 网络:不拷 networks.d conf(那是 netconf 缓存),join 让控制器重拉
    let mut networks: Vec<Value> = Vec::new();
    for nwid in scan_networks(&dir) {
        let Ok(nwid_u) = u64::from_str_radix(&nwid, 16) else { continue };
        let result = match join_on_planet(st, &pid, nwid_u).await {
            Ok(true) => "already".to_string(),
            Ok(false) => "joined".to_string(),
            Err(e) => format!("failed: {}", err_msg(&e)),
        };
        networks.push(json!({"nwid": nwid, "result": result}));
    }
    // c. moons:文件直接落该 planet dataDir 的 moons.d + registry 清单,
    // 不经 REST 的运行中校验——moon 落盘真源是 StateStore 路径,planet
    // 未运行也可导入,下次启动生效
    let mut moons: Vec<Value> = Vec::new();
    let (data_dir, planet_world_id, existing) = {
        let reg = st.registry.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(e) = reg.planets.iter().find(|e| e.id == pid) else {
            return json!({"planet": planet_receipt, "networks": networks, "moons": moons});
        };
        (e.data_dir.clone(), e.world_id, e.moons.clone())
    };
    for c in scan_moons(&dir) {
        let Some(mid_str) = c.moon_id else {
            moons.push(json!({"file": c.path, "result": "failed: unparseable moon file"}));
            continue;
        };
        if existing.iter().any(|m| m.moon_id == mid_str) {
            moons.push(json!({"moonId": mid_str, "result": "already"}));
            continue;
        }
        let mid_u = match u64::from_str_radix(&mid_str, 16) {
            Ok(v) => v,
            Err(e) => {
                moons.push(json!({"moonId": mid_str, "result": format!("failed: {e}")}));
                continue;
            }
        };
        let result = (|| -> Result<(), String> {
            let bytes = fs::read(&c.path).map_err(|e| e.to_string())?;
            let dest = crate::api_misc::moon_file(&data_dir, planet_world_id, mid_u);
            let parent = dest.parent().ok_or("非法 moon 路径")?;
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            fs::write(&dest, &bytes).map_err(|e| e.to_string())?;
            let mut reg = st.registry.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(e) = reg.planets.iter_mut().find(|e| e.id == pid) {
                e.moons.push(crate::registry::MoonRecord {
                    moon_id: mid_str.clone(),
                    seed: None,
                    source: "file".into(),
                    cached_at_ms: std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_millis() as u64,
                });
                if let Err(e) = reg.save(&st.config_dir) {
                    eprintln!("[migrate] registry 写盘失败: {e}");
                }
            }
            Ok(())
        })();
        let result = match result {
            Ok(()) => "imported".to_string(),
            Err(e) => format!("failed: {e}"),
        };
        moons.push(json!({"moonId": mid_str, "result": result}));
    }
    st.events.push(&pid, "identityMigrated", "official assets migrated");
    json!({"planet": planet_receipt, "networks": networks, "moons": moons})
}
