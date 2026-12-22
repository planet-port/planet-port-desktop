//! planet 注册表:已导入 planet 的持久化清单(`<config_dir>/registry.json`)。
//! 仅在发生变更(import 等,Task 3 起)时写盘;启动时若文件缺失/损坏按空注册表处理。

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use zt_core::{IpNet, ManagedRoute};

/// daemon 级身份模式:Shared = 所有 planet 共享 config 根的全局身份
/// (identity.public/secret,缺省);Independent = 每 planet 用各自
/// dataDir 内的独立身份。全局开关,不按 planet 单独设置。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IdentityMode {
    #[default]
    Shared,
    Independent,
}

/// 一条已导入的 planet 记录
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryEntry {
    /// worldId 十进制字符串,作为对外 id
    pub id: String,
    pub world_id: u64,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
    /// file | url …(导入来源;官方/自定义判定不看来源,按 worldId 见
    /// api_planet::planet_kind)
    pub source: String,
    /// 各根稳定端点("ip:port"),来自导入时解析的 world(Task 3 起填充)
    #[serde(default)]
    pub roots: Vec<String>,
    pub file_size: u64,
    pub revision_time_ms: u64,
    pub imported_at_ms: u64,
    /// 上次运行时的节点 id(十字节 hex);不在线时对外不下发
    #[serde(default)]
    pub last_node_id: Option<String>,
    /// 该 planet 实例的数据目录(绝对路径)
    pub data_dir: std::path::PathBuf,
    /// 实例 zerotier-one 监听端口
    pub port: u16,
    /// 端口是否用户显式指定(启动迁移不改写显式端口;旧文件缺省 false)
    #[serde(default)]
    pub port_explicit: bool,
    /// TCP 兜底 relay("ip:port",指向官方 tcp-proxy 部署);None=禁用
    #[serde(default)]
    pub tcp_fallback_relay: Option<String>,
    pub running: bool,
    /// 持久启用开关:禁用后即使有网络也不运行,join 报 planetDisabled。
    /// 与 running(实际运行登记)正交;旧文件可能残留 manualStop 字段,
    /// serde 忽略未知键,自然淘汰
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// nwid hex → 本地网络配置
    #[serde(default)]
    pub net_local: HashMap<String, NetLocal>,
    /// nwid hex → 断开网络记忆(connect/join 恢复;leave 连此区一并清除)。
    /// 旧字段名 netDisabled(alias 兼容读取,写盘即淘汰)
    #[serde(default, alias = "netDisabled")]
    pub net_detached: HashMap<String, NetDetached>,
    #[serde(default)]
    pub moons: Vec<MoonRecord>,
    /// 该 planet 当前占用的 feth 设备名(dev 端);启动清扫孤儿用,
    /// 优雅退出/teardown 时清空
    #[serde(default)]
    pub ifaces: Vec<String>,
}

/// 一条被用户停用的托管路由。匹配键与 RouteApplier 的差分识别键
/// (target, via) 同构:控制器改 target/via 即视为新条目、恢复启用。
/// 存规范化字符串(net_set 入口解析 IP/前缀后回写),registry 可读且
/// 匹配侧纯字符串比较
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisabledRoute {
    /// "a.b.c.d/p"(地址经 IpAddr 解析回写,前缀裸数字)
    pub target: String,
    /// 网关地址字符串;直连(on-link)路由为 None
    pub via: Option<String>,
}

/// 公网 IP 空间判定(口径与 ZT 核心 InetAddress 及三移动端一致):
/// 私网 10/8、172.16/12、192.168/16,CGNAT 100.64/10,环回、链路本地、
/// 组播/保留、未指定视为非公网;v6 仅 ULA/链路本地/环回/组播/未指定非公网
pub(crate) fn is_global_net(n: &IpNet) -> bool {
    match n.addr {
        std::net::IpAddr::V4(a) => {
            let o = a.octets();
            let (p, q) = (o[0], o[1]);
            if p == 0 || p == 10 || p == 127 || p >= 224 { return false; }
            if p == 172 && (16..=31).contains(&q) { return false; }
            if p == 192 && q == 168 { return false; }
            if p == 169 && q == 254 { return false; }
            if p == 100 && (64..=127).contains(&q) { return false; }
            true
        }
        std::net::IpAddr::V6(a) => {
            let o = a.octets();
            if o[0] & 0xfe == 0xfc { return false; }                    // fc00::/7
            if o[0] == 0xfe && o[1] & 0xc0 == 0x80 { return false; }    // fe80::/10
            if o[0] == 0xff { return false; }                           // ff00::/8
            !o[..15].iter().all(|&b| b == 0)                            // ::/::1
        }
    }
}

/// 单个网络的本地配置(route/dns 策略)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetLocal {
    /// 官方四设置之 allowManaged:off → 地址与路由全不进数据面(网络仍 join)
    #[serde(default = "default_true")]
    pub allow_managed: bool,
    /// 官方四设置之 allowGlobal:off → 剔除公网 IP 空间的地址与路由
    #[serde(default)]
    pub allow_global: bool,
    /// 官方四设置之 allowDefault(旧名 routeViaZeroTier)。off 仅默认路由
    /// 不生效,其余托管路由照常(官方语义;旧版 off 全清为已废弃行为)
    #[serde(default, alias = "routeViaZeroTier")]
    pub allow_default: bool,
    /// "none" | "network" | "custom"
    pub dns_mode: String,
    pub custom_dns: Vec<String>,
    /// 网络名缓存:netconf 到名即更新(远端改名跟随),条目删除(leave)
    /// 随本结构清除;STOPPED/DISCONNECTED/netconf 无名时兜底展示,避免
    /// 名称回退成 nwid(2026-11-24 口径;两者为两区占位行状态词)
    #[serde(default)]
    pub cached_name: Option<String>,
    /// 用户自定义别名(显示优先于控制器名/缓存名;CLI set/alias 命令
    /// 维护)。随本结构迁移(断开保留)、leave 清除
    #[serde(default)]
    pub alias: Option<String>,
    /// 按条停用的托管路由清单(全量由 set 端点维护;匹配键 target+via
    /// 全等,见 DisabledRoute)。断网/重启保留,leave 随本结构清除
    #[serde(default)]
    pub routes_disabled: Vec<DisabledRoute>,
}

/// 网段匹配键归一化:地址主机位按前缀归零(IPv4/IPv6 各自掩码,跨族 false)。
/// 停用清单与托管路由双侧同归一,控制器/用户输入的表达差异(如
/// "10.9.3.4/16" vs "10.9.0.0/16")在比较处消解
fn same_subnet(a: &IpNet, b: &IpNet) -> bool {
    if a.prefix != b.prefix {
        return false;
    }
    match (a.addr, b.addr) {
        (std::net::IpAddr::V4(x), std::net::IpAddr::V4(y)) => {
            let p = u32::from(a.prefix).min(32);
            let m = if p == 0 { 0 } else { u32::MAX << (32 - p) };
            u32::from(x) & m == u32::from(y) & m
        }
        (std::net::IpAddr::V6(x), std::net::IpAddr::V6(y)) => {
            let p = u128::from(a.prefix).min(128);
            let m = if p == 0 { 0 } else { u128::MAX << (128 - p) };
            u128::from(x) & m == u128::from(y) & m
        }
        _ => false,
    }
}

pub(crate) fn parse_cidr(s: &str) -> Option<IpNet> {
    let (addr, prefix) = s.split_once('/')?;
    Some(IpNet { addr: addr.parse().ok()?, prefix: prefix.parse().ok()? })
}

/// target 是否为网络自身网段(主机位归零后与 assigned 各自归零网段全等,
/// 复用 same_subnet 归一口径)。投影为 RouteLine.ownSubnet(替代旧「首条
/// 下标」启发式):停用它即切断网络本段,故三层锁定——GUI 该行开关开启且
/// 禁用、set 入口拒绝其进停用清单、effective_routes 豁免逐条停用过滤
pub(crate) fn is_own_subnet(target: &IpNet, assigned: &[IpNet]) -> bool {
    assigned.iter().any(|a| same_subnet(a, target))
}

impl NetLocal {
    /// 该条托管路由是否被用户单独停用(via 全等 + target 网段归一后全等)
    pub fn route_is_disabled(&self, r: &ManagedRoute) -> bool {
        let via = r.via.map(|v| v.to_string());
        self.routes_disabled.iter().any(|d| {
            d.via == via
                && parse_cidr(&d.target).map(|t| same_subnet(&t, &r.target)).unwrap_or(false)
        })
    }

    /// 实际生效的 managed routes:四级过滤 managed→global→default→逐条停用。
    /// 本段网段豁免逐条停用:历史遗留条目与控制器改分配地址后「原可停用
    /// 路由变成本段网段」的残留,若仍按清单过滤,GUI 锁定开启而数据面
    /// 实际停用,口径分裂。sink 的 on_net_config 与 set 端点的即时重放共用本口径
    pub fn effective_routes(&self, routes: &[ManagedRoute], assigned: &[IpNet]) -> Vec<ManagedRoute> {
        if !self.allow_managed { return Vec::new(); }
        routes.iter().filter(|r| {
            if !self.allow_global && is_global_net(&r.target) { return false; }
            if !self.allow_default && r.target.prefix == 0 { return false; }
            is_own_subnet(&r.target, assigned) || !self.route_is_disabled(r)
        }).cloned().collect()
    }

    /// 实际生效的分配地址(allowManaged/allowGlobal 同口径)
    pub fn effective_assigned(&self, assigned: &[IpNet]) -> Vec<IpNet> {
        if !self.allow_managed { return Vec::new(); }
        if self.allow_global { return assigned.to_vec(); }
        assigned.iter().filter(|a| !is_global_net(a)).cloned().collect()
    }
}

/// 断开网络的记忆条目(disconnect 时自 net_local 迁入,connect/join 迁回):
/// 恢复所需的本地配置 + 断开时的名字快照(仅 DISCONNECTED 占位行展示用,
/// 恢复后动态字段以控制器下发为准)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetDetached {
    pub local: NetLocal,
    /// 断开时核心快照里的网络名;核心不在(stopped 态断开)则 None
    #[serde(default)]
    pub name: Option<String>,
    /// 断开原因(用户断开为 None)。网段冲突自动断开时填冲突级别
    /// ("subnet"/"address"),DISCONNECTED 占位行据此带 conflict 字段,
    /// UI 才能在断开态解释「为什么开不起来」
    #[serde(default)]
    pub block_reason: Option<String>,
}

/// 一条已 orbit/缓存的 moon 记录
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoonRecord {
    pub moon_id: String,
    #[serde(default)]
    pub seed: Option<u64>,
    pub source: String,
    pub cached_at_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Registry {
    #[serde(default)]
    pub planets: Vec<RegistryEntry>,
    /// daemon 级身份模式;save 恒写此字段,缺字段仅见于旧格式文件(load 迁移)
    #[serde(default)]
    pub identity_mode: IdentityMode,
}

/// serde 缺省:enabled 恒为 true(旧格式文件无此字段 → 未禁用)
fn default_true() -> bool {
    true
}

impl Registry {
    /// 读取 `<dir>/registry.json`;文件缺失或内容非法 → 空注册表(不报错、不覆盖写)
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("registry.json");
        let bytes = match fs::read(&path) {
            Ok(b) => b,
            Err(_) => return Self::default(),
        };
        let v: serde_json::Value = match serde_json::from_slice(&bytes) {
            Ok(v) => v,
            Err(_) => return Self::default(),
        };
        let mode_missing = v.get("identityMode").is_none();
        let mut reg: Self = serde_json::from_value(v).unwrap_or_else(|_| Self::default());
        // 旧格式迁移(identityMode 缺失):planets 空或 config 根已有全局
        // 身份 → Shared(缺省语义);否则 → Independent——老 planet 各持
        // dataDir 独立身份,按 Independent 保持节点地址不变,不隐式换地址。
        if mode_missing {
            reg.identity_mode = if reg.planets.is_empty() || dir.join("identity.secret").exists() {
                IdentityMode::Shared
            } else {
                IdentityMode::Independent
            };
        }
        reg
    }

    /// 原子写盘:tmp → rename(同 zt-core StateStore 模式);Task 3 起的变更端点调用
    #[allow(dead_code)]
    pub fn save(&self, dir: &Path) -> io::Result<()> {
        let path = dir.join("registry.json");
        let tmp = path.with_extension("json.tmp");
        let bytes = serde_json::to_vec_pretty(self)?;
        fs::write(&tmp, bytes)?;
        if let Err(e) = fs::rename(&tmp, &path) {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        Ok(())
    }
}

#[cfg(test)]
mod official_filter_tests {
    use super::*;
    use std::net::IpAddr;
    use std::str::FromStr;

    fn ipnet(s: &str) -> IpNet {
        let (a, p) = s.split_once('/').unwrap();
        IpNet { addr: IpAddr::from_str(a).unwrap(), prefix: p.parse().unwrap() }
    }

    fn route(target: &str, via: Option<&str>) -> ManagedRoute {
        ManagedRoute { target: ipnet(target),
            via: via.map(|v| IpAddr::from_str(v).unwrap()), metric: 0 }
    }

    fn nl(allow_managed: bool, allow_global: bool, allow_default: bool) -> NetLocal {
        NetLocal { allow_managed, allow_global, allow_default, dns_mode: "none".into(),
            custom_dns: vec![], cached_name: None, alias: None, routes_disabled: vec![] }
    }

    // off 语义修正:仅跳默认路由,其余照常(官方 allowDefault)
    #[test]
    fn allow_default_off_keeps_non_default_routes() {
        let n = nl(true, true, false);
        let got = n.effective_routes(&[route("0.0.0.0/0", None), route("::/0", Some("fd00::1")),
                                       route("10.0.0.0/24", Some("10.0.0.1"))], &[]);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].target, ipnet("10.0.0.0/24"));
    }

    #[test]
    fn allow_global_off_filters_global_space() {
        let n = nl(true, false, true);
        let got = n.effective_routes(&[route("8.8.8.0/24", Some("10.0.0.1")), route("10.0.0.0/24", None)], &[]);
        assert_eq!(got.len(), 1);
        let addrs = n.effective_assigned(&[ipnet("10.0.0.5/24"), ipnet("8.8.8.8/32")]);
        assert_eq!(addrs, vec![ipnet("10.0.0.5/24")]);
    }

    #[test]
    fn allow_managed_off_clears_both() {
        let n = nl(false, true, true);
        assert!(n.effective_routes(&[route("10.0.0.0/24", None)], &[]).is_empty());
        assert!(n.effective_assigned(&[ipnet("10.0.0.5/24")]).is_empty());
    }

    #[test]
    fn global_classification_matches_zt_core() {
        for s in ["100.64.0.1/10", "127.0.0.1/8", "169.254.1.1/16", "224.0.0.1/4",
                  "fd00::1/8", "fe80::1/10", "::1/128", "ff02::1/8"] {
            assert!(!is_global_net(&ipnet(s)), "{s}");
        }
        for s in ["1.1.1.1/32", "172.32.0.1/12", "2001:db8::1/64"] {
            assert!(is_global_net(&ipnet(s)), "{s}");
        }
    }

    #[test]
    fn legacy_route_via_key_migrates_via_alias() {
        let json = r#"{"routeViaZeroTier":true,"dnsMode":"none","customDns":[]}"#;
        let n: NetLocal = serde_json::from_str(json).unwrap();
        assert!(n.allow_default);
        assert!(n.allow_managed);
        assert!(!n.allow_global);
    }

    #[test]
    fn disabled_matches_target_via_after_normalization() {
        let mut n = nl(true, true, true);
        n.routes_disabled = vec![DisabledRoute { target: "172.16.1.0/24".into(), via: Some("10.0.0.1".into()) },
                                 DisabledRoute { target: "10.9.0.0/16".into(), via: None }];
        let got = n.effective_routes(&[route("172.16.1.0/24", Some("10.0.0.1")),
                                       route("172.16.1.0/24", None),
                                       route("10.9.3.4/16", None),
                                       route("10.0.0.0/24", None)], &[]);
        assert_eq!(got.len(), 2);   // 直连 172.16.1.0/24 与 10.0.0.0/24 留存
    }
}
