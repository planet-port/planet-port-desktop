//! NodeHandle:uptr 还原、6 必填回调 glue、驱动线程、命令通道、new/delete。
//!
//! 线程模型:单一驱动线程串行调用全部 process*(poll UDP fd + 唤醒管道),
//! 回调出口通道(frame/event/netcfg)也在此线程消费并转发给 sink,
//! 从而保证"回调数据 → sink"与 process* 同线程,无需对 Node 加锁。
//!
//! # 架构红线
//!
//! - 回调 glue 只做「拷贝 + channel send」,绝不直接调 sink、不回调 Node 方法;
//! - 全部 sink 调用(on_event/on_net_config/on_frame/local_ipv4s)只发生在
//!   驱动线程,且以 catch_unwind 包裹:sink panic 不许穿越驱动线程/FFI;
//! - FrameOut(核心→设备,sink 写设备)与 FrameIn(设备→核心,
//!   processVirtualNetworkFrame)两条通道方向不可混用;
//! - 关停硬顺序:running=false → 唤醒 poll → Cmd::Stop → join 驱动线程
//!   → join TCP 隧道线程 → ZT_Node_delete → drop Inner(join 必须先于
//!   delete,否则悬垂);
//! - `networks()/peers()` 等查询返回的核心缓冲必须用
//!   `ZT_Node_freeQueryResult` 释放(本模块内完成,不外借指针);
//! - FFI 边界禁 panic/unwrap;对端应答通道断开一律转 `NodeError`,不炸进程。
//!
//! FFI 约束:回调内禁 panic(不 unwrap、不索引越界)、不跨 FFI 保存 Rust 引用;
//! 同一 Node 的 process* 串行由驱动线程单线程保证;
//! ZT_Node_delete 前必须先 join 驱动线程(见 shutdown)。
//!
//! # 平台分叉(仅驱动机制,语义逐行对等)
//!
//! 1. 唤醒:Unix 用 CLOEXEC 管道(wake_wr/wake_rd + poll);Windows 用 mpsc
//!    `Sender<u8>`/`Receiver<u8>` + `recv_timeout`(等价 poll 阻塞语义)。
//! 2. UDP:Unix 是「非阻塞 socket + poll 排空」;Windows 是「阻塞 socket +
//!    读超时 + 独立读线程」——`recv_from` → `udp_rx` 通道(包携带来源
//!    socket 的 local_socket 值三元组)→ 唤醒驱动线程,驱动线程每圈
//!    `try_recv` 排空;读线程忽略 WSAECONNRESET(此前 send 到某地址收到
//!    ICMP port-unreachable 后下一次 recv 必报,ZeroTier 官方同款)。
//!    主口之外还有副口通道(UDP 受限网络降级):Unix 副口整组进动态 poll
//!    数组;Windows 副口有独立读线程(own 开关独立于主 running,换绑时单独停旧
//!    拉新;主开关 running=false 一并停两个读线程)。副口换绑/收发全部在
//!    驱动线程,Inner 的 secondary/pool 无需加锁。
//! 3. TCP 隧道线程(run_tcp_tunnel,平台无关):relay 配置后即 spawn,与
//!    驱动线程经 TcpCmd/TcpUp 双向通道互通;只持通道端点、唤醒闭包克隆与
//!    running Arc,绝不触 Inner 指针。收包经通道回驱动线程按 localSocket=-1
//!    喂核心(G6 官方语义,keepalive 随之走全部 UDP socket)。状态机
//!    (tcp_state)仅驱动线程读写。
//! 4. localSocket:Unix = socket fd(`as_raw_fd()`,池内每 socket 一值);
//!    Windows = SOCKET 句柄值(`as_raw_socket()`,收发同一底层 socket,读
//!    线程侧句柄值为 `try_clone` 复制件)。
//! 5. `multicastSubscribe` 的 ADI 形参在 Win32 绑定下是 `c_ulong`(32 位)。

#[cfg(not(windows))]
use std::fs::File;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
#[cfg(not(windows))]
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
#[cfg(windows)]
use std::os::windows::io::AsRawSocket;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
#[cfg(windows)]
use std::sync::mpsc::RecvTimeoutError;
use std::sync::mpsc::{channel, sync_channel, Receiver, Sender, SyncSender};
use std::sync::Mutex;
use std::sync::Arc;
use std::thread::JoinHandle;
#[cfg(windows)]
use std::time::Duration;

use crate::config::{NetConfig, NetConfigOp, NodeEvent, NodeParams, NodeSink};
use crate::device::{FrameIn, FrameInTx};
use crate::sa;
use crate::state::{zt_obj, StateStore};
use crate::transport::{self, TransportInfo, TcpTunnelState};
use zt_sys as zt;

/// 物理 recv 缓冲:ZT_MAX_PHYSPAYLOAD + ZT_MAX_HEADROOM
const PHY_BUF: usize = (zt::ZT_MAX_PHYSPAYLOAD + zt::ZT_MAX_HEADROOM) as usize;
/// 组播订阅扫描周期(ms)
const MCAST_SCAN_MS: i64 = 5000;
/// 设备健康巡检周期(ms):驱动线程以此节拍回调 sink.on_tick
const HEALTH_TICK_MS: i64 = 10_000;
/// poll 单次阻塞上限(ms)
#[cfg(not(windows))]
const POLL_MAX_MS: i32 = 500;
/// 唤醒等待上限(ms):Windows 无 poll,recv_timeout 等价原 poll 阻塞上限
#[cfg(windows)]
const WAKE_MAX_MS: i64 = 500;
/// UDP 读线程 socket 读超时(ms):读线程借此周期性检查 running,保证可被关停
/// (Windows 阻塞 recv_from 无 poll,必须以短超时换取停机响应)
#[cfg(windows)]
const UDP_READ_TIMEOUT_MS: u64 = 50;

/// 启动 contact 探针的 USER_MESSAGE typeId("ztprobe")。核心对该 verb 的接收
/// 处理只调 peer->received() 并上抛事件(未知 typeId 被本层 on_event 忽略),
/// 无副作用;取一眼认得出的值便于在抓包/日志里区分
const CONTACT_PROBE_TYPE_ID: u64 = u64::from_be_bytes(*b"ztprobe0");

/// 睡眠唤醒判定阈值:实际醒来时刻晚于 poll/recv_timeout 预期终点这么多
/// 即视为系统睡过(官方 OneService 同款 10s)
const WAKE_DETECT_MS: i64 = 10_000;

/// 主动 contact 缓存对端:sendUserMessage 走 Switch::send,内部 getPeer
/// 触发缓存装载+对历史端点发 HELLO,无路径时还会向根发 WHOIS,两条重发现
/// 路径一次全占。启动时与睡眠唤醒后各调用一次;须在驱动线程(或驱动线程
/// 尚未 spawn 的 start 调用线程)执行,与 process* 串行。
///
/// # Safety
/// `node` 须为有效 ZT_Node 且后续无并发 process*。
unsafe fn contact_cached_peers(node: *mut zt::ZT_Node, store: &StateStore) {
    for addr in store.cached_peer_addrs() {
        unsafe {
            zt::ZT_Node_sendUserMessage(
                node,
                std::ptr::null_mut(),
                addr,
                CONTACT_PROBE_TYPE_ID,
                std::ptr::null(),
                0,
            )
        };
    }
}

/// 发给驱动线程的串行命令(与 process* 同线程执行,天然互斥)。
///
/// 除 Stop 外均携带 `Sender<Result<(), NodeError>>` 应答端:驱动线程执行完
/// 核心 C 调用后回报真实 rc,调用方才能把错误返回给上层(而非一律 Ok)。
pub(crate) enum Cmd {
    Join(u64, Sender<Result<(), NodeError>>),
    Leave(u64, Sender<Result<(), NodeError>>),
    Orbit(u64, u64, Sender<Result<(), NodeError>>),
    Deorbit(u64, Sender<Result<(), NodeError>>),
    /// 热更新 TCP 兜底 relay(None = 停用)。驱动线程执行,与 tick 状态机及
    /// relay/tcp_state 的既有读写同线程互斥
    SetRelay(Option<String>, Sender<Result<(), NodeError>>),
    Stop,
}

#[derive(Debug)]
pub enum NodeError {
    DataStoreFailed(String),
    InvalidArg(String),
    Io(std::io::Error),
}

impl std::fmt::Display for NodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NodeError::DataStoreFailed(m) => write!(f, "dataStore 失败: {m}"),
            NodeError::InvalidArg(m) => write!(f, "参数无效: {m}"),
            NodeError::Io(e) => write!(f, "IO 错误: {e}"),
        }
    }
}

impl std::error::Error for NodeError {}

/// 核心 rc -> Result;非 OK 时把真实错误码报给调用方(不再吞成 Ok)。
fn rc_to_err(what: &str, rc: zt::ZT_ResultCode) -> Result<(), NodeError> {
    if rc == zt::ZT_ResultCode_ZT_RESULT_OK {
        return Ok(());
    }
    Err(NodeError::InvalidArg(format!("{what} 返回错误码 {rc}")))
}

/// ZT_ResultCode 只有 100..1000 区间是 FATAL(核心不可继续用);1000+ 是
/// 单次调用的普通错误(如 NETWORK_NOT_FOUND),丢弃该次输入即可,节点仍可用。
fn is_fatal_rc(rc: zt::ZT_ResultCode) -> bool {
    (100..1000).contains(&(rc as i32))
}

/// 对端信任层级角色(ZT_PeerRole)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerRole {
    Leaf,
    Moon,
    Planet,
}

/// 到某对端的一条物理路径快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerPath {
    pub addr: std::net::SocketAddr,
    /// 未过期且有收包记录(`expired == 0 && lastReceive != 0`)
    pub active: bool,
    /// 核心标记的 trusted path(trustedPathId 非零)
    pub trusted: bool,
}

/// 单个对端快照(`ZT_Node_peers` 查询结果的 Rust 拷贝,不持有核心内存)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerInfo {
    pub address: u64,
    pub role: PeerRole,
    /// 远端版本三元组;任一分量 <0(未知)即 None
    pub version: Option<(i32, i32, i32)>,
    /// 最近测得的延迟毫秒;核心报告 <0(未知)即 None
    pub latency_ms: Option<i64>,
    pub paths: Vec<PeerPath>,
}

impl PeerInfo {
    /// 从 ZT_Peer 拷贝(查询结果指针随时可能被 free,必须立即深拷)。
    ///
    /// # Safety
    /// `p` 必须指向核心刚返回、尚未释放的有效 `ZT_Peer`。
    pub(crate) unsafe fn from_zt(p: &zt::ZT_Peer) -> Self {
        let version = (p.versionMajor >= 0 && p.versionMinor >= 0 && p.versionRev >= 0)
            .then_some((p.versionMajor, p.versionMinor, p.versionRev));
        let latency_ms = (p.latency >= 0).then_some(i64::from(p.latency));
        // 切片上限做 min 防御:核心计数异常时按数组容量截断
        let n_paths = (p.pathCount as usize).min(p.paths.len());
        let paths = p.paths[..n_paths]
            .iter()
            // 空槽(核心未填充)特征:lastSend 与 lastReceive 均为 0,跳过
            .filter(|pp| !(pp.lastSend == 0 && pp.lastReceive == 0))
            .filter_map(|pp| {
                Some(PeerPath {
                    addr: sa::from_sockaddr_storage(&pp.address)?,
                    active: pp.expired == 0 && pp.lastReceive != 0,
                    trusted: pp.trustedPathId != 0,
                })
            })
            .collect();
        let role = match p.role {
            zt::ZT_PeerRole_ZT_PEER_ROLE_MOON => PeerRole::Moon,
            zt::ZT_PeerRole_ZT_PEER_ROLE_PLANET => PeerRole::Planet,
            _ => PeerRole::Leaf,
        };
        Self { address: p.address, role, version, latency_ms, paths }
    }
}

// 核心生成的虚拟网络帧(vnet_frame 回调)→ 驱动线程 → sink 写设备。
// 反方向(设备收帧 → processVirtualNetworkFrame)走 FrameIn 通道,与 FrameOut 完全独立。
#[allow(dead_code)]
pub(crate) enum FrameOut {
    Vnet { nwid: u64, src: u64, dst: u64, eth: u16, payload: Vec<u8> },
}

struct Inner {
    store: StateStore,
    // Windows:wildcard 主口/副口(一期形态原样保留;Windows 逐地址绑定与
    // 阻塞读线程/动态增删的组合风险高,归三期评估)
    #[cfg(windows)]
    udp: UdpSocket,
    /// 副口(驱动线程独占换绑/收发;wire_send 亦在驱动线程,无竞争)
    #[cfg(windows)]
    secondary: Option<UdpSocket>,
    /// Unix:逐地址绑定 socket 池(G2;仅驱动线程读写,Windows 无此字段)
    #[cfg(not(windows))]
    pool: BoundPool,
    // 回调出口通道(回调线程 = 驱动线程,send 只在 shutdown 后才可能失败)
    frame_out: Sender<FrameOut>,
    event_out: Sender<NodeEvent>,
    netcfg_out: Sender<(u64, NetConfigOp, NetConfig)>,
    // 设备→核心帧通道发送端(设备线程经 NodeHandle::frame_in_tx 取得)
    frame_in: Sender<FrameIn>,
    // 命令通道发送端;NodeHandle 借此下发 join/leave/stop
    pub(crate) cmd_tx: Sender<Cmd>,
    // 唤醒管道写端(shutdown 时写一字节让 poll 立即返回)
    #[cfg(not(windows))]
    pub(crate) wake_wr: File,
    // 唤醒通道发送端(shutdown/命令/帧入/UDP 收包时发一字节让 recv_timeout 立即返回)
    #[cfg(windows)]
    pub(crate) wake_tx: Sender<u8>,
    // Arc:Windows 的 UDP 读线程与 TCP 隧道线程(run_tcp_tunnel)都要跨线程
    // 检查同一开关
    pub(crate) running: Arc<AtomicBool>,
    // Windows:副口读线程的独立开关(换绑时置 false 停旧线程再拉新的);
    // 主开关 running=false 也能停它,shutdown 无需额外清理
    #[cfg(windows)]
    pub(crate) sec_reader_running: Option<Arc<AtomicBool>>,
    /// 最近一次收到 roots 直包的时刻(TCP 触发计时;驱动线程写)。
    /// 仅 roots 来源刷新:互联网噪声不应计入 UDP 存活判定
    pub(crate) last_global_rx_ms: AtomicI64,
    /// UDP 存活判定合法来源(planet roots;空=任意 global IPv4,旧行为)
    pub(crate) udp_alive_sources: Vec<SocketAddr>,
    /// 已 join 网络的托管网段(nwid → assigned + 非默认路由的 target):
    /// pathCheck 判 ZT-over-ZT 用。仅驱动线程写(netcfg 消费处)/读
    /// (path_check 回调,回调发生在驱动线程的 process* 内),无并发
    pub(crate) managed_nets: std::collections::HashMap<u64, Vec<crate::config::IpNet>>,
    /// 本机物理网卡的同网段(连接路由):pathCheck 的物理豁免集。目标落在
    /// 这些网段内时内核连接路由优先于 ZT 托管路由(如 220 物理在
    /// 192.168.8.0/24 而该网段同时是网关网络下发的托管路由),必须放行,
    /// 否则 LAN 直连被托管路由误杀。仅驱动线程读写,同 managed_nets。
    pub(crate) phys_nets: Vec<crate::config::IpNet>,
    /// TCP 兜底 relay 地址(None=未配置,状态机停在 Disabled)
    pub(crate) relay: Option<SocketAddr>,
    /// TCP 隧道状态机(仅驱动线程读写;对外经 transport_pub 快照)
    pub(crate) tcp_state: TcpTunnelState,
    /// 驱动线程 → TCP 线程命令通道(wire_send/tick 在驱动线程发送;
    /// 有界:Send 帧满即丢对齐官方 writeq)
    pub(crate) tcp_cmd_tx: SyncSender<transport::TcpCmd>,
    /// 通道状态快照(驱动线程写,查询线程短锁读)
    pub(crate) transport_pub: Mutex<TransportInfo>,
}

impl Inner {
    /// 唤醒驱动线程:Unix 向唤醒管道写一字节让 poll 立即返回;
    /// Windows 向唤醒通道发一字节让 recv_timeout 立即返回(均免 &mut)。
    fn wake(&self) {
        #[cfg(not(windows))]
        {
            let mut b = [1u8; 1];
            let _ = unsafe { libc::write(self.wake_wr.as_raw_fd(), b.as_mut_ptr() as *const _, 1) };
        }
        #[cfg(windows)]
        {
            let _ = self.wake_tx.send(1);
        }
    }
}

/// 驱动线程的入参集合(整体 move 进线程;裸指针跨线程由 unsafe impl Send 承担)。
struct Driver {
    node: *mut zt::ZT_Node,
    inner: *mut Inner,
    sink: Box<dyn NodeSink>,
    cmd_rx: Receiver<Cmd>,
    frame_rx: Receiver<FrameOut>,
    frame_in_rx: Receiver<FrameIn>,
    event_rx: Receiver<NodeEvent>,
    netcfg_rx: Receiver<(u64, NetConfigOp, NetConfig)>,
    // TCP 隧道线程的上抛队列(状态转换/物理包);仅本线程消费
    tcp_up_rx: Receiver<transport::TcpUp>,
    #[cfg(not(windows))]
    wake_rd: File,
    // Windows:UDP 读线程投递的物理包队列(含来源 socket 的 local_socket 值)
    // + 发送端克隆(副口换绑时要为新的读线程再拉一个)+ 唤醒接收端
    #[cfg(windows)]
    udp_rx: Receiver<(Vec<u8>, SocketAddr, i64)>,
    #[cfg(windows)]
    udp_tx: Sender<(Vec<u8>, SocketAddr, i64)>,
    #[cfg(windows)]
    wake_rx: Receiver<u8>,
    deadline: i64,
}

unsafe impl Send for Driver {}

pub struct NodeHandle {
    node: *mut zt::ZT_Node,
    inner: *mut Inner,
    // Some = 驱动线程存活;shutdown 时 join 后置 None
    driver: Option<JoinHandle<()>>,
    // TCP 隧道线程(relay 未配置也 spawn;shutdown 时 join 后置 None)
    tcp_thread: Option<JoinHandle<()>>,
    // Windows 独有:UDP 读线程(start 期 spawn,shutdown 时 join;晚于驱动线程退出无害)
    #[cfg(windows)]
    udp_reader: Option<JoinHandle<()>>,
    // Inner 是否已回收(shutdown 已执行);Drop 据此避免二次释放
    shut_down: bool,
}

// SAFETY:句柄仅由裸指针 + JoinHandle + bool 组成,可跨线程转移/共享,前提:
// - process*(含全部回调出口消费)只在唯一驱动线程执行(本模块保证);
// - join/leave/orbit/deorbit 经命令通道转发到驱动线程串行执行;
// - 查询类(networks/peers/status)由调用线程直接调核心查询接口:核心对
//   查询缓冲的分配/释放自洽(freeQueryResult),但 peers()/online 对 Peer
//   的 latency/version/paths 及 _online 的逐字段读不持核心互斥量,与驱动
//   线程的写构成**良性数据竞争** —— 最坏是读到撕裂前的旧值(时延/地址
//   脏读),不涉及指针有效性,属可接受的快照不精确;本期不改实现,
//   查询迁移到驱动线程命令通道留二期;
// - 结构安全(裸指针/channel/pipe)论证不变:dataStore/UDP 仅由驱动线程
//   触达;wake() 只对管道 fd 做 write(线程安全);shutdown 的 join 先于
//   ZT_Node_delete 的硬顺序不受调用线程影响;
// - TCP 隧道线程(run_tcp_tunnel)不持 Inner/Node 指针,只持 TcpCmd/TcpUp
//   通道端点、唤醒闭包克隆(wrfd/Sender)与 running Arc:跨线程读写仅
//   Arc<AtomicBool>(原子)与 mpsc 通道(自带同步),收包经通道回驱动线程
//   喂核心,与核心的单驱动线程访问约定不冲突;
// - transport() 查询线程短锁读 transport_pub(Mutex 快照),驱动线程只在
//   换绑瞬间短锁写,无悬垂指针、无核心状态竞争。
// 上层(daemon)据此可在 REST 工作线程持有句柄,并把 start/shutdown 放进
// spawn_blocking。node/inner 指针不外借,调用方无其它形式触及。
unsafe impl Send for NodeHandle {}
unsafe impl Sync for NodeHandle {}

/// CLOEXEC 管道两端(用 File 持有,drop 即关闭)。Windows 无管道,走 mpsc。
#[cfg(not(windows))]
fn make_pipe() -> io::Result<(File, File)> {
    let mut fds = [0 as RawFd; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    for fd in fds {
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    Ok((unsafe { File::from_raw_fd(fds[0]) }, unsafe { File::from_raw_fd(fds[1]) }))
}

/// 逐地址绑定 socket(池条目)。`ifname` 为空串标记 wildcard 回落条目
/// (主口逐地址绑定全失败时的一期形态;diff/发送全集把它当普通组员)
pub(crate) struct BoundSock {
    pub sock: UdpSocket,
    pub ifname: String,
}

impl BoundSock {
    /// localSocket 身份值(收包喂核心与发送查找同源)
    fn id(&self) -> i64 {
        sock_id(&self.sock)
    }
    /// 绑定地址(取不到按 0.0.0.0:0 处理:恒不与真实地址相等 → diff 判为
    /// 消失重建;wildcard 条目即 0.0.0.0,广告侧按 is_unspecified 过滤)
    fn addr(&self) -> SocketAddr {
        self.sock
            .local_addr()
            .unwrap_or_else(|_| SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0))
    }
}

/// 逐地址绑定 socket 池(每行星一份,行星端口不同互不相交;仅驱动线程
/// 读写,wire_send 同线程)。主口组 = 本机每个可用地址 × 行星端口;副口组
/// = 同地址集 × 随机副口端口;主口逐地址全绑定失败回落 wildcard(一期形态)
pub(crate) struct BoundPool {
    /// 行星主口端口(建池即定,后续新增绑定复用)
    planet_port: u16,
    /// 主口组;回落态为单条 wildcard 条目(ifname 空)
    pub(crate) primary: Vec<BoundSock>,
    /// 副口组;空 = 暂无副口(绑定失败或回落态绑定失败)
    pub(crate) secondary: Vec<BoundSock>,
}

impl BoundPool {
    /// 全部 socket(主口组 + 副口组)。poll 数组与发送全集共用此顺序
    fn all(&self) -> Vec<&BoundSock> {
        self.primary.iter().chain(self.secondary.iter()).collect()
    }
    /// 回落态判定:主口组存在 wildcard 条目
    fn is_fallback(&self) -> bool {
        self.primary.iter().any(|b| b.ifname.is_empty())
    }
    /// 主口端口(回落态即 wildcard 端口;取不到按建池端口)
    fn primary_port(&self) -> u16 {
        self.primary
            .first()
            .map(|b| b.addr().port())
            .filter(|p| *p != 0)
            .unwrap_or(self.planet_port)
    }
    /// 副口端口(无副口 None)
    fn secondary_port(&self) -> Option<u16> {
        self.secondary.first().map(|b| b.addr().port()).filter(|p| *p != 0)
    }
    /// 实际绑定地址(v4+v6,各带其端口;wildcard 0.0.0.0 不广告),directPaths 用
    fn bound_addrs(&self) -> Vec<SocketAddr> {
        let mut out: Vec<SocketAddr> = self
            .all()
            .into_iter()
            .map(|b| b.addr())
            .filter(|a| !a.ip().is_unspecified())
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }
    /// 30s diff(官方 Binder refresh 同款):主口组对地址集增删;回落态每轮
    /// 重试逐地址绑定,有地址成功即脱离回落(全新主口组 + 副口组);副口组
    /// 跟随地址集(端口不变),离线 >120s 整组换绑(随机新端口,一期换绑
    /// 语义,对象从单个 wildcard 变为整组)。返回是否有变更(需重建 polls
    /// 与同步快照)。调用方保证 ifaces 非空(空枚举不进 diff,池保持不动)
    #[cfg(not(windows))]
    fn refresh(
        &mut self,
        ifaces: &[crate::ifaddr::DirectPathIface],
        online: bool,
        now: i64,
        last_online_ms: i64,
    ) -> bool {
        // 回落态自愈:重试逐地址绑定,有地址成功即脱离回落
        if self.is_fallback() {
            let primary = bind_group(ifaces, self.planet_port);
            if primary.is_empty() {
                return false;
            }
            self.primary = primary;
            self.secondary = build_secondary_group(ifaces);
            eprintln!(
                "[node] 回落态自愈成功,已从 wildcard 恢复逐地址绑定({} 个地址)",
                self.primary.len()
            );
            return true;
        }
        let mut changed = false;
        let (primary, c) =
            diff_bind_group(std::mem::take(&mut self.primary), ifaces, self.planet_port);
        self.primary = primary;
        changed |= c;
        if !online && now - last_online_ms > transport::SECONDARY_REBIND_AFTER_MS {
            // 副口整组换绑(撞活流;online 即停,直到再次离线)
            for b in std::mem::take(&mut self.secondary) {
                drop(b);
            }
            let group = build_secondary_group(ifaces);
            if group.is_empty() {
                eprintln!("[node] 副口整组换绑失败,暂无副口通道");
            }
            self.secondary = group;
            changed = true;
        } else if !self.secondary.is_empty() {
            // 副口组跟随地址集增删(端口取组内现值,不变;组空 = 暂无副口,
            // 不主动新建——与一期「online 期间不建副口」同语义)
            let port = self.secondary[0].addr().port();
            let (sec, c) = diff_bind_group(std::mem::take(&mut self.secondary), ifaces, port);
            self.secondary = sec;
            changed |= c;
        }
        changed
    }
}

/// 在指定地址 × 端口上绑一个池 socket:非阻塞;Linux 再 best-effort
/// SO_BINDTODEVICE 绑死接口,防托管路由把物理流量带偏(官方 Binder 同款,
/// Binder.hpp:454-464)——失败一律忽略,无权限(EPERM)时仅地址绑定兜底;
/// macOS/其余平台无此选项,仅地址绑定已足够
#[cfg(not(windows))]
fn bind_pool_socket(addr: IpAddr, port: u16, _ifname: &str) -> Option<UdpSocket> {
    let s = UdpSocket::bind(SocketAddr::new(addr, port)).ok()?;
    let _ = s.set_nonblocking(true);
    #[cfg(target_os = "linux")]
    if !_ifname.is_empty() {
        // SO_BINDTODEVICE 须带 NUL 终止的接口名(内核按 IFNAMSIZ 截断)
        let mut name = _ifname.as_bytes().to_vec();
        name.push(0);
        let _ = unsafe {
            libc::setsockopt(
                s.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_BINDTODEVICE,
                name.as_ptr() as *const libc::c_void,
                name.len() as libc::socklen_t,
            )
        };
    }
    Some(s)
}

/// 全新绑定一组(地址集 × 端口);单地址失败仅跳过,不影响其余(官方同款宽容)
#[cfg(not(windows))]
fn bind_group(ifaces: &[crate::ifaddr::DirectPathIface], port: u16) -> Vec<BoundSock> {
    ifaces
        .iter()
        .filter_map(|it| {
            bind_pool_socket(it.addr, port, &it.ifname)
                .map(|sock| BoundSock { sock, ifname: it.ifname.clone() })
        })
        .collect()
}

/// 副口整组绑定:随机起点顺试(bind_secondary 同款参数),每轮用候选端口
/// 对地址集各绑一次,至少一个地址成功即收下(失败地址仅跳过);全失败换
/// 下一端口,直到 SECONDARY_PORT_TRIALS 上限
#[cfg(not(windows))]
fn build_secondary_group(ifaces: &[crate::ifaddr::DirectPathIface]) -> Vec<BoundSock> {
    let start = u32::from(transport::SECONDARY_PORT_MIN)
        + rand::random::<u32>() % transport::SECONDARY_PORT_SPAN;
    for off in 0..transport::SECONDARY_PORT_TRIALS {
        let Some(p) = start.checked_add(off) else { break };
        if p < u32::from(transport::SECONDARY_PORT_MIN)
            || p > u32::from(transport::SECONDARY_PORT_MAX)
        {
            break;
        }
        let group = bind_group(ifaces, p as u16);
        if !group.is_empty() {
            return group;
        }
    }
    Vec::new()
}

/// 对一组绑定做地址集 diff:保留仍在集内的条目,关闭消失的,补建新增的。
/// 返回(新组, 是否有变更)。地址以绑定地址为 diff 键(接口名仅
/// SO_BINDTODEVICE 用,同地址换接口名不触发重建);单地址绑定失败仅跳过
#[cfg(not(windows))]
fn diff_bind_group(
    group: Vec<BoundSock>,
    ifaces: &[crate::ifaddr::DirectPathIface],
    port: u16,
) -> (Vec<BoundSock>, bool) {
    let mut kept = Vec::with_capacity(ifaces.len());
    let mut changed = false;
    for b in group {
        if ifaces.iter().any(|it| it.addr == b.addr().ip()) {
            kept.push(b);
        } else {
            drop(b);
            changed = true;
        }
    }
    for it in ifaces {
        if kept.iter().any(|b| b.addr().ip() == it.addr) {
            continue;
        }
        match bind_pool_socket(it.addr, port, &it.ifname) {
            Some(sock) => {
                kept.push(BoundSock { sock, ifname: it.ifname.clone() });
                changed = true;
            }
            None => eprintln!("[node] 绑定失败,跳过 {}:{}({})", it.addr, port, it.ifname),
        }
    }
    (kept, changed)
}

/// poll 数组重建:池内全部 socket fd(BoundPool::all 顺序)+ 末位唤醒管道。
/// 红线:必须与池变更同一 tick 执行且在变更之后,绝不 poll 已关闭 fd
#[cfg(not(windows))]
fn build_polls(inner: &Inner, wake_rd: RawFd) -> Vec<libc::pollfd> {
    let mut polls: Vec<libc::pollfd> = inner
        .pool
        .all()
        .into_iter()
        .map(|b| libc::pollfd { fd: b.sock.as_raw_fd(), events: libc::POLLIN, revents: 0 })
        .collect();
    polls.push(libc::pollfd { fd: wake_rd, events: libc::POLLIN, revents: 0 });
    polls
}

impl NodeHandle {
    pub fn start(params: NodeParams, sink: impl NodeSink) -> Result<Self, NodeError> {
        std::fs::create_dir_all(&params.data_dir).map_err(NodeError::Io)?;
        // planet 注入为必填:本项目语义即"以自定义 planet 接入",不走核心内置默认 world
        let planet = std::fs::read(&params.planet_file).map_err(NodeError::Io)?;
        if planet.len() < 9 {
            return Err(NodeError::InvalidArg(format!(
                "planet 文件过短({} 字节),无法解析 worldId",
                planet.len()
            )));
        }
        // World 二进制:第 0 字节 type,随后 8 字节 worldId(大端)
        let world_id = u64::from_be_bytes(planet[1..9].try_into().expect("长度已校验"));
        // TCP 兜底 relay:解析失败直接拒绝启动(非法地址静默禁用只会让用户
        // 以为有兜底,实际没有——宁可 fail fast)
        let relay = params
            .tcp_fallback_relay
            .as_deref()
            .and_then(|s| s.parse::<SocketAddr>().ok());
        if params.tcp_fallback_relay.is_some() && relay.is_none() {
            return Err(NodeError::InvalidArg(format!(
                "tcpFallbackRelay 非法(须 \"ip:port\"): {:?}",
                params.tcp_fallback_relay
            )));
        }
        // ---- 通道 socket:Unix = 逐地址绑定池(G2);Windows = wildcard 主/副口 ----
        // 失败语义(spec):单地址绑定失败仅跳过;主口逐地址全失败回落
        // wildcard(一期形态,节点仍可用),wildcard 主口绑定失败才是启动失败
        #[cfg(not(windows))]
        let pool = {
            let ifaces = crate::ifaddr::direct_path_ifaces();
            let mut primary = bind_group(&ifaces, params.bind_port);
            let mut secondary;
            if primary.is_empty() {
                // 底线兜底(官方同款):全地址绑定失败(含枚举为空)→ wildcard
                // 主口,绑定失败即启动失败(与旧实现一致);回落态副口同为
                // wildcard(一期形态),绑定失败仅告警不阻断
                let w = UdpSocket::bind(("0.0.0.0", params.bind_port)).map_err(NodeError::Io)?;
                let _ = w.set_nonblocking(true);
                eprintln!(
                    "[node] 主口逐地址绑定全失败,planet 端口 {} 回落 wildcard 0.0.0.0(每轮巡检重试逐地址绑定)",
                    params.bind_port
                );
                primary.push(BoundSock { sock: w, ifname: String::new() });
                secondary = Vec::new();
                match transport::bind_secondary(rand::random::<u32>) {
                    Some(s) => {
                        let _ = s.set_nonblocking(true);
                        secondary.push(BoundSock { sock: s, ifname: String::new() });
                    }
                    None => eprintln!("[node] 副口绑定失败(1000 次尝试),暂无副口通道"),
                }
            } else {
                secondary = build_secondary_group(&ifaces);
                if secondary.is_empty() {
                    eprintln!("[node] 副口整组绑定失败,暂无副口通道");
                }
            }
            BoundPool { planet_port: params.bind_port, primary, secondary }
        };
        #[cfg(windows)]
        let udp = UdpSocket::bind(("0.0.0.0", params.bind_port)).map_err(NodeError::Io)?;
        // 副口:随机绑一个(20000-65500),失败仅告警不阻断——主口照常,离线 120s
        // 后由驱动 tick 重试换绑(对齐官方 allowSecondaryPort 默认行为)
        #[cfg(windows)]
        let secondary = transport::bind_secondary(rand::random::<u32>);
        #[cfg(windows)]
        if secondary.is_none() {
            eprintln!("[node] 副口绑定失败(1000 次尝试),暂无副口通道");
        }
        // Windows:阻塞 socket + 读超时,收包由独立读线程负责(见 run_udp_reader)
        #[cfg(windows)]
        udp.set_read_timeout(Some(Duration::from_millis(UDP_READ_TIMEOUT_MS)))
            .map_err(NodeError::Io)?;
        // 副口同样按读超时模式(与主口一致)
        #[cfg(windows)]
        if let Some(sec) = &secondary {
            sec.set_read_timeout(Some(Duration::from_millis(UDP_READ_TIMEOUT_MS)))
                .map_err(NodeError::Io)?;
        }
        // Windows:接收端克隆给读线程;发送端留在 Inner 供 wire_send(同一 SOCKET)
        #[cfg(windows)]
        let udp_rd = udp.try_clone().map_err(NodeError::Io)?;
        // winsock SOCKET(收发同一底层 socket,读线程侧句柄值为复制件);须在读线程 move 走克隆前取值
        #[cfg(windows)]
        let local_socket = udp_rd.as_raw_socket() as i64;
        // Windows:副口克隆给读线程,句柄值同上须在克隆 move 走前取值;克隆
        // 失败不中止启动,由下方 spawn 块整体放弃副口(与绑定失败同语义)
        #[cfg(windows)]
        let (secondary_rd, secondary_local) = match secondary.as_ref() {
            Some(s) => match s.try_clone() {
                Ok(rd) => (Some(rd), Some(s.as_raw_socket() as i64)),
                Err(e) => {
                    eprintln!("[node] 副口克隆 socket 失败,放弃副口通道: {e}");
                    (None, None)
                }
            },
            None => (None, None),
        };
        let (frame_tx, frame_rx) = channel();
        let (frame_in_tx, frame_in_rx) = channel();
        let (event_tx, event_rx) = channel();
        let (netcfg_tx, netcfg_rx) = channel();
        let (cmd_tx, cmd_rx) = channel();
        // TCP 隧道通道:驱动线程持 tcp_cmd_tx(经 Inner)/tcp_up_rx(经 Driver),
        // 线程持对端;relay 未配置也建(状态机 Disabled 不 connect)。
        // 命令通道有界:官方 writeq 上限 64KiB,按典型物理包 ≤1KiB 折算 64 帧,
        // 满即丢(TCP 线程 50ms 周期排空,Connect/Close 每 tick 至多 1 条不会满)
        let (tcp_cmd_tx, tcp_cmd_rx) =
            sync_channel::<transport::TcpCmd>((transport::TCP_QUEUE_LIMIT / 1024).max(1));
        let (tcp_up_tx, tcp_up_rx) = channel::<transport::TcpUp>();
        #[cfg(not(windows))]
        let (wake_rd, wake_wr) = make_pipe().map_err(NodeError::Io)?;
        #[cfg(windows)]
        let (wake_tx, wake_rx) = channel::<u8>();
        #[cfg(windows)]
        let (udp_tx, udp_rx) = channel::<(Vec<u8>, SocketAddr, i64)>();
        let running = Arc::new(AtomicBool::new(true));
        // TCP 隧道线程的开关克隆(TCP 线程绝不触 Inner,只拿这份 Arc)
        let running_tcp = Arc::clone(&running);
        // 读线程的唤醒克隆:物理包投进 udp_rx 后即唤醒驱动线程(对齐 poll 语义)
        #[cfg(windows)]
        let wake_tx_rd = wake_tx.clone();
        #[cfg(windows)]
        let wake_tx_sec = wake_tx.clone();
        // 发送端克隆:一份给驱动(换绑时为副口新读线程用),一份给副口读线程
        #[cfg(windows)]
        let udp_tx_drv = udp_tx.clone();
        #[cfg(windows)]
        let udp_tx_sec = udp_tx.clone();
        // TCP 状态机初值:relay 已配置即 Idle(等待 tick 触发),否则 Disabled
        let tcp_state_init = if relay.is_some() { TcpTunnelState::Idle } else { TcpTunnelState::Disabled };
        #[cfg(not(windows))]
        let transport_pub = Mutex::new(TransportInfo {
            primary_port: pool.primary_port(),
            secondary_port: pool.secondary_port(),
            tcp: tcp_state_init,
            relay,
        });
        #[cfg(windows)]
        let transport_pub = Mutex::new(TransportInfo {
            primary_port: udp.local_addr().map(|a| a.port()).unwrap_or(params.bind_port),
            secondary_port: secondary
                .as_ref()
                .and_then(|s| s.local_addr().ok())
                .map(|a| a.port()),
            tcp: tcp_state_init,
            relay,
        });
        let inner = Box::into_raw(Box::new(Inner {
            store: StateStore::new(
                params.data_dir.clone(),
                world_id,
                params.planet_file.clone(),
                params.identity_dir.clone(),
            ),
            #[cfg(windows)]
            udp,
            #[cfg(windows)]
            secondary,
            #[cfg(not(windows))]
            pool,
            frame_out: frame_tx,
            frame_in: frame_in_tx,
            event_out: event_tx,
            netcfg_out: netcfg_tx,
            cmd_tx,
            #[cfg(not(windows))]
            wake_wr,
            #[cfg(windows)]
            wake_tx,
            running: Arc::clone(&running),
            #[cfg(windows)]
            sec_reader_running: None,
            last_global_rx_ms: AtomicI64::new(0),
            udp_alive_sources: params.udp_alive_sources,
            managed_nets: std::collections::HashMap::new(),
            phys_nets: Vec::new(),
            relay,
            tcp_state: tcp_state_init,
            tcp_cmd_tx,
            transport_pub,
        }));
        let cbs = zt::ZT_Node_Callbacks {
            version: 0,
            statePutFunction: Some(state_put),
            stateGetFunction: Some(state_get),
            wirePacketSendFunction: Some(wire_send),
            virtualNetworkFrameFunction: Some(vnet_frame),
            virtualNetworkConfigFunction: Some(vnet_config),
            eventCallback: Some(on_event),
            pathCheckFunction: Some(path_check),
            pathLookupFunction: None,
        };
        // ZT_Node_Config 指针必须非 NULL(全零即可)
        let cfg = zt::ZT_Node_Config { enableEncryptedHello: 0, lowBandwidthMode: 0 };
        let now = now_ms();
        let mut node: *mut zt::ZT_Node = std::ptr::null_mut();
        let rc =
            unsafe { zt::ZT_Node_new(&mut node, &cfg, inner as *mut _, std::ptr::null_mut(), &cbs, now) };
        if rc != zt::ZT_ResultCode_ZT_RESULT_OK {
            unsafe { drop(Box::from_raw(inner)); }
            return Err(match rc {
                zt::ZT_ResultCode_ZT_RESULT_FATAL_ERROR_DATA_STORE_FAILED => {
                    NodeError::DataStoreFailed("核心写入 dataStore 失败(identity/planet 落盘)".into())
                }
                zt::ZT_ResultCode_ZT_RESULT_FATAL_ERROR_OUT_OF_MEMORY => {
                    NodeError::DataStoreFailed("核心内存分配失败".into())
                }
                zt::ZT_ResultCode_ZT_RESULT_FATAL_ERROR_INTERNAL => {
                    NodeError::DataStoreFailed("核心内部错误".into())
                }
                other => NodeError::InvalidArg(format!("ZT_Node_new 返回错误码 {other}")),
            });
        }
        // 启动即驱动一次:identity 生成/装载、planet 读入在此发生(对齐 Android)
        let mut dl: i64 = 0;
        let rc = unsafe { zt::ZT_Node_processBackgroundTasks(node, std::ptr::null_mut(), now_ms(), &mut dl) };
        if is_fatal_rc(rc) {
            unsafe {
                zt::ZT_Node_delete(node);
                drop(Box::from_raw(inner));
            }
            return Err(NodeError::DataStoreFailed(format!("首次后台任务失败 rc={rc}")));
        }
        // 启动即主动 contact 缓存对端:核心对 peers.d 是懒加载(有流量才装载
        // 并 HELLO 历史端点),重启方主动触碰可立即教会幸存方自己的新映射——
        // 否则幸存方抱着已死路径等 ZT_PEER_PATH_EXPIRATION(243s)才重新
        // WHOIS,全网恢复要分钟级。此刻驱动线程尚未 spawn,与首次后台任务
        // 同线程串行,wire_send 回调触达 Inner 安全
        unsafe { contact_cached_peers(node, &(*inner).store) };
        // Windows:主开关克隆给副口读线程(shutdown 置 false 时主/副读线程一并
        // 退出);须在主口读线程 move 走 running 之前克隆
        #[cfg(windows)]
        let running_sec = Arc::clone(&running);
        // Windows:UDP 读线程先于驱动线程启动(阻塞 recv_from → 通道 → 唤醒 → 驱动
        // 线程 processWirePacket);起不来即回收节点(此刻尚未对外发包)
        #[cfg(windows)]
        let reader = std::thread::Builder::new()
            .name("zt-udp-reader".into())
            .spawn(move || run_udp_reader(udp_rd, running, None, udp_tx, wake_tx_rd, local_socket))
            .map_err(|e| {
                unsafe {
                    zt::ZT_Node_delete(node);
                    drop(Box::from_raw(inner));
                }
                NodeError::Io(io::Error::other(format!("UDP 读线程启动失败: {e}")))
            })?;
        // Windows:副口读线程(own 开关独立于主 running,换绑时可单独停旧线程;
        // 主 running=false 同样能停它,shutdown 无需额外清理)。起不来仅告警并
        // 放弃副口(与绑定失败同语义,不阻断启动)
        #[cfg(windows)]
        if let (Some(sec_rd), Some(sec_local)) = (secondary_rd, secondary_local) {
            let own_sec = Arc::new(AtomicBool::new(true));
            let spawned = std::thread::Builder::new()
                .name("zt-udp-sec-reader".into())
                .spawn({
                    let own = Arc::clone(&own_sec);
                    let running_main = Arc::clone(&running_sec);
                    move || run_udp_reader(sec_rd, running_main, Some(own), udp_tx_sec, wake_tx_sec, sec_local)
                });
            match spawned {
                Ok(_) => unsafe { (*inner).sec_reader_running = Some(own_sec) },
                Err(e) => {
                    eprintln!("[node] 副口读线程启动失败,暂无副口通道: {e}");
                    unsafe {
                        (*inner).secondary = None;
                        (*inner).transport_pub.lock().unwrap().secondary_port = None;
                    }
                }
            }
        } else {
            // 克隆失败已在 try_clone 处告警:整体放弃副口,与绑定失败同语义
            unsafe {
                (*inner).secondary = None;
                (*inner).transport_pub.lock().unwrap().secondary_port = None;
            }
        }
        // 唤醒闭包对齐 Inner::wake 语义(TCP 线程经它唤醒驱动线程;
        // 绝不持有 Inner 指针,只拿管道写端克隆/唤醒通道发送端克隆)。
        // 管道克隆放在驱动线程 spawn 之前:失败时无需 join,清理与
        // ZT_Node_new 失败同款
        #[cfg(not(windows))]
        let wake_wr_tcp = match unsafe { (*inner).wake_wr.try_clone() } {
            Ok(w) => w,
            Err(e) => {
                unsafe {
                    zt::ZT_Node_delete(node);
                    drop(Box::from_raw(inner));
                }
                return Err(NodeError::Io(e));
            }
        };
        #[cfg(not(windows))]
        let wake_fn = {
            let w = wake_wr_tcp;
            Box::new(move || {
                let mut b = [1u8; 1];
                let _ = unsafe { libc::write(w.as_raw_fd(), b.as_mut_ptr() as *const _, 1) };
            }) as Box<dyn Fn() + Send>
        };
        #[cfg(windows)]
        let wake_fn = {
            let w = unsafe { (*inner).wake_tx.clone() };
            Box::new(move || {
                let _ = w.send(1);
            }) as Box<dyn Fn() + Send>
        };
        // 回调出口通道与 sink 一并交给驱动线程消费(事件送达 = on_event/on_net_config)
        let driver = Driver {
            node,
            inner,
            sink: Box::new(sink),
            cmd_rx,
            frame_rx,
            frame_in_rx,
            event_rx,
            netcfg_rx,
            tcp_up_rx,
            #[cfg(not(windows))]
            wake_rd,
            #[cfg(windows)]
            udp_rx,
            #[cfg(windows)]
            udp_tx: udp_tx_drv,
            #[cfg(windows)]
            wake_rx,
            deadline: if dl > 0 { dl } else { now_ms() + 1 },
        };
        let handle = std::thread::Builder::new()
            .name("zt-driver".into())
            .spawn(move || unsafe { run_driver(driver) })
            .map_err(|e| {
                // 线程起不来:节点尚未对外发包,直接清理;先置停 running
                // 让已启动的读线程(Windows)在 Inner drop 前退出
                unsafe {
                    (*inner).running.store(false, Ordering::SeqCst);
                    zt::ZT_Node_delete(node);
                    drop(Box::from_raw(inner));
                }
                NodeError::Io(io::Error::other(format!("驱动线程启动失败: {e}")))
            })?;
        // TCP 隧道线程:relay 未配置也 spawn(状态机 Disabled 不 connect),
        // 保证通道拓扑稳定;退出条件 running=false(50ms 循环周期内响应)
        let tcp_thread = match std::thread::Builder::new()
            .name("zt-tcp-tunnel".into())
            .spawn(move || run_tcp_tunnel(tcp_cmd_rx, tcp_up_tx, wake_fn, running_tcp))
        {
            Ok(t) => t,
            Err(e) => {
                // 线程起不来:驱动线程已在跑,按红线顺序先停驱动线程并 join,
                // 再释放 Node/Inner(join 先于 delete,否则驱动线程悬垂)
                unsafe {
                    (*inner).running.store(false, Ordering::SeqCst);
                    (*inner).wake();
                    let _ = (*inner).cmd_tx.send(Cmd::Stop);
                    let _ = handle.join();
                    zt::ZT_Node_delete(node);
                    drop(Box::from_raw(inner));
                }
                return Err(NodeError::Io(io::Error::other(format!("TCP 线程启动失败: {e}"))));
            }
        };
        Ok(Self {
            node,
            inner,
            driver: Some(handle),
            tcp_thread: Some(tcp_thread),
            #[cfg(windows)]
            udp_reader: Some(reader),
            shut_down: false,
        })
    }

    pub fn address(&self) -> u64 {
        unsafe { zt::ZT_Node_address(self.node) }
    }

    pub fn core_version() -> (u32, u32, u32) {
        let (mut a, mut b, mut c) = (0, 0, 0);
        unsafe { zt::ZT_version(&mut a, &mut b, &mut c) };
        (a as _, b as _, c as _)
    }

    /// 加入网络。实际 ZT_Node_join 在驱动线程执行(与 process* 串行),
    /// 核心 rc 非 OK 时返回真实错误。
    pub fn join(&self, nwid: u64) -> Result<(), NodeError> {
        self.send_cmd(|tx| Cmd::Join(nwid, tx))
    }

    /// 离开网络。实际 ZT_Node_leave 在驱动线程执行,rc 非 OK 时返回真实错误。
    pub fn leave(&self, nwid: u64) -> Result<(), NodeError> {
        self.send_cmd(|tx| Cmd::Leave(nwid, tx))
    }

    /// 加入 moon(实际 ZT_Node_orbit 在驱动线程执行,rc 非 OK 时返回真实错误)。
    pub fn orbit(&self, moon_world_id: u64, seed: u64) -> Result<(), NodeError> {
        self.send_cmd(|tx| Cmd::Orbit(moon_world_id, seed, tx))
    }

    /// 移除 moon(实际 ZT_Node_deorbit 在驱动线程执行,不存在时核心返回 OK)。
    pub fn deorbit(&self, moon_world_id: u64) -> Result<(), NodeError> {
        self.send_cmd(|tx| Cmd::Deorbit(moon_world_id, tx))
    }

    /// 热更新 TCP 兜底 relay(运行中节点即时生效,无需重启)。
    /// Some("ip:port") = 配置/改址(已建隧道按新地址重连);None = 停用(关隧道)。
    /// 地址格式非法返回 InvalidArg(不落任何状态)。红线同 send_cmd:勿在
    /// sink 回调(驱动线程)内调用,自等自死锁。
    pub fn set_relay(&self, relay: Option<String>) -> Result<(), NodeError> {
        if let Some(r) = relay.as_ref() {
            if r.parse::<std::net::SocketAddr>().is_err() {
                return Err(NodeError::InvalidArg(format!(
                    "relay 须为 \"ip:port\",得到: {r:?}"
                )));
            }
        }
        self.send_cmd(|tx| Cmd::SetRelay(relay, tx))
    }

    /// 设备→核心帧通道发送端(设备读线程用;发出后自动唤醒驱动线程)。
    pub fn frame_in_tx(&self) -> FrameInTx {
        #[cfg(not(windows))]
        {
            let wake = self.inner().wake_wr.try_clone().expect("复制唤醒管道写端失败");
            FrameInTx::new(self.inner().frame_in.clone(), wake)
        }
        #[cfg(windows)]
        {
            let wake = self.inner().wake_tx.clone();
            FrameInTx::new(self.inner().frame_in.clone(), wake)
        }
    }

    /// 当前网络配置快照(直接读核心查询接口;网络列表受核心
    /// `_networks_m` 保护,无数据竞争)。
    pub fn networks(&self) -> Vec<NetConfig> {
        unsafe {
            let l = zt::ZT_Node_networks(self.node);
            let mut out = Vec::new();
            if !l.is_null() {
                let cnt = (*l).networkCount as usize;
                let cfgs = std::slice::from_raw_parts((*l).networks, cnt);
                for c in cfgs {
                    out.push(NetConfig::from_zt(c));
                }
                zt::ZT_Node_freeQueryResult(self.node, l as *mut _);
            }
            out
        }
    }

    /// 已知对端列表快照(直接读核心查询接口)。
    ///
    /// 红线:`ZT_Node_peers` 返回的缓冲必须用 `ZT_Node_freeQueryResult`
    /// 释放 —— 拷贝在本函数内完成,指针不外借。
    ///
    /// 已知不精确:对每个 Peer 的 latency/version/paths 逐字段读不持核心
    /// 互斥量,与驱动线程的写存在良性数据竞争,可能读到旧值(见
    /// `unsafe impl Send/Sync` 的 SAFETY 注释);内存安全不受影响。
    pub fn peers(&self) -> Vec<PeerInfo> {
        unsafe {
            let l = zt::ZT_Node_peers(self.node);
            let mut out = Vec::new();
            if !l.is_null() {
                let cnt = (*l).peerCount as usize;
                let peers = std::slice::from_raw_parts((*l).peers, cnt);
                for p in peers {
                    out.push(PeerInfo::from_zt(p));
                }
                zt::ZT_Node_freeQueryResult(self.node, l as *mut _);
            }
            out
        }
    }

    /// 核心是否 online(有可用物理路径到达根服务器)。
    /// `_online` 为普通 bool,读侧与驱动线程写存在良性数据竞争(脏读布尔)。
    pub fn online(&self) -> bool {
        unsafe {
            let mut s: zt::ZT_NodeStatus = std::mem::zeroed();
            zt::ZT_Node_status(self.node, &mut s);
            s.online != 0
        }
    }

    /// 通道状态快照(短锁读;字段语义见 transport::TransportInfo)。
    /// 驱动线程只在通道 tick 的换绑瞬间写,锁竞争可忽略。
    pub fn transport(&self) -> TransportInfo {
        self.inner().transport_pub.lock().unwrap().clone()
    }

    /// 下发命令并等待驱动线程的 rc 应答(命令与 process* 同线程串行执行)。
    ///
    /// 红线:阻塞等应答,故绝不可在 sink 回调(驱动线程)内调用本路径
    /// (join/leave/orbit/deorbit),否则自等自死锁。
    fn send_cmd(&self, make: impl FnOnce(Sender<Result<(), NodeError>>) -> Cmd) -> Result<(), NodeError> {
        let (tx, rx) = channel();
        self.inner().cmd_tx.send(make(tx)).map_err(|_| {
            NodeError::DataStoreFailed("驱动线程已退出".into())
        })?;
        // 唤醒 poll,让命令立即被处理
        self.inner().wake();
        rx.recv().map_err(|_| NodeError::DataStoreFailed("驱动线程已退出(命令无应答)".into()))?
    }

    /// 关停顺序(强制):running=false → 唤醒 poll → Cmd::Stop → join 驱动线程
    /// → join TCP 隧道线程 → [Windows: join 主口 UDP 读线程] → ZT_Node_delete
    /// → drop Inner。join 必须先于 delete,否则驱动线程仍在使用已释放的
    /// Node(悬垂)。
    ///
    /// 副口 socket 随 Inner drop 关闭,无需额外顺序;Windows 副口读线程不被
    /// join——它靠主开关 running=false 退出(50ms 读超时内),不触任何核心
    /// 状态与 Inner 指针,晚于驱动线程 join/Inner drop 仅存活片刻,无悬垂。
    /// TCP 隧道线程同理:靠 running=false + 50ms 超时循环退出,但它在
    /// ZT_Node_delete 前 join(收发已停,退出无阻塞)。
    pub fn shutdown(mut self) {
        self.shutdown_inner();
    }

    fn shutdown_inner(&mut self) {
        if self.shut_down {
            return;
        }
        self.shut_down = true;
        self.inner().running.store(false, Ordering::SeqCst);
        self.inner().wake();
        let _ = self.inner().cmd_tx.send(Cmd::Stop);
        if let Some(h) = self.driver.take() {
            let _ = h.join();
        }
        // TCP 隧道线程 join 在驱动线程之后、ZT_Node_delete 之前:running 已
        // 置 false,50ms 循环周期内退出;此刻 cmd_tx 随 Inner 仍在,Close 不必再发
        if let Some(h) = self.tcp_thread.take() {
            let _ = h.join();
        }
        // 读线程晚于驱动线程 join:其退出只依赖 running 开关与读超时,无悬垂
        #[cfg(windows)]
        if let Some(h) = self.udp_reader.take() {
            let _ = h.join();
        }
        unsafe {
            zt::ZT_Node_delete(self.node);
            drop(Box::from_raw(self.inner));
        }
    }

    fn inner(&self) -> &Inner {
        unsafe { &*self.inner }
    }
}

impl Drop for NodeHandle {
    fn drop(&mut self) {
        if self.shut_down {
            return;
        }
        // 兜底:调用方漏 shutdown。debug_assert 在测试/调试构建立即暴露,
        // 发布构建仍按硬顺序尽力回收,绝不泄漏 Node/驱动线程。
        debug_assert!(
            false,
            "NodeHandle 未显式 shutdown 即 drop,已兜底执行关停(顺序:驱动线程 join → ZT_Node_delete)"
        );
        self.shutdown_inner();
    }
}

/// sink 调用统一包裹:panic 不穿越驱动线程(架构红线)。
///
/// panic → 打日志 + 尽力推 `NodeEvent::Fatal` + running=false,返回 None;
/// 调用方见 None 须立即退出驱动线程(sink 已不可信,不杀进程)。
fn call_sink<R>(
    sink: &mut Box<dyn NodeSink>,
    running: &AtomicBool,
    what: &str,
    f: impl FnOnce(&mut dyn NodeSink) -> R,
) -> Option<R> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&mut **sink))) {
        Ok(r) => Some(r),
        Err(p) => {
            let msg = format!("sink panic({what}): {}", panic_msg(p));
            eprintln!("[driver] {msg}");
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                sink.on_event(NodeEvent::Fatal(msg));
            }));
            running.store(false, Ordering::SeqCst);
            None
        }
    }
}

/// panic 载荷转可读文本(不 unwrap、不假定类型)。
fn panic_msg(p: Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = p.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic".into()
    }
}

/// 驱动线程主循环:串行执行全部 process* + 命令 + 回调出口转发 + 组播订阅
/// + UDP 收包消费(Windows);循环尾部 Unix poll / Windows recv_timeout 等待。
///
/// # Safety
/// `d.node`/`d.inner` 须为 start() 中有效分配且在 join 本线程前不被释放
/// (shutdown 的顺序保证)。
unsafe fn run_driver(mut d: Driver) {
    let inner = unsafe { &*d.inner };
    let mut last_mcast_ms: i64 = i64::MIN / 4; // 首圈立即做一次订阅
    let mut last_health_ms: i64 = i64::MIN / 4; // 首圈立即做一次巡检
    let mut last_transport_ms: i64 = i64::MIN / 4; // 首圈立即做一次通道巡检
    let mut last_tcp_ms: i64 = i64::MIN / 4; // TCP 触发/回退巡检(独立 2.5s 周期,首圈立即)
    let mut last_tcp_attempt_ms: i64 = i64::MIN / 4; // TCP connect 节流(i64::MIN/4 = 首个 tick 即可触发)
    let mut last_online_ms: i64 = now_ms();
    // TCP 状态快照已同步到的值(transport_pub 同步去重:只在状态变化时短锁写)
    let mut tcp_snap = inner.tcp_state;
    // 已 join 的网络(来自 vnet_config 回调的 UP/UPDATE/DOWN/DESTROY)
    let mut current_networks: Vec<u64> = Vec::new();
    #[cfg(not(windows))]
    let mut buf = [0u8; PHY_BUF];
    // poll 数组 = 池内全部 socket fd(主口组 + 副口组,BoundPool::all 顺序)
    // + 末位唤醒管道;池变化时同一 tick 内先改池再重建(红线:绝不 poll 已
    // 关闭 fd)。POLLERR/POLLNVAL 日志去重同款:状态保持时只报一次
    #[cfg(not(windows))]
    let mut polls = build_polls(inner, d.wake_rd.as_raw_fd());
    #[cfg(not(windows))]
    let mut poll_reported = vec![false; polls.len()];
    // processVirtualNetworkFrame 普通错误(非 FATAL)的 stderr 去重,同上
    let mut pvnf_err_reported = false;
    // poll/recv_timeout 的预期返回时刻(睡眠唤醒检测:实际时刻晚于它
    // WAKE_DETECT_MS 以上 = 系统睡过,官方 OneService 同款判定)
    let mut expected_wake_ms: i64 = now_ms();
    // 物理豁免集先于主循环建好:首个 pathCheck 可能发生在首个 30s tick 之前
    // (启动即有的直连路径探测),不能等到周期刷新才生效
    unsafe { (*d.inner).phys_nets = crate::ifaddr::physical_v4_nets() };
    loop {
        let now = now_ms();
        // 睡眠唤醒:立即重灌通道(directPaths + 副口换绑评估,置
        // last_transport_ms 为初值让本轮通道巡检块立即触发)+ 触碰缓存
        // 对端。唤醒是进程级事件,本驱动线程只管本行星;每颗行星的驱动
        // 线程各自超期各自判定,天然全行星联动,无需跨线程广播
        if now > expected_wake_ms && now - expected_wake_ms > WAKE_DETECT_MS {
            last_transport_ms = i64::MIN / 4;
            unsafe { contact_cached_peers(d.node, &inner.store) };
            let _ = inner.event_out.send(NodeEvent::TransportChanged(
                "sleep/wake detected: transport refreshed".into(),
            ));
        }
        if d.deadline <= now {
            let mut dl: i64 = 0;
            let rc = unsafe {
                zt::ZT_Node_processBackgroundTasks(d.node, std::ptr::null_mut(), now as _, &mut dl)
            };
            // 核心 deadline 恒为将来时刻(下限 ZT_CORE_TIMER_TASK_GRANULARITY),防御性钳制
            d.deadline = if dl > now { dl } else { now + 1 };
            if is_fatal_rc(rc) {
                call_sink(&mut d.sink, &inner.running, "on_event", |s| {
                    s.on_event(NodeEvent::Fatal(format!("核心致命错误 rc={rc}")))
                });
                inner.running.store(false, Ordering::SeqCst);
                return;
            }
        }
        // 命令(本线程执行,保证 process* 串行;执行后回报真实 rc)
        loop {
            match d.cmd_rx.try_recv() {
                Ok(Cmd::Join(nwid, reply)) => {
                    let rc = unsafe {
                        zt::ZT_Node_join(d.node, nwid, std::ptr::null_mut(), std::ptr::null_mut())
                    };
                    let _ = reply.send(rc_to_err("ZT_Node_join", rc));
                }
                Ok(Cmd::Leave(nwid, reply)) => {
                    let mut nuptr: *mut core::ffi::c_void = std::ptr::null_mut();
                    let rc = unsafe {
                        zt::ZT_Node_leave(d.node, nwid, &mut nuptr, std::ptr::null_mut())
                    };
                    current_networks.retain(|&x| x != nwid);
                    let _ = reply.send(rc_to_err("ZT_Node_leave", rc));
                }
                Ok(Cmd::Orbit(world_id, seed, reply)) => {
                    let rc = unsafe {
                        zt::ZT_Node_orbit(d.node, std::ptr::null_mut(), world_id, seed)
                    };
                    let _ = reply.send(rc_to_err("ZT_Node_orbit", rc));
                }
                Ok(Cmd::Deorbit(world_id, reply)) => {
                    let rc = unsafe {
                        zt::ZT_Node_deorbit(d.node, std::ptr::null_mut(), world_id)
                    };
                    let _ = reply.send(rc_to_err("ZT_Node_deorbit", rc));
                }
                Ok(Cmd::SetRelay(relay, reply)) => {
                    // 本线程独占写 Inner,与 tick 状态机/Down 上抛处理互斥。
                    // 状态迁移:
                    // - None(停用):任何状态 → Disabled;在途/已建隧道发 Close
                    //   收口(tcp 线程 Down 上抛时按新 relay 置 Disabled,幂等)
                    // - Some 且 Disabled → Idle:激活状态机等 tick 触发
                    // - Some 且 Established/Connecting:旧隧道连的旧地址,发
                    //   Connect(新地址)——tcp 线程 Connect 分支自带"reconnect"
                    //   关旧逻辑;期间 Down 上抛按新 relay 置 Idle,随后
                    //   Connected → Established,自然收敛
                    // - Some 且 Idle:保持(下个 tick 用新地址评估)
                    let addr: Option<std::net::SocketAddr> =
                        relay.as_ref().and_then(|r| r.parse().ok());
                    unsafe {
                        (*d.inner).relay = addr;
                        let cur = (*d.inner).tcp_state;
                        match addr {
                            Some(a) => match cur {
                                TcpTunnelState::Disabled => {
                                    (*d.inner).tcp_state = TcpTunnelState::Idle;
                                }
                                TcpTunnelState::Established | TcpTunnelState::Connecting => {
                                    // 地址可能未变(同值 PATCH):Connect 重连同样正确,
                                    // reconnect 关旧建新,无额外代价
                                    (*d.inner).tcp_state = TcpTunnelState::Connecting;
                                    let _ =
                                        inner.tcp_cmd_tx.try_send(transport::TcpCmd::Connect(a));
                                }
                                TcpTunnelState::Idle => {}
                            },
                            None => {
                                if matches!(
                                    cur,
                                    TcpTunnelState::Established | TcpTunnelState::Connecting
                                ) {
                                    let _ = inner.tcp_cmd_tx.try_send(transport::TcpCmd::Close);
                                }
                                (*d.inner).tcp_state = TcpTunnelState::Disabled;
                            }
                        }
                        // 同步诊断快照(短锁,对齐换绑处的「clone-改-写回」模式)
                        {
                            let mut snap_guard = (*d.inner).transport_pub.lock().unwrap();
                            let mut snap = snap_guard.clone();
                            snap.tcp = (*d.inner).tcp_state;
                            snap.relay = addr;
                            *snap_guard = snap;
                        }
                    }
                    let _ = inner.event_out.send(NodeEvent::TransportChanged(
                        "relay updated (hot)".into(),
                    ));
                    let _ = reply.send(Ok(()));
                }
                Ok(Cmd::Stop) => return,
                Err(_) => break,
            }
        }
        // 通道层巡检:副口换绑(离线 >120s)
        if now - last_transport_ms >= transport::TRANSPORT_TICK_MS {
            last_transport_ms = now;
            let online = {
                let mut s: zt::ZT_NodeStatus = std::mem::zeroed();
                unsafe { zt::ZT_Node_status(d.node, &mut s) };
                s.online != 0
            };
            if online {
                last_online_ms = now;
            }
            #[cfg(not(windows))]
            {
                let ifaces = crate::ifaddr::direct_path_ifaces();
                if ifaces.is_empty() {
                    // 枚举失败/为空:保留现有池与 directPaths 不动(与一期
                    // d3a64de 守卫同语义,getifaddrs 瞬态失败不得清空一整个周期)
                    eprintln!("[node] 通道巡检:接口枚举无地址,池与 directPaths 保持不动");
                } else {
                    unsafe {
                        let changed = (*d.inner).pool.refresh(&ifaces, online, now, last_online_ms);
                        if changed {
                            // 池变更与 poll 数组重建同一 tick,且必须先改池再
                            // 重建(红线:绝不 poll 已关闭 fd)
                            polls = build_polls(&*d.inner, d.wake_rd.as_raw_fd());
                            poll_reported = vec![false; polls.len()];
                            // 快照「clone-改-写回」:查询线程只见前后态不见中间态
                            let mut snap_guard = (*d.inner).transport_pub.lock().unwrap();
                            let mut snap = snap_guard.clone();
                            snap.primary_port = (*d.inner).pool.primary_port();
                            snap.secondary_port = (*d.inner).pool.secondary_port();
                            *snap_guard = snap;
                            drop(snap_guard);
                            let _ = (*d.inner).event_out.send(NodeEvent::TransportChanged(
                                format!(
                                    "socket pool refreshed (primary {}, secondary {})",
                                    (*d.inner).pool.primary.len(),
                                    (*d.inner).pool.secondary.len()
                                ),
                            ));
                        }
                        // directPaths:广告池实际绑定地址(v4+v6,各带其端口);
                        // 回落态 wildcard 0.0.0.0 不可广告 → 退回枚举地址(一期
                        // 同款)。拒收计数打日志:LAN 发现不通时,排障第一步就
                        // 是确认灌进去的地址有没有被核心收下
                        let bound = (*d.inner).pool.bound_addrs();
                        let addrs = if bound.is_empty() {
                            crate::ifaddr::direct_path_addrs(
                                (*d.inner).pool.primary_port(),
                                (*d.inner).pool.secondary_port(),
                            )
                        } else {
                            bound
                        };
                        if addrs.is_empty() {
                            eprintln!("[node] directPaths: 无可广告地址,保留上一轮灌注结果");
                        } else {
                            zt::ZT_Node_clearLocalInterfaceAddresses(d.node);
                            let mut rejected = 0usize;
                            for a in &addrs {
                                let ss = sa::to_sockaddr_storage(a, None);
                                if zt::ZT_Node_addLocalInterfaceAddress(d.node, &ss) == 0 {
                                    rejected += 1;
                                }
                            }
                            if rejected > 0 {
                                eprintln!("[node] directPaths: {rejected} 个地址被核心拒收");
                            }
                        }
                    }
                }
            }
            #[cfg(windows)]
            {
                // 副口换绑(wildcard,一期语义不变):持续离线 → 关旧绑新
                if !online && now - last_online_ms > transport::SECONDARY_REBIND_AFTER_MS {
                    let old = unsafe { (*d.inner).secondary.take() };
                    drop(old);
                    let sec = transport::bind_secondary(rand::random::<u32>);
                    // Windows:停旧读线程(own=false)→ 拉起新读线程;返回保留
                    // 给 Inner 的原 socket 供 wire_send
                    let sec = spawn_secondary_reader(&d, sec);
                    unsafe {
                        (*d.inner).secondary = sec;
                        let ev = match (*d.inner).secondary.as_ref() {
                            Some(s) => format!("secondary rebound udp/{}", port_of(s)),
                            None => "secondary rebind failed".into(),
                        };
                        let mut snap_guard = (*d.inner).transport_pub.lock().unwrap();
                        let mut snap = snap_guard.clone();
                        snap.secondary_port =
                            (*d.inner).secondary.as_ref().map(port_of).filter(|p| *p != 0);
                        *snap_guard = snap;
                        drop(snap_guard);
                        let _ = (*d.inner).event_out.send(NodeEvent::TransportChanged(ev));
                    }
                }
                // directPaths(一期同款:枚举地址 × 主/副口端口;Windows 通道
                // 仍是 v4 wildcard,逐地址绑定归三期)
                let primary_port = inner.udp.local_addr().map(|a| a.port()).unwrap_or(0);
                let sec_port = (*d.inner)
                    .secondary
                    .as_ref()
                    .and_then(|s| s.local_addr().ok())
                    .map(|a| a.port());
                let addrs = crate::ifaddr::direct_path_addrs(primary_port, sec_port);
                if addrs.is_empty() {
                    eprintln!("[node] directPaths: 接口枚举无地址,保留上一轮灌注结果");
                } else {
                    unsafe { zt::ZT_Node_clearLocalInterfaceAddresses(d.node) };
                    let mut rejected = 0usize;
                    for a in &addrs {
                        let ss = sa::to_sockaddr_storage(a, None);
                        if unsafe { zt::ZT_Node_addLocalInterfaceAddress(d.node, &ss) } == 0 {
                            rejected += 1;
                        }
                    }
                    if rejected > 0 {
                        eprintln!("[node] directPaths: {rejected} 个地址被核心拒收");
                    }
                }
            }
            // 物理豁免集随 DHCP/地址变化刷新;空集同样保留旧值(getifaddrs
            // 瞬态失败时清空会把物理 LAN 直连误杀整整一个周期)
            let phys = crate::ifaddr::physical_v4_nets();
            if !phys.is_empty() {
                (*d.inner).phys_nets = phys;
            }
        }
        // TCP 隧道触发/回退:独立 2.5s 周期(TCP_RETRY_THROTTLE_MS)。不挂在上面
        // 30s 通道 tick 上——掉 UDP 后最坏要等 30s 才切隧道,恢复 UDP 后同样滞后
        if now - last_tcp_ms >= transport::TCP_RETRY_THROTTLE_MS {
            last_tcp_ms = now;
            // TCP 隧道:60s 无 global 直收触发 connect(2.5s 节流);
            // Established 且 30s 内有直收 → 主动关(fail forward,UDP 优先)
            let state = inner.tcp_state;
            if state != TcpTunnelState::Disabled {
                let since_rx = now - inner.last_global_rx_ms.load(Ordering::Relaxed);
                if state == TcpTunnelState::Established {
                    if since_rx < transport::TCP_FALLBACK_WINDOW_MS {
                        unsafe { (*d.inner).tcp_state = TcpTunnelState::Idle };
                        // 非阻塞投递:队列满时丢弃,下个周期重发(节流计时兜底防风暴)
                        let _ = inner.tcp_cmd_tx.try_send(transport::TcpCmd::Close);
                        let _ = inner.event_out.send(NodeEvent::TransportChanged(
                            "tcp tunnel closed (udp recovered)".into(),
                        ));
                    }
                } else if since_rx > transport::TCP_AFTER_MS
                    && now - last_tcp_attempt_ms > transport::TCP_RETRY_THROTTLE_MS
                {
                    if let Some(relay) = inner.relay {
                        last_tcp_attempt_ms = now;
                        // 非阻塞投递:队列满即 Err,保持当前状态(勿卡 Connecting),
                        // 节流已刷新防风暴,下个周期重试
                        if inner
                            .tcp_cmd_tx
                            .try_send(transport::TcpCmd::Connect(relay))
                            .is_ok()
                        {
                            unsafe { (*d.inner).tcp_state = TcpTunnelState::Connecting };
                        }
                    }
                }
            }
        }
        // 设备健康巡检节拍:Windows 侧检测适配器被外部重启等设备失效并自愈
        if now - last_health_ms >= HEALTH_TICK_MS {
            last_health_ms = now;
            if call_sink(&mut d.sink, &inner.running, "on_tick", |s| s.on_tick()).is_none() {
                return;
            }
        }
        // 网络配置回调 → 维护已 join 集合 + 送达 sink
        while let Ok((nwid, op, cfg)) = d.netcfg_rx.try_recv() {
            match op {
                NetConfigOp::Up | NetConfigOp::ConfigUpdate => {
                    if !current_networks.contains(&nwid) {
                        current_networks.push(nwid);
                    }
                    // 托管网段 = assigned + 非默认路由 target。路由维度必须有:
                    // 网关型网络会下发 LAN 网段(如 192.168.8.0/24)作为托管路由,
                    // 只看 assigned 拦不住落到这些网段的伪直连路径。默认路由必跳:
                    // routeViaZeroTier 下 target 是 0/0,拒掉会连行星根一起拒,
                    // 节点直接全黑
                    let mut nets = cfg.assigned.clone();
                    nets.extend(
                        cfg.routes.iter().filter(|r| r.target.prefix > 0).map(|r| r.target.clone()),
                    );
                    (*d.inner).managed_nets.insert(nwid, nets);
                }
                NetConfigOp::Down | NetConfigOp::Destroy => {
                    current_networks.retain(|&x| x != nwid);
                    (*d.inner).managed_nets.remove(&nwid);
                }
            }
            if call_sink(&mut d.sink, &inner.running, "on_net_config", |s| {
                s.on_net_config(nwid, op, cfg)
            })
            .is_none()
            {
                return;
            }
        }
        // 事件 → sink
        while let Ok(ev) = d.event_rx.try_recv() {
            if call_sink(&mut d.sink, &inner.running, "on_event", |s| s.on_event(ev)).is_none() {
                return;
            }
        }
        // 核心产出帧 → sink(由 sink 写设备;不得在此回喂 processVirtualNetworkFrame)
        while let Ok(f) = d.frame_rx.try_recv() {
            let FrameOut::Vnet { nwid, src, dst, eth, payload } = f;
            if call_sink(&mut d.sink, &inner.running, "on_frame", |s| {
                s.on_frame(nwid, src, dst, eth, &payload)
            })
            .is_none()
            {
                return;
            }
        }
        // 设备读出的帧 → processVirtualNetworkFrame(方向:设备→核心,与上面互斥)
        while let Ok(f) = d.frame_in_rx.try_recv() {
            if f.payload.is_empty() || f.nwid == 0 {
                continue;
            }
            let mut dl: i64 = 0;
            let rc = unsafe {
                zt::ZT_Node_processVirtualNetworkFrame(
                    d.node,
                    std::ptr::null_mut(),
                    now_ms(),
                    f.nwid,
                    f.src,
                    f.dst,
                    u32::from(f.eth),
                    0,
                    f.payload.as_ptr() as *const _,
                    f.payload.len() as _,
                    &mut dl,
                )
            };
            if dl > 0 && dl < d.deadline {
                d.deadline = dl;
            }
            if rc != zt::ZT_ResultCode_ZT_RESULT_OK {
                if is_fatal_rc(rc) {
                    if call_sink(&mut d.sink, &inner.running, "on_event", |s| {
                        s.on_event(NodeEvent::Fatal(format!("processVirtualNetworkFrame rc={rc}")))
                    })
                    .is_none()
                    {
                        return;
                    }
                } else if !pvnf_err_reported {
                    // 普通错误(如 leave/销毁后在途帧的 NETWORK_NOT_FOUND):
                    // 丢弃该帧即可,节点仍可用;按状态去重打 stderr 便于排查。
                    eprintln!("[node] processVirtualNetworkFrame 丢弃一帧 rc={rc}(网络已不在核心内)");
                    pvnf_err_reported = true;
                }
            } else {
                pvnf_err_reported = false;
            }
        }
        // 组播订阅:每 5000ms 对本机每个 IPv4 订阅 (ffffffffffff, ADI=IPv4 主机序)
        if now - last_mcast_ms >= MCAST_SCAN_MS {
            last_mcast_ms = now;
            let Some(ips) = call_sink(&mut d.sink, &inner.running, "local_ipv4s", |s| {
                s.local_ipv4s()
            }) else {
                return;
            };
            for nwid in &current_networks {
                for ip in &ips {
                    // ADI=IPv4 主机序;Win32 绑定下形参 c_ulong 为 32 位,类型天然成立
                    #[cfg(not(windows))]
                    let adi = u32::from(*ip) as libc::c_ulong;
                    #[cfg(windows)]
                    let adi = u32::from(*ip) as std::os::raw::c_ulong;
                    let _ = unsafe {
                        zt::ZT_Node_multicastSubscribe(
                            d.node,
                            std::ptr::null_mut(),
                            *nwid,
                            0xffff_ffff_ffff,
                            adi,
                        )
                    };
                }
            }
        }
        #[cfg(not(windows))]
        {
            // poll:池内全部 socket + 唤醒管道;最长等到位下一次后台任务。
            // socks 与 polls 前 socks.len() 个条目按索引一一对应(见 build_polls)
            let socks = inner.pool.all();
            let wake_idx = socks.len();
            let timeout = ((d.deadline - now_ms()).clamp(1, i64::from(POLL_MAX_MS))) as i32;
            expected_wake_ms = now_ms() + i64::from(timeout);
            let n = unsafe { libc::poll(polls.as_mut_ptr(), polls.len() as libc::nfds_t, timeout) };
            if n > 0 {
                for (i, b) in socks.iter().enumerate() {
                    if polls[i].revents & libc::POLLIN == 0 {
                        continue;
                    }
                    // 排空该 socket 当前可读包;每包以收包 socket 自身 fd 为
                    // localSocket 喂核心——(远端地址, localSocket) 是路径身份
                    // 二元组,池化后「从哪个接口收到」进入身份,对端探测回包
                    // 得以精确锚定接口(G2 路径身份精度)
                    loop {
                        match b.sock.recv_from(&mut buf) {
                            Ok((len, from)) if len > 0 => {
                                // UDP 存活计时(通道 tick 判 TCP 隧道触发/回退
                                // 用):只认 roots 来源,互联网噪声不刷新
                                if transport::is_udp_alive_source(&inner.udp_alive_sources, &from)
                                {
                                    inner.last_global_rx_ms.store(now_ms(), Ordering::Relaxed);
                                }
                                let sa = sa::to_sockaddr_storage(&from, None);
                                let mut dl: i64 = 0;
                                let _ = unsafe {
                                    zt::ZT_Node_processWirePacket(
                                        d.node,
                                        std::ptr::null_mut(),
                                        now_ms() as _,
                                        b.id(),
                                        &sa,
                                        buf.as_ptr() as *const _,
                                        len as _,
                                        &mut dl,
                                    )
                                };
                                if dl > 0 && dl < d.deadline {
                                    d.deadline = dl;
                                }
                            }
                            _ => break,
                        }
                    }
                }
                if polls[wake_idx].revents & libc::POLLIN != 0 {
                    let mut b = [0u8; 64];
                    let _ =
                        unsafe { libc::read(polls[wake_idx].fd, b.as_mut_ptr() as *mut _, b.len()) };
                }
            }
            // POLLERR/POLLNVAL:fd 级异常,两者后果天差地别。NVAL = fd 无效
            // (池/数组失步才会发生,属实现缺陷,置 running=false 退出防忙转);
            // ERR 多为暂态(如 ICMP 差错),只打 stderr 日志,不发 Fatal。日志
            // 按状态保持去重(重建 polls 时随数组一并复位)
            for (i, p) in polls.iter().enumerate() {
                let err = p.revents & libc::POLLERR != 0;
                let nval = p.revents & libc::POLLNVAL != 0;
                if !err && !nval {
                    poll_reported[i] = false;
                    continue;
                }
                let what = if i < wake_idx {
                    format!("池 socket({})", socks[i].ifname)
                } else {
                    "唤醒管道".to_string()
                };
                let kind = if nval { "POLLNVAL(fd 无效)" } else { "POLLERR(多为暂态,已忽略)" };
                if !poll_reported[i] {
                    poll_reported[i] = true;
                    eprintln!("[driver] {what} poll 异常: {kind}");
                }
                if nval {
                    inner.running.store(false, Ordering::SeqCst);
                    return;
                }
            }
        }
        #[cfg(windows)]
        {
            // UDP 读线程投递的物理包 → processWirePacket;每包都可能推进 deadline
            while let Ok((pkt, from, sock_id)) = d.udp_rx.try_recv() {
                if pkt.is_empty() {
                    continue;
                }
                // UDP 存活计时(主/副口同款,通道 tick 判 TCP 触发/回退用):
                // 只认 roots 来源,互联网噪声不刷新
                if transport::is_udp_alive_source(&inner.udp_alive_sources, &from) {
                    inner.last_global_rx_ms.store(now_ms(), Ordering::Relaxed);
                }
                let sa = sa::to_sockaddr_storage(&from, None);
                let mut dl: i64 = 0;
                let _ = unsafe {
                    zt::ZT_Node_processWirePacket(
                        d.node,
                        std::ptr::null_mut(),
                        now_ms() as _,
                        sock_id,
                        &sa,
                        pkt.as_ptr() as *const _,
                        pkt.len() as _,
                        &mut dl,
                    )
                };
                if dl > 0 && dl < d.deadline {
                    d.deadline = dl;
                }
            }
            // 等待:下一次后台任务 deadline,或任一通道唤醒(等价原 poll 语义)。
            // 帧入/命令/wake 各通道都会先于下一圈被消费,这里只负责"睡到点"。
            let tick = ((d.deadline - now_ms()).clamp(1, i64::from(WAKE_MAX_MS))) as u64;
            expected_wake_ms = now_ms() + tick as i64;
            match d.wake_rx.recv_timeout(Duration::from_millis(tick)) {
                Ok(_) => {
                    // 排空积压的唤醒字节(合并为一次提前醒)
                    while d.wake_rx.try_recv().is_ok() {}
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    // 发送端随 Inner 消失:视为停机信号
                    inner.running.store(false, Ordering::SeqCst);
                    return;
                }
            }
        }
        // TCP 隧道上抛:状态转换记事件;包按 TCP 哨兵路径喂核心(两平台公共区:
        // Unix 在 poll 等待之后、Windows 在 udp_rx 排空之后;TCP 线程投包后
        // 都会唤醒本线程,故无额外时延)
        while let Ok(up) = d.tcp_up_rx.try_recv() {
            match up {
                transport::TcpUp::Connected => {
                    unsafe { (*d.inner).tcp_state = TcpTunnelState::Established };
                    let _ = inner.event_out.send(NodeEvent::TransportChanged(
                        "tcp tunnel established".into(),
                    ));
                }
                transport::TcpUp::Down(reason) => {
                    unsafe {
                        (*d.inner).tcp_state = if inner.relay.is_some() {
                            TcpTunnelState::Idle
                        } else {
                            TcpTunnelState::Disabled
                        };
                    }
                    let _ = inner
                        .event_out
                        .send(NodeEvent::TransportChanged(format!("tcp tunnel down: {reason}")));
                }
                transport::TcpUp::Packet(payload, from) => {
                    let sa = sa::to_sockaddr_storage(&from, None);
                    let mut dl: i64 = 0;
                    // G6 官方语义:隧道收包喂 -1(OneService.cpp:3769),核心把
                    // 该路径记为「未指定 socket」,后续 keepalive 从全部 UDP
                    // socket 发出——UDP 一恢复即自然 fail-forward,不再等 30s
                    // 窗口强关隧道。伪地址仅占位,同官方。隧道收包不计 UDP
                    // 存活计时(is_udp_alive_source 只认 roots,不变)
                    let _ = unsafe {
                        zt::ZT_Node_processWirePacket(
                            d.node,
                            std::ptr::null_mut(),
                            now_ms() as _,
                            -1,
                            &sa,
                            payload.as_ptr() as *const _,
                            payload.len() as _,
                            &mut dl,
                        )
                    };
                    if dl > 0 && dl < d.deadline {
                        d.deadline = dl;
                    }
                }
            }
        }
        // TCP 状态快照同步(clone-改-写回,单次短锁):覆盖本圈 tick 置的
        // Connecting 与上面的 Connected/Down 转换,查询线程只见前后态不见中间态
        if tcp_snap != inner.tcp_state {
            tcp_snap = inner.tcp_state;
            let mut snap_guard = (*d.inner).transport_pub.lock().unwrap();
            let mut snap = snap_guard.clone();
            snap.tcp = inner.tcp_state;
            *snap_guard = snap;
        }
        if !inner.running.load(Ordering::SeqCst) {
            return;
        }
    }
}

/// UDP 读线程(Windows):阻塞 recv_from → `(payload, from, sock_id)` 投通道
/// → 唤醒驱动线程。读超时(start 期已设)使循环可周期性检查 running,保证可被关停。
///
/// 唤醒对齐 Unix poll 语义:fd 可读即唤醒驱动线程,包不等待下一 tick;
/// 每包只唤醒一次,驱动线程每圈把 udp_rx 排空后再睡,不忙转。
///
/// 错误策略:
/// - 读超时/WouldBlock:正常轮询出口,回到循环头检查 running;
/// - ConnectionReset/ConnectionRefused:Windows 特有 —— 此前 send 到某地址
///   收到 ICMP port-unreachable 后,下一次 recv 会报 WSAECONNRESET。必须
///   忽略,否则一次不可达就把读线程打死(ZeroTier 官方同款处理);
/// - 其他错误退避 200ms 继续,不因一次 IO 抖动永久退出。
#[cfg(windows)]
fn run_udp_reader(
    sock: UdpSocket,
    running: Arc<AtomicBool>,
    // 副口独立开关(主口 None):own=false 停本线程,主开关 running=false 一并停全部
    own: Option<Arc<AtomicBool>>,
    tx: Sender<(Vec<u8>, SocketAddr, i64)>,
    wake: Sender<u8>,
    sock_id: i64,
) {
    let mut buf = vec![0u8; PHY_BUF];
    // 兜底:克隆端不继承读超时的平台差异下,这里再设一次,保证关停可被响应
    let _ = sock.set_read_timeout(Some(Duration::from_millis(UDP_READ_TIMEOUT_MS)));
    let own_alive =
        || own.as_ref().map(|o| o.load(Ordering::SeqCst)).unwrap_or(true);
    while running.load(Ordering::SeqCst) && own_alive() {
        match sock.recv_from(&mut buf) {
            Ok((len, from)) if len > 0 => {
                if tx.send((buf[..len].to_vec(), from, sock_id)).is_err() {
                    // 驱动线程已退出,通道对端不在了
                    return;
                }
                // 先投包再唤醒:驱动线程醒来即从 udp_rx 排空消费
                let _ = wake.send(1);
            }
            Ok(_) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                        | io::ErrorKind::ConnectionReset
                        | io::ErrorKind::ConnectionRefused
                ) => {}
            Err(e) => {
                eprintln!("[udp-reader] recv 错误(退避 200ms 继续): {e}");
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
}

/// Windows 副口读线程(重)拉起(仅驱动线程,通道 tick 换绑时调用):
/// 先停旧读线程(own=false,50ms 读超时内退出),再克隆 socket spawn 新线程,
/// 返回保留在 Inner 的原 socket 供 wire_send。spawn 失败仅告警(副口退化成
/// 只发不收,与官方「起不来则无副口」同级降级,不影响主口)。
///
/// # Safety
/// `d.inner` 须为 start() 中有效分配且驱动线程存活期间不被释放(shutdown
/// 顺序保证);Inner 仅由驱动线程触达,经裸指针写 `sec_reader_running` 安全。
#[cfg(windows)]
unsafe fn spawn_secondary_reader(d: &Driver, sec: Option<UdpSocket>) -> Option<UdpSocket> {
    let Some(sock) = sec else { return None };
    // 旧读线程退出后其 socket 克隆随之释放;旧 socket 已由调用方先 drop
    if let Some(old) = (*d.inner).sec_reader_running.take() {
        old.store(false, Ordering::SeqCst);
    }
    // winsock SOCKET:核心按此值回程匹配副口,须为 Inner 持有的原 socket 句柄值
    // (Windows try_clone 返回新句柄,与原值不等);须在克隆 move 走前取值
    let sock_id = sock.as_raw_socket() as i64;
    let Ok(rd) = sock.try_clone() else {
        eprintln!("[node] 副口读线程克隆 socket 失败,副口暂只发不收");
        return Some(sock);
    };
    let own = Arc::new(AtomicBool::new(true));
    let spawned = std::thread::Builder::new()
        .name("zt-udp-sec-reader".into())
        .spawn({
            let own = Arc::clone(&own);
            let running_main = Arc::clone(&(*d.inner).running);
            let tx = d.udp_tx.clone();
            let wake = (*d.inner).wake_tx.clone();
            move || run_udp_reader(rd, running_main, Some(own), tx, wake, sock_id)
        });
    match spawned {
        Ok(_) => (*d.inner).sec_reader_running = Some(own),
        Err(e) => eprintln!("[node] 副口读线程重启失败,副口暂只发不收: {e}"),
    }
    Some(sock)
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("系统时间早于 UNIX_EPOCH")
        .as_millis() as i64
}

// ===== 6 个回调 glue:uptr 还原 Inner,内部禁 panic/禁 unwrap =====

/// ZT_StateObjectType -> store 对象种类;None = 未知对象。
fn map_state_obj(o: zt::ZT_StateObjectType, put: bool) -> Option<zt_obj> {
    use zt::ZT_StateObjectType_ZT_STATE_OBJECT_IDENTITY_PUBLIC as PUB;
    use zt::ZT_StateObjectType_ZT_STATE_OBJECT_IDENTITY_SECRET as SECRET;
    use zt::ZT_StateObjectType_ZT_STATE_OBJECT_MOON as MOON;
    use zt::ZT_StateObjectType_ZT_STATE_OBJECT_NETWORK_CONFIG as NETCONF;
    use zt::ZT_StateObjectType_ZT_STATE_OBJECT_PEER as PEER;
    use zt::ZT_StateObjectType_ZT_STATE_OBJECT_PLANET as PLANET;
    use zt_obj::*;
    match (o, put) {
        (PUB, _) => Some(IdentityPublic),
        (SECRET, _) => Some(IdentitySecret),
        (PLANET, false) => Some(PlanetGet),
        (PLANET, true) => Some(PlanetPut),
        (MOON, _) => Some(Moon),
        (PEER, _) => Some(Peer),
        (NETCONF, _) => Some(NetworkConfig),
        _ => None,
    }
}

unsafe extern "C" fn state_get(
    _n: *mut zt::ZT_Node,
    uptr: *mut core::ffi::c_void,
    _t: *mut core::ffi::c_void,
    obj: zt::ZT_StateObjectType,
    id: *const u64,
    buf: *mut core::ffi::c_void,
    len: core::ffi::c_uint,
) -> core::ffi::c_int {
    if uptr.is_null() || id.is_null() {
        return -2;
    }
    let inner = &*(uptr as *const Inner);
    let Some(o) = map_state_obj(obj, false) else { return -2 };
    let ids = &*(id as *const [u64; 2]);
    inner.store.get(o, ids, buf as *mut u8, len as usize) as core::ffi::c_int
}

/// 核心 typedef 为 void 返回(删除以 len == -1 表达),无错误回报通道。
unsafe extern "C" fn state_put(
    _n: *mut zt::ZT_Node,
    uptr: *mut core::ffi::c_void,
    _t: *mut core::ffi::c_void,
    obj: zt::ZT_StateObjectType,
    id: *const u64,
    data: *const core::ffi::c_void,
    len: core::ffi::c_int,
) {
    if uptr.is_null() || id.is_null() {
        return;
    }
    let inner = &*(uptr as *const Inner);
    let Some(o) = map_state_obj(obj, true) else { return };
    let ids = &*(id as *const [u64; 2]);
    // planet 回写用 PlanetPut(根下 planet 文件);identity.secret/planet 强制 0600
    let secure = matches!(
        obj,
        zt::ZT_StateObjectType_ZT_STATE_OBJECT_IDENTITY_SECRET
            | zt::ZT_StateObjectType_ZT_STATE_OBJECT_PLANET
    );
    let _ = inner.store.put(o, ids, data as *const u8, len as isize, secure);
}

unsafe extern "C" fn wire_send(
    _n: *mut zt::ZT_Node,
    uptr: *mut core::ffi::c_void,
    _t: *mut core::ffi::c_void,
    local_socket: i64,
    remote: *const zt::sockaddr_storage,
    data: *const core::ffi::c_void,
    len: core::ffi::c_uint,
    _ttl: core::ffi::c_uint,
) -> core::ffi::c_int {
    if uptr.is_null() {
        return -1;
    }
    let inner = &*(uptr as *const Inner);
    let Some(addr) = sa::from_sockaddr_storage(remote) else { return -1 };
    let bytes = if data.is_null() {
        &[][..]
    } else {
        std::slice::from_raw_parts(data as *const u8, len as usize)
    };
    // TCP 隧道状态(仅驱动线程读写):Established 时 global IPv4 出包镜像入隧道
    let tcp_open = inner.tcp_state == TcpTunnelState::Established;
    let plan = transport::plan_wire(local_socket, tcp_open, addr);
    // 发送 socket 全集与对应的 localSocket 身份值(主口组 + 副口组;wildcard
    // 回落条目也是组员)。仅驱动线程触达(回调发生在驱动线程 process* 内),
    // 无并发;Windows 维持主口 + 副口 wildcard 旧形态
    #[cfg(not(windows))]
    let (socks, ids): (Vec<&UdpSocket>, Vec<i64>) = {
        let all = inner.pool.all();
        (
            all.iter().map(|b| &b.sock).collect(),
            all.iter().map(|b| b.id()).collect(),
        )
    };
    #[cfg(windows)]
    let (socks, ids): (Vec<&UdpSocket>, Vec<i64>) = {
        let mut s = vec![&inner.udp];
        if let Some(sec) = &inner.secondary {
            s.push(sec);
        }
        let ids = s.iter().map(|sock| sock_id(sock)).collect();
        (s, ids)
    };
    // 返回语义 = 官方「任一路成功即 0」:冗余通道互不连坐,全部失败才报 -1
    // 让核心按路径失败处理
    let mut sent = false;
    for route in &plan.udp {
        match route {
            // 二期起 plan_wire 不再产出;变体保留(Task 5 后哨兵走 All)
            transport::WireRoute::Tcp => {}
            transport::WireRoute::All => {
                for s in &socks {
                    if s.send_to(bytes, addr).is_ok() {
                        sent = true;
                    }
                }
            }
            transport::WireRoute::Specific(fd) => match ids.iter().position(|id| id == fd) {
                // 指定 socket 精确单发:数据包不冗余(官方同款)
                Some(i) => {
                    if socks[i].send_to(bytes, addr).is_ok() {
                        sent = true;
                    }
                }
                // fd 已不在服务层 socket 集中(换绑/增删后的旧值)→ 回落全集。
                // 旧实现这里静默改走主口假成功(一期遗留 Minor)
                None => {
                    for s in &socks {
                        if s.send_to(bytes, addr).is_ok() {
                            sent = true;
                        }
                    }
                }
            },
        }
    }
    // TCP 镜像发送:编码为伪 TLS 帧后投给 TCP 线程。try_send 满即丢
    // (对齐官方 writeq,不阻塞驱动线程),通道断开(TCP 线程已退出)同样
    // 忽略;成功入队计一路成功
    if plan.mirror_tcp {
        if let SocketAddr::V4(v4) = addr {
            let mut frame = Vec::with_capacity(bytes.len() + 12);
            transport::codec::encode_frame(&v4, bytes, &mut frame);
            if inner.tcp_cmd_tx.try_send(transport::TcpCmd::Send(frame)).is_ok() {
                sent = true;
            }
        }
    }
    if sent {
        0
    } else {
        -1
    }
}

unsafe extern "C" fn vnet_frame(
    _n: *mut zt::ZT_Node,
    uptr: *mut core::ffi::c_void,
    _t: *mut core::ffi::c_void,
    nwid: u64,
    _nuptr: *mut *mut core::ffi::c_void,
    src: u64,
    dst: u64,
    eth: core::ffi::c_uint,
    _vlan: core::ffi::c_uint,
    data: *const core::ffi::c_void,
    len: core::ffi::c_uint,
) {
    if uptr.is_null() {
        return;
    }
    let inner = &*(uptr as *const Inner);
    let payload = if data.is_null() || len == 0 {
        Vec::new()
    } else {
        std::slice::from_raw_parts(data as *const u8, len as usize).to_vec()
    };
    let _ = inner.frame_out.send(FrameOut::Vnet { nwid, src, dst, eth: eth as u16, payload });
}

unsafe extern "C" fn vnet_config(
    _n: *mut zt::ZT_Node,
    uptr: *mut core::ffi::c_void,
    _t: *mut core::ffi::c_void,
    nwid: u64,
    _nuptr: *mut *mut core::ffi::c_void,
    op: zt::ZT_VirtualNetworkConfigOperation,
    cfg: *const zt::ZT_VirtualNetworkConfig,
) -> core::ffi::c_int {
    if uptr.is_null() || cfg.is_null() {
        return 0;
    }
    let inner = &*(uptr as *const Inner);
    // 拷贝后经通道交驱动线程转 sink(Task 3);回调内不得调用 node 方法(死锁)
    let op = match op {
        zt::ZT_VirtualNetworkConfigOperation_ZT_VIRTUAL_NETWORK_CONFIG_OPERATION_UP => NetConfigOp::Up,
        zt::ZT_VirtualNetworkConfigOperation_ZT_VIRTUAL_NETWORK_CONFIG_OPERATION_CONFIG_UPDATE => {
            NetConfigOp::ConfigUpdate
        }
        zt::ZT_VirtualNetworkConfigOperation_ZT_VIRTUAL_NETWORK_CONFIG_OPERATION_DOWN => NetConfigOp::Down,
        zt::ZT_VirtualNetworkConfigOperation_ZT_VIRTUAL_NETWORK_CONFIG_OPERATION_DESTROY => {
            NetConfigOp::Destroy
        }
        _ => return 0,
    };
    let copy = NetConfig::from_zt(&*cfg);
    let _ = inner.netcfg_out.send((nwid, op, copy));
    0
}

unsafe extern "C" fn on_event(
    _n: *mut zt::ZT_Node,
    uptr: *mut core::ffi::c_void,
    _t: *mut core::ffi::c_void,
    ev: zt::ZT_Event,
    _meta: *const core::ffi::c_void,
) {
    if uptr.is_null() {
        return;
    }
    let inner = &*(uptr as *const Inner);
    // 映射:UP/DOWN/ONLINE/OFFLINE/IDENTITY_COLLISION;TRACE/REMOTE_TRACE 忽略
    let mapped = match ev {
        zt::ZT_Event_ZT_EVENT_UP => Some(NodeEvent::Up),
        zt::ZT_Event_ZT_EVENT_ONLINE => Some(NodeEvent::Online),
        zt::ZT_Event_ZT_EVENT_OFFLINE => Some(NodeEvent::Offline),
        zt::ZT_Event_ZT_EVENT_DOWN => Some(NodeEvent::Down),
        zt::ZT_Event_ZT_EVENT_FATAL_ERROR_IDENTITY_COLLISION => Some(NodeEvent::IdentityCollision),
        _ => None,
    };
    if let Some(e) = mapped {
        let _ = inner.event_out.send(e);
    }
}

/// pathCheckFunction:远端地址落在任一已 join 网络的托管网段内 → 拒绝(0),
/// 防 ZT 流量走 ZT 隧道递归。托管网段含 assigned 地址(含 netmask)与非默认
/// 路由的 target——网关型网络会广告 LAN 网段(如 192.168.8.0/24)作托管路由,
/// 只看 assigned 拦不住经隧道的伪直连路径。例外:目标在本机物理网卡同网段
/// (phys_nets)时放行,内核连接路由优先于 ZT 托管路由,探测包走物理口直发。
/// 与 netcfg 消费同在驱动线程,无并发。
unsafe extern "C" fn path_check(
    _n: *mut zt::ZT_Node,
    uptr: *mut core::ffi::c_void,
    _t: *mut core::ffi::c_void,
    _ztaddr: u64,
    _local_socket: i64,
    remote: *const zt::sockaddr_storage,
) -> core::ffi::c_int {
    if uptr.is_null() || remote.is_null() {
        return 1;
    }
    let inner = &*(uptr as *const Inner);
    let Some(addr) = sa::from_sockaddr_storage(remote) else { return 1 };
    // 物理豁免:目标在本机物理网卡同网段,内核连接路由优先于 ZT 托管
    // 路由,探测包从物理口直发,放行
    if inner.phys_nets.iter().any(|n| n.contains(addr.ip())) {
        return 1;
    }
    for nets in inner.managed_nets.values() {
        for net in nets {
            if net.contains(addr.ip()) {
                return 0;
            }
        }
    }
    1
}

/// socket 的 localSocket 身份值(Unix = fd,Windows = SOCKET 句柄值)。
/// 与收包侧喂 processWirePacket 的值必须同源——核心按 (远端地址, localSocket)
/// 二元组识别路径,两端不一致即路径身份断裂
fn sock_id(s: &UdpSocket) -> i64 {
    #[cfg(not(windows))]
    {
        s.as_raw_fd() as i64
    }
    #[cfg(windows)]
    {
        s.as_raw_socket() as i64
    }
}

/// socket 本地端口(取不到时 0,快照侧以 0 视为无效端口)。仅 Windows 分支
/// 消费(Unix 快照改走 BoundPool::primary_port/secondary_port)
#[cfg(windows)]
fn port_of(s: &UdpSocket) -> u16 {
    s.local_addr().map(|a| a.port()).unwrap_or(0)
}

/// TCP 隧道线程:阻塞 connect/读写,与驱动线程经 TcpCmd/TcpUp 通道互通
/// (平台无关,std 阻塞 IO)。
///
/// 架构红线:本线程绝不触 Inner 指针——只持 cmd_rx/up_tx/唤醒闭包/running
/// Arc 的克隆;Inner 全部字段读写仍在驱动线程。状态机推进(Idle/Connecting/
/// Established)由驱动线程在 TcpUp 消费处完成,本线程只如实上抛事实。
///
/// 退出条件:running=false(50ms 循环周期内响应)或 cmd_rx 断开
/// (Cmd::Close 由驱动主动关隧道用,非退出信号)。
///
/// 错误策略:connect 失败/IO 错误 → Up::Down 上抛,状态回 Idle,重连节流
/// 由驱动 tick 控制(2.5s),本线程不自行重试。
fn run_tcp_tunnel(
    cmd_rx: Receiver<transport::TcpCmd>,
    up_tx: Sender<transport::TcpUp>,
    wake: Box<dyn Fn() + Send>,
    running: Arc<AtomicBool>,
) {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::time::Duration;
    let mut stream: Option<TcpStream> = None;
    let mut dec = transport::codec::Decoder::new();
    let mut buf = [0u8; 16_384];
    let (major, minor, rev) = NodeHandle::core_version();
    loop {
        if !running.load(Ordering::SeqCst) {
            return;
        }
        match cmd_rx.recv_timeout(Duration::from_millis(50)) {
            Ok(transport::TcpCmd::Connect(relay)) => {
                if stream.take().is_some() {
                    let _ = up_tx.send(transport::TcpUp::Down("reconnect".into()));
                }
                match TcpStream::connect_timeout(&relay, Duration::from_secs(5)) {
                    Ok(mut s) => {
                        let _ = s.set_nodelay(true);
                        let _ = s.set_read_timeout(Some(Duration::from_millis(50)));
                        // 写超时:链路停滞(middlebox 黑洞等)时 write_all 不得永久阻塞,
                        // 否则积压填满队列后驱动线程的控制 send 也会挂起(节点冻结)
                        let _ = s.set_write_timeout(Some(Duration::from_secs(5)));
                        let mut hello = Vec::with_capacity(9);
                        transport::codec::encode_hello(major as u8, minor as u8, rev as u16, &mut hello);
                        if s.write_all(&hello).is_ok() {
                            stream = Some(s);
                            let _ = up_tx.send(transport::TcpUp::Connected);
                        } else {
                            let _ = up_tx.send(transport::TcpUp::Down("hello 写失败".into()));
                        }
                    }
                    Err(e) => {
                        let _ = up_tx.send(transport::TcpUp::Down(format!("connect 失败: {e}")));
                    }
                }
                wake();
            }
            Ok(transport::TcpCmd::Send(frame)) => {
                if let Some(s) = stream.as_mut() {
                    if s.write_all(&frame).is_err() {
                        stream = None;
                        let _ = up_tx.send(transport::TcpUp::Down("写失败".into()));
                        wake();
                    }
                }
                // 无连接时帧静默丢弃:驱动侧状态机已在 Idle,不再投新帧
            }
            Ok(transport::TcpCmd::Close) => {
                stream = None;
                let _ = up_tx.send(transport::TcpUp::Down("驱动侧主动关闭".into()));
                wake();
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
        }
        if let Some(s) = stream.as_mut() {
            match s.read(&mut buf) {
                Ok(0) => {
                    stream = None;
                    let _ = up_tx.send(transport::TcpUp::Down("对端关闭".into()));
                    wake();
                }
                Ok(n) => match dec.feed(&buf[..n]) {
                    Ok(frames) => {
                        for f in frames {
                            if let transport::codec::Frame::Packet { peer, payload } = f {
                                if up_tx
                                    .send(transport::TcpUp::Packet(payload, SocketAddr::V4(peer)))
                                    .is_err()
                                {
                                    return;
                                }
                            }
                            // Frame::Hello:服务端不回 HELLO,出现即忽略
                        }
                        wake();
                    }
                    Err(_) => {
                        stream = None;
                        dec = transport::codec::Decoder::new();
                        let _ = up_tx.send(transport::TcpUp::Down("流解码错误".into()));
                        wake();
                    }
                },
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock
                            | std::io::ErrorKind::TimedOut
                            | std::io::ErrorKind::Interrupted
                    ) => {}
                Err(e) => {
                    stream = None;
                    let _ = up_tx.send(transport::TcpUp::Down(format!("读失败: {e}")));
                    wake();
                }
            }
        }
    }
}
