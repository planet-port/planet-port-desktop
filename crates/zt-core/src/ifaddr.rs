//! 本机接口地址枚举(组播订阅用:对本机每个 IPv4 订阅 (ffffffffffff, ADI=IPv4))。

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

/// 非回环接口上的全部 IPv4(去重升序)。枚举失败返回空(仅影响组播接收,不致命)。
///
/// Unix 用 libc::getifaddrs(仅 Unix 提供);Windows 无该 API,用 `getifaddrs`
/// crate(crates.io,MIT,内部走 GetAdaptersAddresses),语义一致。
#[cfg(not(windows))]
pub fn local_ipv4s() -> Vec<Ipv4Addr> {
    let mut out = Vec::new();
    unsafe {
        let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut ifap) != 0 {
            return out;
        }
        let mut cur = ifap;
        while !cur.is_null() {
            let ifa = &*cur;
            if !ifa.ifa_addr.is_null()
                && (ifa.ifa_flags & libc::IFF_LOOPBACK as u32) == 0
                && (*ifa.ifa_addr).sa_family as i32 == libc::AF_INET
            {
                let a = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                out.push(Ipv4Addr::from(u32::from_be(a.sin_addr.s_addr)));
            }
            cur = ifa.ifa_next;
        }
        libc::freeifaddrs(ifap);
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// (接口名, IPv4) 对(排除回环),托管路由防护用:macOS 判定目标网段是否
/// 覆盖其它接口上的本机地址,Linux/全平台判定 via 是否为本机自身地址。
/// 与 local_ipv4s 同源遍历,多取 ifa_name。
#[cfg(not(windows))]
pub fn local_v4_by_if() -> Vec<(String, Ipv4Addr)> {
    let mut out = Vec::new();
    unsafe {
        let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut ifap) != 0 {
            return out;
        }
        let mut cur = ifap;
        while !cur.is_null() {
            let ifa = &*cur;
            if !ifa.ifa_addr.is_null()
                && (ifa.ifa_flags & libc::IFF_LOOPBACK as u32) == 0
                && (*ifa.ifa_addr).sa_family as i32 == libc::AF_INET
            {
                let name = std::ffi::CStr::from_ptr(ifa.ifa_name).to_string_lossy().into_owned();
                let a = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                out.push((name, Ipv4Addr::from(u32::from_be(a.sin_addr.s_addr))));
            }
            cur = ifa.ifa_next;
        }
        libc::freeifaddrs(ifap);
    }
    out
}

/// Windows 版:GetAdaptersAddresses 封装,过滤回环后取全部 IPv4。
/// 失败返回空(仅影响组播接收,不致命),与 Unix 分支语义一致。
#[cfg(windows)]
pub fn local_ipv4s() -> Vec<Ipv4Addr> {
    let mut out = Vec::new();
    if let Ok(it) = getifaddrs::getifaddrs() {
        for ifa in it {
            if ifa.flags.contains(getifaddrs::InterfaceFlags::LOOPBACK) {
                continue;
            }
            if let IpAddr::V4(v4) = ifa.address {
                out.push(v4);
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// Windows 版 (接口名, IPv4):GetAdaptersAddresses 封装,语义与 unix 的
/// local_v4_by_if 一致(via_is_self 的网关成员判定需要按接口名比对)。
#[cfg(windows)]
pub fn local_v4_by_if() -> Vec<(String, Ipv4Addr)> {
    let mut out = Vec::new();
    if let Ok(it) = getifaddrs::getifaddrs() {
        for ifa in it {
            if ifa.flags.contains(getifaddrs::InterfaceFlags::LOOPBACK) {
                continue;
            }
            if let IpAddr::V4(v4) = ifa.address {
                out.push((ifa.name, v4));
            }
        }
    }
    out
}

/// directPaths 排除的接口名前缀:官方 shouldBindInterface 同款(lo/zt/tun/
/// tap/utun/feth)+ 本项目设备名前缀(pp=Linux、planet-port=Windows)。
/// "pp" 会连带排除 ppp 系列,官方本不排除,但 PPP 链路上做 ZT 物理承载
/// 罕见且有害无益,接受该偏差。
const EXCLUDED_IF_PREFIXES: &[&str] = &["lo", "zt", "tun", "tap", "utun", "feth", "pp", "planet-port"];

/// directPaths 候选地址的 scope 判定:官方 Binder 只收 PRIVATE/SHARED/
/// PSEUDOPRIVATE/GLOBAL。is_global_ipv4 的反选集(回环/私网/链路本地/
/// 组播/文档段/广播/未指定)恰好是 GLOBAL 的近似,并集即官方接受集。
fn usable_direct_path_ip(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    let shared_100_64 = o[0] == 100 && (o[1] & 0xC0) == 64; // CGNAT(SHARED)
    ip.is_private() || shared_100_64 || crate::transport::is_global_ipv4(ip)
}

/// 灌给核心 directPaths 的本机地址集(带绑定端口;去重升序)。
///
/// 官方 OneService 30s Binder refresh 同款行为:clear 后逐地址 add。
/// 仅 IPv4:本层 socket 全为 v4 wildcard,宣传 v6 地址对端打不进来
/// (二期逐地址绑定 socket 池时一并补)。
pub fn direct_path_addrs(primary_port: u16, secondary_port: Option<u16>) -> Vec<SocketAddr> {
    let mut out = Vec::new();
    if primary_port == 0 {
        return out;
    }
    for (ifname, ip) in local_v4_by_if() {
        if EXCLUDED_IF_PREFIXES.iter().any(|p| ifname.starts_with(p)) {
            continue;
        }
        if !usable_direct_path_ip(ip) {
            continue;
        }
        out.push(SocketAddr::new(IpAddr::V4(ip), primary_port));
        if let Some(sp) = secondary_port {
            if sp != 0 {
                out.push(SocketAddr::new(IpAddr::V4(ip), sp));
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}
