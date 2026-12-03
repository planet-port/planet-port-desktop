//! planet 注册表:已导入 planet 的持久化清单(`<config_dir>/registry.json`)。
//! 仅在发生变更(import 等,Task 3 起)时写盘;启动时若文件缺失/损坏按空注册表处理。

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use zt_core::ManagedRoute;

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

/// 单个网络的本地配置(route/dns 策略)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetLocal {
    /// 默认 true:managed 路由经 ZeroTier 虚拟接口下发
    pub route_via_zero_tier: bool,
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

impl NetLocal {
    /// 该条托管路由是否被用户单独停用(target/via 全等)
    pub fn route_is_disabled(&self, r: &ManagedRoute) -> bool {
        let via = r.via.map(|v| v.to_string());
        self.routes_disabled.iter().any(|d| {
            d.target == format!("{}/{}", r.target.addr, r.target.prefix) && d.via == via
        })
    }

    /// 实际生效的 managed routes:总开关 off → 全清;on → 剔除停用清单
    /// 命中项。sink 的 on_net_config 与 set 端点的即时重放共用本口径
    pub fn effective_routes(&self, routes: &[ManagedRoute]) -> Vec<ManagedRoute> {
        if !self.route_via_zero_tier {
            return Vec::new();
        }
        routes.iter().filter(|r| !self.route_is_disabled(r)).cloned().collect()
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
