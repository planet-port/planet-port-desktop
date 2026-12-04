use crate::client::{CliError, Client};
use crate::cmd::{planet_label, resolve_single};
use crate::output::{fmt_value, print_json};
use clap::Subcommand;
use planet_port_api::endpoints;
use planet_port_api::types::{ApiError, NetworkEntry};
use serde_json::{json, Value};

/// 变更类回执:文本带 planet 落点 `name(id) 200 join OK`(定位链②③生效时
/// 用户看不到目标,回执必须自报家门;落点拿不到时退化为 `200 join OK`),
/// -j 输出真实响应体
fn ok(client: &Client, verb: &str, planet: &Option<String>, json: bool, body: &Value) {
    if json {
        print_json(body);
        return;
    }
    match planet_label(client, planet) {
        Some(label) => println!("{label} 200 {verb} OK"),
        None => println!("200 {verb} OK"),
    }
}

/// 204 空响应体(deorbit/remove)在 -j 下代以 {"result":"ok"},消除 null
fn body_or_ok(v: Value) -> Value {
    if v.is_null() {
        json!({ "result": "ok" })
    } else {
        v
    }
}

pub fn join(client: &Client, nwid: &str, planet: &Option<String>, json: bool) -> Result<(), CliError> {
    let resp = client.post_empty(&endpoints::network_join(nwid, planet.as_deref()))?;
    ok(client, "join", planet, json, &resp);
    Ok(())
}

/// 网络断开:脱离网络但保留本地配置与名字快照,join 可恢复;彻底删除走 remove
pub fn leave(client: &Client, nwid: &str, planet: &Option<String>, json: bool) -> Result<(), CliError> {
    // 无显式 --planet 时按 nwid 跨行星唯一定位:只挂在一个 planet 上就直接
    // 离开(零参数用法定向到唯一落点),挂多个 planet 则 409 列候选要求
    // 显式指定——同一个网络在不同 planet 上是不同成员,不能替用户挑。
    // 非法 nwid 与名字输入不在此路径解析,透传 daemon 维持原报错。
    let planet = match planet {
        Some(p) => Some(p.clone()),
        None => resolve_local_planet(client, nwid)?,
    };
    let resp = client.post_empty(&endpoints::network_leave(nwid, planet.as_deref()))?;
    ok(client, "leave", &planet, json, &resp);
    Ok(())
}

/// 网络彻底删除:在网先脱离,清除全部本地记录(含断开记忆),列表不再显示
pub fn remove(client: &Client, nwid: &str, planet: &Option<String>, json: bool) -> Result<(), CliError> {
    // 与 leave 同款跨行星唯一定位:零参数用法定向到唯一落点
    let planet = match planet {
        Some(p) => Some(p.clone()),
        None => resolve_local_planet(client, nwid)?,
    };
    let resp = body_or_ok(client.delete(&endpoints::network_remove(nwid, planet.as_deref()))?);
    ok(client, "remove", &planet, json, &resp);
    Ok(())
}

/// 跨行星解析本地记录的落点 planet(leave/remove 共用):唯一命中返回其 id;未挂返回 None
/// (透传 daemon 报 404);多行星同挂 409 networkAmbiguous 列候选。
fn resolve_local_planet(client: &Client, nwid: &str) -> Result<Option<String>, CliError> {
    let norm = match norm_nwid(nwid) {
        Ok(n) => n,
        Err(_) => return Ok(None),
    };
    let v = client.get_json(&endpoints::networks(None))?;
    let rows: Vec<NetworkEntry> = serde_json::from_value(
        v.get("networks").cloned().unwrap_or(Value::Null),
    )
    .unwrap_or_default();
    let hits: Vec<&NetworkEntry> = rows.iter().filter(|n| n.nwid == norm).collect();
    match hits.as_slice() {
        [] => Ok(None),
        [one] => Ok(Some(one.planet.clone())),
        many => {
            let names = crate::cmd::query::planet_names(client);
            Err(CliError::Api(
                409,
                ApiError {
                    error: "networkAmbiguous".into(),
                    message: format!(
                        "network \"{}\" joined on {} planets; pass --planet to pick one",
                        norm,
                        many.len()
                    ),
                    candidates: Some(
                        many.iter()
                            .map(|n| crate::cmd::query::planet_display(&names, &n.planet))
                            .collect(),
                    ),
                },
            ))
        }
    }
}

/// 本项目旧 key → 现行等价 key(报错时提示反向映射)。zerotier-cli 的
/// allowDefault/allowManaged 已是本项目原生 key,不再映射
fn legacy_key_hint(k: &str) -> Option<&'static str> {
    match k {
        "routeViaZeroTier" => Some("allowDefault"),
        "allowDNS" => Some("dnsMode"),
        _ => None,
    }
}

const VALID_KEYS: &str = "allowManaged, allowGlobal, allowDefault, routesDisabled, dnsMode, customDns, alias";

pub fn set(
    client: &Client,
    nwid: &str,
    values: &[String],
    planet: &Option<String>,
    json: bool,
) -> Result<(), CliError> {
    if values.is_empty() {
        return Err(CliError::Usage(
            "set requires at least one key=value (allowManaged, allowGlobal, allowDefault, dnsMode, customDns, alias)".into(),
        ));
    }
    let mut body = serde_json::Map::new();
    for v in values {
        let (k, val) = v
            .split_once('=')
            .ok_or_else(|| CliError::Usage(format!("expected key=value, got \"{v}\"")))?;
        match k {
            // 官方三设置(0|1);routeViaZeroTier 为 allowDefault 的兼容别名,
            // 请求体统一发新键
            "allowDefault" | "allowManaged" | "allowGlobal" | "routeViaZeroTier" => {
                if !matches!(val, "0" | "1") {
                    return Err(CliError::Usage(format!(
                        "{k} must be 0|1, got \"{val}\""
                    )));
                }
                let key = if k == "routeViaZeroTier" { "allowDefault" } else { k };
                body.insert(key.into(), json!(val == "1"));
            }
            // 按条停用清单,全量替换:值为 JSON 数组 [{"target":"a.b.c.d/p","via":"ip"|null},...]
            "routesDisabled" => {
                let parsed: Result<Vec<serde_json::Value>, _> = serde_json::from_str(val);
                let Ok(list) = parsed else {
                    return Err(CliError::Usage(format!(
                        "routesDisabled must be a JSON array of {{target, via}}, got \"{val}\""
                    )));
                };
                body.insert(k.into(), json!(list));
            }
            "dnsMode" => {
                if !matches!(val, "none" | "network" | "custom") {
                    return Err(CliError::Usage(format!(
                        "dnsMode must be none|network|custom, got \"{val}\""
                    )));
                }
                body.insert(k.into(), json!(val));
            }
            "customDns" => {
                let list: Vec<String> = val.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
                body.insert(k.into(), json!(list));
            }
            // 空串即清除(daemon 侧 trim 后转 None)
            "alias" => {
                body.insert(k.into(), json!(val.trim()));
            }
            _ => {
                return Err(match legacy_key_hint(k) {
                    Some(h) => CliError::Usage(format!(
                        "unknown key \"{k}\"; ZeroTier's {k} ≈ \"{h}\" here; valid: {VALID_KEYS}"
                    )),
                    None => CliError::Usage(format!(
                        "unknown key \"{k}\"; valid: {VALID_KEYS}"
                    )),
                });
            }
        }
    }
    let resp = client.post_json(&endpoints::network_set(nwid, planet.as_deref()), &Value::Object(body))?;
    ok(client, "set", planet, json, &resp);
    Ok(())
}

/// `alias <nwid|name> [name]`:设/清网络显示别名(优先于控制器名展示;
/// 与 `set <nwid> alias=...` 同一 daemon 通道)。缺省或空名 = 清除,
/// 回落控制器名。定位同 get:合法 nwid 直用,否则按当前显示名解析
pub fn alias(
    client: &Client,
    nwid: &str,
    name: &Option<String>,
    planet: &Option<String>,
    json: bool,
) -> Result<(), CliError> {
    let pid = resolve_single(client, planet)?;
    let hit = find_network(client, nwid, &pid)?;
    // trim 后空串即清除(daemon 转 None)
    let alias = name.as_deref().map(str::trim).unwrap_or("");
    let body = json!({ "alias": alias });
    let resp = client.post_json(
        &endpoints::network_set(&hit.nwid, planet.as_deref()),
        &body,
    )?;
    ok(client, "alias", planet, json, &resp);
    Ok(())
}

/// 网络号归一化:容忍 0x 前缀与缺省前导零,统一为 16 位小写 hex
fn norm_nwid(s: &str) -> Result<String, CliError> {
    let t = s.trim();
    let hex = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t);
    u64::from_str_radix(hex, 16)
        .map(|v| format!("{v:016x}"))
        .map_err(|_| CliError::Usage(format!("invalid network id \"{s}\" (expect hex digits)")))
}

/// 取单个已加入网络的 NetworkEntry(dump/get/network show 共用);
/// 定位同 daemon resolve_nwid:合法 nwid(0x 容错)直用,否则按网络名
/// (不区分大小写)在该 planet 已加入的网络中解析,同名多条 409 列候选;
/// 未加入 → 镜像 daemon 的 404 networkNotFound
pub(crate) fn find_network(
    client: &Client,
    nwid: &str,
    pid: &str,
) -> Result<NetworkEntry, CliError> {
    let raw = nwid.trim().to_string();
    // 合法 nwid 才归一化;名字输入(含空格/CJK)norm_nwid 必然失败,先判形再走名字路径
    let norm = norm_nwid(&raw).ok();
    let v = client.get_json(&endpoints::networks(Some(pid)))?;
    let rows: Vec<NetworkEntry> = serde_json::from_value(
        v.get("networks").cloned().unwrap_or(Value::Null),
    )
    .unwrap_or_default();
    if let Some(nwid) = norm {
        if let Some(hit) = rows.iter().find(|n| n.nwid == nwid) {
            return Ok(hit.clone());
        }
    }
    let hits: Vec<&NetworkEntry> = rows
        .iter()
        .filter(|n| n.name.as_deref().is_some_and(|name| name.eq_ignore_ascii_case(&raw)))
        .collect();
    match hits.as_slice() {
        [one] => Ok((*one).clone()),
        [] => Err(CliError::Api(
            404,
            ApiError {
                error: "networkNotFound".into(),
                message: format!("network \"{raw}\" not found (by id or name)"),
                candidates: None,
            },
        )),
        many => Err(CliError::Api(
            409,
            ApiError {
                error: "networkAmbiguous".into(),
                message: format!("network name \"{raw}\" matches {} networks", many.len()),
                candidates: Some(
                    many.iter()
                        .map(|n| format!("{} ({})", n.nwid, n.name.clone().unwrap_or_default()))
                        .collect(),
                ),
            },
        )),
    }
}

/// `get <nwid> <key>`:读单个配置值,脚本友好;key 取 NetworkEntry 的
/// camelCase 字段名,未知 key 报 Usage 列全量合法 key
pub fn get(
    client: &Client,
    nwid: &str,
    key: &str,
    planet: &Option<String>,
    json: bool,
) -> Result<(), CliError> {
    const VALID: &str = "nwid, name, status, conflict, type, mac, mtu, assignedAddrs, managedRoutes, dnsServers, allowManaged, allowGlobal, allowDefault, allowDefaultLocked, dnsMode, customDns";
    let pid = resolve_single(client, planet)?;
    let n = find_network(client, nwid, &pid)?;
    let v = serde_json::to_value(&n).map_err(|e| CliError::Io(e.to_string()))?;
    let val = v.get(key).cloned().ok_or_else(|| {
        match legacy_key_hint(key) {
            Some(h) => CliError::Usage(format!(
                "unknown key \"{key}\"; ZeroTier's {key} ≈ \"{h}\" here; valid: {VALID}"
            )),
            None => CliError::Usage(format!("unknown key \"{key}\"; valid: {VALID}")),
        }
    })?;
    if json {
        print_json(&val);
    } else {
        println!("{}", fmt_value(&val));
    }
    Ok(())
}

pub fn orbit(
    client: &Client,
    moon_id: &str,
    seed: &str,
    planet: &Option<String>,
    json: bool,
) -> Result<(), CliError> {
    let body = json!({ "seed": seed });
    let resp = client.post_json(&endpoints::moon_orbit(moon_id, planet.as_deref()), &body)?;
    ok(client, "orbit", planet, json, &resp);
    Ok(())
}

pub fn deorbit(client: &Client, moon_id: &str, planet: &Option<String>, json: bool) -> Result<(), CliError> {
    let resp = client.delete(&endpoints::moon_deorbit(moon_id, planet.as_deref()))?;
    ok(client, "deorbit", planet, json, &body_or_ok(resp));
    Ok(())
}

pub fn dump(client: &Client, planet: &Option<String>, json: bool) -> Result<(), CliError> {
    // 文本模式:/dump 纯文本明细(daemon 生成)。
    // -j:结构化拼装(planet 概要 + networks + peers + events 各取自现有
    // JSON 端点),不再把整段文本包成 JSON 字符串(jq 不可用)
    if !json {
        let s = client.get_text(&endpoints::dump(planet.as_deref()))?;
        println!("{s}");
        return Ok(());
    }
    let pid = resolve_single(client, planet)?;
    let detail = client.get_json(&endpoints::planet(&pid))?;
    let networks = client
        .get_json(&endpoints::networks(Some(&pid)))?
        .get("networks")
        .cloned()
        .unwrap_or_else(|| json!([]));
    let peers = client
        .get_json(&endpoints::peers(Some(&pid)))?
        .get("peers")
        .cloned()
        .unwrap_or_else(|| json!([]));
    let events = client
        .get_json(&endpoints::events(Some(&pid), 10, None))?
        .get("events")
        .cloned()
        .unwrap_or_else(|| json!([]));
    print_json(&json!({
        "planet": detail.get("planet").cloned().unwrap_or(Value::Null),
        "networks": networks,
        "peers": peers,
        "events": events,
    }));
    Ok(())
}

#[derive(Subcommand)]
pub enum MoonCmd {
    /// Import a .moon file
    Import { source: String },
}

pub fn run_moon(
    client: &Client,
    cmd: &MoonCmd,
    planet: &Option<String>,
    json: bool,
) -> Result<(), CliError> {
    match cmd {
        MoonCmd::Import { source } => {
            let body = json!({ "source": source });
            let resp = client.post_json(&endpoints::moons(planet.as_deref()), &body)?;
            if json {
                print_json(&resp);
            } else {
                println!("201 moon import OK");
            }
            Ok(())
        }
    }
}
