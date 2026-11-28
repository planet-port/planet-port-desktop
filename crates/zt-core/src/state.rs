//! dataStore 对象 ↔ 落盘文件。语义平移 Android NodeRuntime.stateFile:
//! identity 落 data_dir 根(独立)或注入的全局身份目录(identity_dir);
//! moon/peer/netconf 按 planet worldId 分目录;
//! planet 重定向到注入文件(get)/根下 planet(put 回写)。
//!
//! # 架构红线
//!
//! - 本模块只在核心回调 glue(state_get/state_put)内被调用:禁止 panic/unwrap,
//!   失败以返回值表达;identity.secret 与 planet 落盘必须 0600(Windows 无
//!   POSIX 权限位,权限收敛由数据目录 ACL 承担,代码层跳过);
//! - 每 Node 的 StateStore 独立目录,节点间不得共享(隔离红线,见 POC3)。
//!   该红线限定 world 数据(moons/peers/networks/planet);identity 目录是
//!   例外:daemon shared 模式下跨节点共享同一全局身份,其首启生成由 daemon
//!   侧 runtime_gate 串行化。

use std::fs;
use std::io;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

pub struct StateStore {
    root: PathBuf,
    /// Some = identity 落注入的全局身份目录;None = 落 root(data_dir 根,独立身份)
    identity_dir: Option<PathBuf>,
    world_dir: PathBuf,
    planet_in: PathBuf,
}

impl StateStore {
    /// planet_in 必填:node 启动即校验 planet 文件可读,StateStore 不再处理未注入分支。
    pub fn new(
        root: PathBuf,
        world_id: u64,
        planet_in: PathBuf,
        identity_dir: Option<PathBuf>,
    ) -> Self {
        let world_dir = root.join(world_id.to_string());
        Self { root, identity_dir, world_dir, planet_in }
    }

    /// 返回 None = 未知对象(get/put 各按错误码上报)。
    fn file_for(&self, obj: zt_obj, id: &[u64; 2]) -> Option<PathBuf> {
        use zt_obj::*;
        match obj {
            IdentityPublic => Some(
                self.identity_dir
                    .clone()
                    .unwrap_or_else(|| self.root.clone())
                    .join("identity.public"),
            ),
            IdentitySecret => Some(
                self.identity_dir
                    .clone()
                    .unwrap_or_else(|| self.root.clone())
                    .join("identity.secret"),
            ),
            // get 读注入的 planet 副本(start 已保证存在);put 回写根下 planet
            PlanetGet => Some(self.planet_in.clone()),
            PlanetPut => Some(self.root.join("planet")),
            Moon => Some(self.world_dir.join(format!("moons.d/{:016x}.moon", id[0]))),
            Peer => Some(self.world_dir.join(format!("peers.d/{:010x}.peer", id[0]))),
            NetworkConfig => Some(self.world_dir.join(format!("networks.d/{:016x}.conf", id[0]))),
        }
    }

    /// peers.d 里缓存的全部对端地址(文件名 10 位十六进制 = 40 位 ZT 地址)。
    /// 供启动时主动 contact:核心对缓存 peer 是懒加载(有流量才 getPeer 装载
    /// 并 HELLO 历史端点),重启方主动触碰可立即教会幸存方自己的新映射,
    /// 不用等幸存方旧路径过期(243s)后重新 WHOIS。枚举失败返回空(非致命)。
    pub fn cached_peer_addrs(&self) -> Vec<u64> {
        let dir = self.world_dir.join("peers.d");
        let Ok(entries) = fs::read_dir(&dir) else { return Vec::new() };
        entries
            .filter_map(|e| e.ok())
            .filter_map(|e| {
                let stem = e.file_name().into_string().ok()?;
                let stem = stem.strip_suffix(".peer")?;
                u64::from_str_radix(stem, 16).ok()
            })
            .filter(|&a| a != 0)
            .collect()
    }

    /// 返回字节数;未找到 -1;IO 错误 -2。buffer 为 NULL 时仅探测大小。
    ///
    /// # Safety
    /// `buf` 为 NULL 或指向可写 `cap` 字节的缓冲;`id` 指向 2 个 u64。
    pub unsafe fn get(&self, obj: zt_obj, id: &[u64; 2], buf: *mut u8, cap: usize) -> isize {
        let Some(f) = self.file_for(obj, id) else { return -2 };
        let data = match fs::read(&f) {
            Ok(d) => d,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return -1,
            Err(_) => return -2,
        };
        if buf.is_null() {
            return data.len() as isize;
        }
        let n = data.len().min(cap);
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), buf, n); }
        n as isize
    }

    /// len == -1 表示删除。返回 0 成功,-1 失败。
    ///
    /// # Safety
    /// `len > 0` 时 `data` 须指向至少 `len` 字节可读内存。
    pub unsafe fn put(
        &self,
        obj: zt_obj,
        id: &[u64; 2],
        data: *const u8,
        len: isize,
        secure: bool,
    ) -> isize {
        let Some(f) = self.file_for(obj, id) else { return -1 };
        if len == -1 {
            let _ = fs::remove_file(&f);
            return 0;
        }
        if data.is_null() || len < 0 {
            return -1;
        }
        let bytes = unsafe { std::slice::from_raw_parts(data, len as usize) };
        // peer 记录做端点合并(见 merge_peer_record):核心在链路死亡时刻的
        // 保存只带 0 条路径,直接落盘会把上一次的好端点抹掉,重启后启动
        // contact 就无端点可试,只能等幸存方 243s 路径过期后重新 WHOIS
        let bytes_owned;
        let bytes = if obj == zt_obj::Peer {
            let old = fs::read(&f).unwrap_or_default();
            bytes_owned = merge_peer_record(&old, bytes);
            bytes_owned.as_slice()
        } else {
            bytes
        };
        if let Some(p) = f.parent() {
            let _ = fs::create_dir_all(p);
        }
        let tmp = f.with_extension("tmp");
        if fs::write(&tmp, bytes).is_err() {
            return -1;
        }
        if fs::rename(&tmp, &f).is_err() {
            let _ = fs::remove_file(&tmp);
            return -1;
        }
        // identity.secret(与 secure 标记)收紧为 0600;Windows 无 POSIX 权限位,
        // 收敛由数据目录 ACL 承担,代码层跳过
        #[cfg(unix)]
        if secure {
            let _ = fs::set_permissions(&f, fs::Permissions::from_mode(0o600));
        }
        #[cfg(not(unix))]
        let _ = secure;
        0
    }
}

/// 把 C 枚举收敛为 store 内部对象种类(node.rs 的 glue 里做数值映射)。
#[allow(non_camel_case_types)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum zt_obj { IdentityPublic, IdentitySecret, PlanetGet, PlanetPut, Moon, Peer, NetworkConfig }

// ===== peer 缓存端点合并 =====
//
// 核心 serializeForCache 只写「当前」路径:链路死亡时刻的保存(关停析构、
// 周期任务逐出死 peer)带着 0 条路径,直接落盘会把上一次的好端点抹掉。
// 端点一旦丢,重启后的启动 contact 无端点可试,全网恢复退回「幸存方
// 243s 路径过期 + WHOIS」的分钟级等待。故 put(Peer) 时做端点并集,
// 让端点知识只增不丢(有界)。

/// peer 缓存记录固定头长:版本标记 1 + identity(address 5 + 类型 1 + 公钥
/// 64 + 私钥长度 1 = 71)+ 协议/版本 4×u16 = 80;随后 u16 路径数与变长路径段。
/// 与核心 Peer::serializeForCache / Identity::serialize / InetAddress::serialize
/// 的格式逐字节对齐
const PEER_HEAD_LEN: usize = 80;
/// 合并保留的路径上限:真实 peer 同时 1-4 条,历史端点只作重启试探用,
/// 8 条足够覆盖 NAT 端点多样性,又不让陈旧端点无限堆积
const PEER_MERGE_PATH_CAP: usize = 8;

/// 单条 InetAddress 序列化段长度;None = 记录损坏。类型字节:0(空段 1 字节)、
/// 0x01/0x02(保留地址,7)、0x04(v4,7)、0x06(v6,19)、0x03(变长,3+u16)
fn peer_path_len(b: &[u8]) -> Option<usize> {
    match *b.first()? {
        0 => Some(1),
        0x01 | 0x02 | 0x04 if b.len() >= 7 => Some(7),
        0x06 if b.len() >= 19 => Some(19),
        0x03 if b.len() >= 3 => {
            let l = u16::from_be_bytes([b[1], b[2]]) as usize + 3;
            (b.len() >= l).then_some(l)
        }
        _ => None,
    }
}

/// 拆出(固定头, 各路径字节段);头不含路径数 u16,重打包时另写。
/// None = 记录损坏
fn split_peer_paths(rec: &[u8]) -> Option<(&[u8], Vec<&[u8]>)> {
    if rec.len() < PEER_HEAD_LEN + 2 || rec[0] != 2 {
        return None;
    }
    let n = u16::from_be_bytes([rec[PEER_HEAD_LEN], rec[PEER_HEAD_LEN + 1]]) as usize;
    let mut paths = Vec::with_capacity(n);
    let mut p = PEER_HEAD_LEN + 2;
    for _ in 0..n {
        let l = peer_path_len(rec.get(p..)?)?;
        paths.push(rec.get(p..p + l)?);
        p += l;
    }
    (p == rec.len()).then_some((&rec[..PEER_HEAD_LEN], paths))
}

/// 端点并集:incoming(本次保存,最新)在前,旧文件里没有的端点补后,
/// 截到上限后重打包。任一侧解析失败按 incoming 原样返回(fail-open,
/// 不因合并逻辑阻断核心的正常落盘)
fn merge_peer_record(old: &[u8], incoming: &[u8]) -> Vec<u8> {
    let Some((head, new_paths)) = split_peer_paths(incoming) else {
        return incoming.to_vec();
    };
    let old_paths = match split_peer_paths(old) {
        Some((_, ps)) => ps,
        None => Vec::new(),
    };
    let mut merged: Vec<&[u8]> = new_paths.clone();
    for p in old_paths {
        if merged.len() >= PEER_MERGE_PATH_CAP {
            break;
        }
        if !merged.contains(&p) {
            merged.push(p);
        }
    }
    if merged.len() == new_paths.len() {
        return incoming.to_vec();
    }
    let mut out = Vec::with_capacity(PEER_HEAD_LEN + 2 + merged.iter().map(|p| p.len()).sum::<usize>());
    out.extend_from_slice(head);
    out.extend_from_slice(&(merged.len() as u16).to_be_bytes());
    for p in merged {
        out.extend_from_slice(p);
    }
    out
}
