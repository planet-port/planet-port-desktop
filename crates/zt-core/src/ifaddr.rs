//! 本机接口地址枚举(组播订阅用:对本机每个 IPv4 订阅 (ffffffffffff, ADI=IPv4))。

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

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
/// RUNNING 判活:断连适配器的陈旧地址不再灌 directPaths,也不再被
/// routes.rs 的自身地址判定误认(本机物理网段防护)。
#[cfg(windows)]
pub fn local_v4_by_if() -> Vec<(String, Ipv4Addr)> {
    let mut out = Vec::new();
    if let Ok(it) = getifaddrs::getifaddrs() {
        for ifa in it {
            if ifa.flags.contains(getifaddrs::InterfaceFlags::LOOPBACK)
                || !ifa.flags.contains(getifaddrs::InterfaceFlags::RUNNING)
            {
                continue;
            }
            if let IpAddr::V4(v4) = ifa.address {
                out.push((ifa.name, v4));
            }
        }
    }
    out
}

/// netmask u32 → 前缀长度。非连续掩码(如 0xFFFF00FF)无法用单一 prefix
/// 表示,按 /32 兜底:保守方向,绝不因掩码异常而误放行托管网段。
fn mask_to_prefix(mask: u32) -> u8 {
    // 全零掩码若落成 /0,contains 恒真,pathCheck 物理豁免会放行一切;
    // 按 /32(仅本地址)兜底,保持"绝不误放行"的方向
    if mask == 0 {
        return 32;
    }
    let ones = mask.count_ones();
    let contiguous = if ones == 0 { 0 } else { u32::MAX << (32 - ones) };
    if contiguous == mask {
        ones as u8
    } else {
        32
    }
}

/// 物理网卡 IPv4 连接网段(addr & netmask),排除回环与
/// EXCLUDED_IF_PREFIXES(zt/feth 等虚拟口上的"连接网段"实为 ZT 托管网段,
/// 计入会让 pathCheck 的物理豁免被托管网段自己命中,防护失效)。
/// pathCheck 物理豁免集用:目标落在这些网段内时内核连接路由优先于 ZT
/// 托管路由,探测包走物理口直发,不算隧道递归。
/// 失败返回空(与 local_ipv4s 同语义,仅影响放行判定)。
#[cfg(not(windows))]
pub fn physical_v4_nets() -> Vec<crate::config::IpNet> {
    let mut out = Vec::new();
    unsafe {
        let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut ifap) != 0 {
            return out;
        }
        let mut cur = ifap;
        while !cur.is_null() {
            let ifa = &*cur;
            // netmask 项的 sa_family 在 macOS/Linux 上可能为 0 或 AF_INET,
            // 不能按 family 过滤,只防空指针
            if !ifa.ifa_addr.is_null()
                && !ifa.ifa_netmask.is_null()
                && (ifa.ifa_flags & libc::IFF_LOOPBACK as u32) == 0
                && (*ifa.ifa_addr).sa_family as i32 == libc::AF_INET
            {
                let name = std::ffi::CStr::from_ptr(ifa.ifa_name).to_string_lossy().into_owned();
                if EXCLUDED_IF_PREFIXES.iter().any(|p| name.starts_with(p)) {
                    cur = ifa.ifa_next;
                    continue;
                }
                let a = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                let m = &*(ifa.ifa_netmask as *const libc::sockaddr_in);
                let mask = u32::from_be(m.sin_addr.s_addr);
                out.push(crate::config::IpNet {
                    addr: IpAddr::V4(Ipv4Addr::from(u32::from_be(a.sin_addr.s_addr) & mask)),
                    prefix: mask_to_prefix(mask),
                });
            }
            cur = ifa.ifa_next;
        }
        libc::freeifaddrs(ifap);
    }
    out.sort_by_key(|n| (n.addr, n.prefix));
    out.dedup();
    out
}

/// Windows 版:GetAdaptersAddresses 封装,语义与 unix 分支一致。crate 已暴露
/// netmask,取不到时按 /32 兜底(保守,绝不误放行)。
#[cfg(windows)]
pub fn physical_v4_nets() -> Vec<crate::config::IpNet> {
    let mut out = Vec::new();
    if let Ok(it) = getifaddrs::getifaddrs() {
        for ifa in it {
            if ifa.flags.contains(getifaddrs::InterfaceFlags::LOOPBACK) {
                continue;
            }
            if EXCLUDED_IF_PREFIXES.iter().any(|p| ifa.name.starts_with(p)) {
                continue;
            }
            if let IpAddr::V4(v4) = ifa.address {
                let mask = match ifa.netmask {
                    Some(IpAddr::V4(m)) => u32::from(m),
                    _ => u32::MAX,
                };
                out.push(crate::config::IpNet {
                    addr: IpAddr::V4(Ipv4Addr::from(u32::from(v4) & mask)),
                    prefix: mask_to_prefix(mask),
                });
            }
        }
    }
    out.sort_by_key(|n| (n.addr, n.prefix));
    out.dedup();
    out
}

/// directPaths / socket 池排除的接口名前缀:官方 shouldBindInterface 同款
/// (lo/zt/tun/tap/utun/feth)+ 本项目设备名前缀(pp=Linux、planet-port=
/// Windows)+ 容器/虚拟网桥/常见 VPN 口(docker/br-/veth/virbr/vmnet/wg)。
/// 后两组官方没排,但这些口上的地址会占用对端
/// ZT_PUSH_DIRECT_PATHS_MAX_PER_SCOPE_AND_FAMILY(每 scope/family 8 条、
/// 30s 窗口)的探测预算,挤掉真实 LAN 地址,属本项目超出官方的修正。
/// "pp" 会连带排除 ppp 系列,官方本不排除,但 PPP 链路上做 ZT 物理承载
/// 罕见且有害无益,接受该偏差。该常量同时被 physical_v4_nets 消费:加宽后
/// 容器/虚拟网桥网段不再进 pathCheck 物理豁免集(方向正确,已知并接受)。
const EXCLUDED_IF_PREFIXES: &[&str] = &[
    "lo", "zt", "tun", "tap", "utun", "feth", "pp", "planet-port",
    "docker", "br-", "veth", "virbr", "vmnet", "wg",
];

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
/// 仅 IPv4:Windows 通道路径仍是 v4 wildcard(逐地址绑定归三期),宣传 v6
/// 对端打不进来。Unix 二期起 directPaths 由 socket 池实际绑定地址构造,
/// 本函数保留给 Windows 分支与回落态(wildcard 池)使用。
pub fn direct_path_addrs(primary_port: u16, secondary_port: Option<u16>) -> Vec<SocketAddr> {
    let mut out = Vec::new();
    if primary_port == 0 {
        return out;
    }
    for DirectPathIface { ifname: _, addr } in direct_path_ifaces() {
        let IpAddr::V4(ip) = addr else { continue };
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

/// directPaths / socket 池的候选条目:接口名 + 该接口上的地址(v4/v6)。
/// 接口名供 Linux SO_BINDTODEVICE 绑死接口用;addr 是唯一 diff 键。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectPathIface {
    pub ifname: String,
    pub addr: IpAddr,
}

/// directPaths 候选 v6 地址的 scope 判定:收 GLOBAL + ULA(fc00::/7,
/// 官方 PSEUDOPRIVATE),排除回环/未指定/组播/链路本地(fe80::/10)/
/// IPv4 映射与兼容段/文档段。官方 Path 对 directPaths 明确不收 link-local。
/// 已知与官方 Binder 的偏差:macOS 不排 IN6_IFF_TEMPORARY(隐私临时地址),
/// libc 未稳定暴露该标志;临时地址随池绑定只影响地址数量,不影响正确性。
fn usable_direct_path_ip6(ip: Ipv6Addr) -> bool {
    let o = ip.octets();
    // 文档段 2001:db8::/32(Ipv6Addr::is_documentation 至今未稳定,手写)
    let is_documentation = o[0] == 0x20 && o[1] == 0x01 && o[2] == 0x0d && o[3] == 0xb8;
    if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() || is_documentation {
        return false;
    }
    // 链路本地 fe80::/10
    if o[0] == 0xfe && (o[1] & 0xc0) == 0x80 {
        return false;
    }
    // IPv4 映射 ::ffff:0:0/96(实为 v4,按 v4 通道走,不重复广告)
    if o[..10].iter().all(|b| *b == 0) && o[10] == 0xff && o[11] == 0xff {
        return false;
    }
    // IPv4 兼容段 ::a.b.c.d(前 12 字节全零,已废弃)
    if o[..12].iter().all(|b| *b == 0) {
        return false;
    }
    true
}

/// 本机 directPaths / socket 池候选地址集(Unix:getifaddrs 单次遍历收
/// AF_INET + AF_INET6;过滤:回环标志、EXCLUDED_IF_PREFIXES、各族 scope)。
/// 与 directPaths 广告同一数据源(spec G2:池地址与 directPaths 同源)。
/// 失败/为空返回空(调用方保留现有池与 directPaths 不动)。
#[cfg(not(windows))]
pub fn direct_path_ifaces() -> Vec<DirectPathIface> {
    let mut out = Vec::new();
    unsafe {
        let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut ifap) != 0 {
            return out;
        }
        let mut cur = ifap;
        while !cur.is_null() {
            let ifa = &*cur;
            if !ifa.ifa_addr.is_null() && (ifa.ifa_flags & libc::IFF_LOOPBACK as u32) == 0 {
                let name = std::ffi::CStr::from_ptr(ifa.ifa_name).to_string_lossy().into_owned();
                if !EXCLUDED_IF_PREFIXES.iter().any(|p| name.starts_with(p)) {
                    let entry = match (*ifa.ifa_addr).sa_family as i32 {
                        libc::AF_INET => {
                            let a = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                            let ip = Ipv4Addr::from(u32::from_be(a.sin_addr.s_addr));
                            usable_direct_path_ip(ip)
                                .then_some(DirectPathIface { ifname: name, addr: IpAddr::V4(ip) })
                        }
                        libc::AF_INET6 => {
                            let a = &*(ifa.ifa_addr as *const libc::sockaddr_in6);
                            // in6_addr 三平台均为 16 字节 union,按 [u8; 16] 整块
                            // 读,绕开 sa.rs 里 Darwin/glibc/winsock 的字段名分叉
                            // (解引用由外层 unsafe 块覆盖,内层再包一层会触发 unused_unsafe)
                            let bytes: [u8; 16] =
                                *(&a.sin6_addr as *const libc::in6_addr as *const [u8; 16]);
                            let ip = Ipv6Addr::from(bytes);
                            usable_direct_path_ip6(ip)
                                .then_some(DirectPathIface { ifname: name, addr: IpAddr::V6(ip) })
                        }
                        _ => None,
                    };
                    if let Some(e) = entry {
                        out.push(e);
                    }
                }
            }
            cur = ifa.ifa_next;
        }
        libc::freeifaddrs(ifap);
    }
    out.sort_unstable_by(|a, b| (&a.addr, &a.ifname).cmp(&(&b.addr, &b.ifname)));
    // 个别平台(macOS 多标志条目)会对同 (addr, ifname) 重复返回,池 diff 与
    // 逐地址绑定直接消费本 Vec,去重消除歧义
    out.dedup();
    out
}

/// Windows 版:GetAdaptersAddresses(getifaddrs crate)封装,语义与 unix
/// 分支一致;RUNNING 判活(断连适配器的陈旧地址不入池/不入 directPaths)。
#[cfg(windows)]
pub fn direct_path_ifaces() -> Vec<DirectPathIface> {
    let mut out = Vec::new();
    if let Ok(it) = getifaddrs::getifaddrs() {
        for ifa in it {
            if ifa.flags.contains(getifaddrs::InterfaceFlags::LOOPBACK)
                || !ifa.flags.contains(getifaddrs::InterfaceFlags::RUNNING)
            {
                continue;
            }
            if EXCLUDED_IF_PREFIXES.iter().any(|p| ifa.name.starts_with(p)) {
                continue;
            }
            let entry = match ifa.address {
                IpAddr::V4(ip) => usable_direct_path_ip(ip).then_some(DirectPathIface {
                    ifname: ifa.name.clone(),
                    addr: IpAddr::V4(ip),
                }),
                IpAddr::V6(ip) => usable_direct_path_ip6(ip).then_some(DirectPathIface {
                    ifname: ifa.name.clone(),
                    addr: IpAddr::V6(ip),
                }),
            };
            if let Some(e) = entry {
                out.push(e);
            }
        }
    }
    out.sort_unstable_by(|a, b| (&a.addr, &a.ifname).cmp(&(&b.addr, &b.ifname)));
    out.dedup();
    out
}
