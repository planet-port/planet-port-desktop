//! identity import 资产迁移:官方 zerotier-one 目录下 planet/网络/moons 的
//! 盘点与迁移执行。成员资格真源 = 身份 + 控制器,官方 networks.d 只是
//! netconf 缓存——迁移只取文件名作为 join 意图,不拷贝任何缓存文件。

use std::fs;
use std::path::{Path, PathBuf};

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
