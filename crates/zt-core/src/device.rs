//! 设备层门面:按平台选择实现。公共 API 由两侧保持一致(见 device_unix/
//! device_win 模块头),daemon 只依赖本模块 re-export 的类型与函数。
// 子模块文件与本门面同在 src/ 根(Rust 2018 下需 #[path] 显式指路)。
#[cfg(windows)]
#[path = "arp.rs"]
mod arp;
#[cfg(windows)]
#[path = "device_win.rs"]
mod device_win;
#[cfg(not(windows))]
#[path = "device_unix.rs"]
mod device_unix;

#[cfg(windows)]
pub use device_win::*;
#[cfg(not(windows))]
pub use device_unix::*;

/// 网络设备名按 nwid 确定派生,启停/重启不变,供防火墙规则与排障按名
/// 引用:Linux/Windows 后缀取 nwid 后 8 位 hex(16 位全段放不进 unix
/// IFNAMSIZ);macOS feth 单元号是内核硬约束——须纯十进制且 ≤9999
/// (字母 EINVAL、5 位以上数值 ENXIO,实测 2026-11-29)。双轨映射:
/// 后 4 位 hex 恰好全数字(如 …8318)则照用字符串,含字母时降级为
/// 尾 16 位数值 mod 10000。前缀 macOS feth(tun-rs 强制)/ Linux pp
/// (与官方 zt 系隔离)/ Windows planet-port(维持既有格式,仅归拢到
/// 本函数)。
pub fn iface_name_of(nwid: u64) -> String {
    let hex = format!("{nwid:016x}");
    if cfg!(target_os = "macos") {
        let tail = &hex[12..];
        if tail.bytes().all(|b| b.is_ascii_digit()) {
            format!("feth{tail}")
        } else {
            format!("feth{:04}", (nwid & 0xFFFF) % 10000)
        }
    } else if cfg!(target_os = "windows") {
        format!("planet-port{hex}")
    } else {
        format!("pp{}", &hex[8..])
    }
}

/// 目标设备名当前是否已被占用(unix 用 if_nametoindex;探测是确定性
/// 命名的撞名兜底前提——macOS SIOCIFCREATE 对已存在名会静默复用)
#[cfg(not(windows))]
pub(crate) fn iface_exists(name: &str) -> bool {
    // 设备名是纯 hex 派生串,含内嵌 NUL 只可能是上游 bug,按不存在处理
    match std::ffi::CString::new(name) {
        // SAFETY: if_nametoindex 只读内核接口表,c 指针 NUL 结尾且在调用期间有效
        Ok(c) => unsafe { libc::if_nametoindex(c.as_ptr()) != 0 },
        Err(_) => false,
    }
}
