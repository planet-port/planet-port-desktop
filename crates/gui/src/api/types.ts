export interface TransportStatus {
  primaryPort: number;
  secondaryPort: number | null;
  tcp: string; // disabled | idle | connecting | established
  relay: string | null;
}

export interface PlanetStatus {
  id: string;
  name: string;
  icon: string;
  color: string;
  type: 'official' | 'custom';
  status: string; // running | stopped
  enabled: boolean;
  online: boolean;
  nodeId: string | null;
  coreVersion: string | null;
  latencyMs: number | null;
  networkCount: number;
  port: number;
  transport: TransportStatus | null;
  tcpFallbackRelay: string | null;
}

/// GET /planets/{id} 响应(与 daemon PlanetDetail camelCase 序列化同构)
export interface PlanetDetail {
  id: string;
  name: string;
  icon: string;
  color: string;
  type: 'official' | 'custom';
  worldId: number;
  roots: string[];
  fileSize: number;
  revisionTimeMs: number;
  lastNodeId: string | null;
  source: string;
  networkCount: number;
  port: number;
  status: string;
  enabled: boolean;
  online: boolean;
  transport: TransportStatus | null;
  tcpFallbackRelay: string | null;
}

export interface RouteLine {
  target: string;
  via: string | null;
  /// daemon 侧按停用清单计算:true = 此条不装入系统路由表
  disabled?: boolean;
  /// daemon 侧按分配网段计算:true = 此条即网络自身网段,停用即切断
  /// 网络本段,详情抽屉不渲染启停开关
  ownSubnet?: boolean;
}

export interface NetworkEntry {
  planet: string;
  nwid: string;
  name: string | null;
  /// 核心/daemon 合成态:OK | REQUESTING_CONFIGURATION | ACCESS_DENIED | …
  /// | STOPPED | DISCONNECTED(断开区占位) | DEVICE_ERROR(核心 OK 但本地
  /// 设备层失败,数据面不通)
  status: string;
  conflict: string | null; // address | subnet | timeout
  type: string; // PUBLIC | PRIVATE
  mac: string;
  interface: string | null;
  mtu: number;
  assignedAddrs: string[];
  managedRoutes: RouteLine[];
  dnsServers: string[];
  /// 官方四设置之 allowManaged(off 后地址与路由全不进数据面)
  allowManaged: boolean;
  /// 官方四设置之 allowGlobal(off 后剔除公网 IP 空间的地址与路由)
  allowGlobal: boolean;
  /// 官方四设置之 allowDefault(off 仅默认路由不生效,其余托管路由照常)
  allowDefault: boolean;
  /// allowDefault 开关锁定态(一期恒 false)
  allowDefaultLocked: boolean;
  dnsMode: string; // none | network | custom
  customDns: string[];
}

export interface PeerEntry {
  planet: string;
  address: string;
  role: string; // PLANET | MOON | LEAF
  version: string | null;
  latencyMs: number | null;
  path: string | null; // null = relay
}

/// 与 Rust GuiError(serde tag=kind) 对齐
export interface GuiError {
  kind: 'offline' | 'api' | 'usage';
  status?: number;
  code?: string | null;
  message: string;
  candidates?: string[] | null;
}

export interface DaemonState {
  online: boolean;
  installed: boolean;
  /// 已装/运行中 daemon 版本(在线 /version、离线 bin --version);不可得为 null
  daemonVersion: string | null;
}

/// bundle 内嵌安装资源清单(embedded_manifest 返回;dev/未组包时为 null)。
/// daemon/cli 组件独立发版,双版本各自记录
export interface EmbeddedManifest {
  daemon: string;
  cli: string;
  target: string;
}

/// GET /identity 响应(与 daemon api_identity.rs 响应同构)
export interface IdentityInfo {
  global: { exists: boolean; nodeId: string | null };
  mode: string; // shared | independent(PUT /identity 可切换;行星运行中 409 拒绝)
  planets: Array<{ id: string; name: string; nodeId: string | null; running: boolean }>;
}
