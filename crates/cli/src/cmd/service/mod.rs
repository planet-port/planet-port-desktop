//! `planet-port service <install|uninstall|start|stop|status|logs>` 服务管理。
//!
//! 平台服务管理(macOS launchd / Linux systemd / Windows SCM)收敛在同名子
//! 模块 macos/linux/windows 中,经 cfg 编译期选择;本模块只放平台无关的命令
//! 分发与公共流程(HTTP 探测、root/管理员校验、原子拷贝、进度输出)。平台
//! 接口见 macos.rs/linux.rs/windows.rs 头部注释。

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "windows")]
use windows as platform;

// install.rs 依赖的平台落盘入口与 CLI 安装路径;uninstall.rs 依赖的服务卸载
// 「做事」层/工具本体删除/数据清除入口与数据目录位置(其余常量仅平台内部使用)
pub(crate) use platform::{
    clear_data, install_cli, uninstall_service, uninstall_tool, DATA_DIR, CLI_BIN,
};

use crate::client::{CliError, Client};
use crate::output::print_json;
use planet_port_api::endpoints;
use planet_port_api::port_file;
use std::fs;
use std::path::Path;

#[derive(Clone, clap::Subcommand)]
pub enum ServiceCmd {
    /// 安装系统服务(launchd/systemd,拷贝二进制并写服务定义,需 root)
    Install,
    /// 卸载系统服务(不删二进制与数据,需 root)
    Uninstall,
    /// 启动 daemon(经系统服务管理器,需 root)
    Start,
    /// 停止 daemon(SIGTERM 走优雅退出,需 root)
    Stop,
    /// 查看 daemon 运行状态(无需 root)
    Status,
    /// 查看 daemon 日志(tail;--follow 持续跟踪)
    Logs {
        /// 显示末尾 N 行
        #[arg(long, default_value_t = 50)]
        lines: usize,
        /// 持续跟踪(类似 tail -f)
        #[arg(long)]
        follow: bool,
    },
}

pub fn run(cmd: ServiceCmd, json: bool) -> Result<(), CliError> {
    match cmd {
        ServiceCmd::Install => {
            require_root();
            platform::install(json);
        }
        ServiceCmd::Uninstall => {
            require_root();
            uninstall(json);
        }
        ServiceCmd::Start => {
            require_root();
            platform::start(json);
        }
        ServiceCmd::Stop => {
            require_root();
            platform::stop(json);
        }
        ServiceCmd::Status => status(json)?,
        ServiceCmd::Logs { lines, follow } => platform::logs(lines, follow),
    }
    Ok(())
}

/// 变更进度回执:文本模式走 stdout;`-j` 模式 stdout 让位给结果 JSON,人话转 stderr
pub(crate) fn progress(json: bool, msg: String) {
    if json {
        eprintln!("{msg}");
    } else {
        println!("{msg}");
    }
}

/// `-j` 模式的机器回执:stdout 唯一一条 JSON;文本模式无输出
pub(crate) fn json_done(json: bool, v: serde_json::Value) {
    if json {
        print_json(&v);
    }
}

// ---- 公共流程 ----

// 特权校验按平台分叉:unix 看 euid(=0);Windows 无 root 概念,等价校验是
// 管理员令牌,收敛在平台实现(退出码 2 对齐)。libc::geteuid 在 windows 目标
// 不存在,不能共用一支
#[cfg(not(target_os = "windows"))]
pub(crate) fn require_root() {
    // euid 判定须真实:root 判断不准会误导安装失败原因(libc 已是 workspace 依赖)
    if unsafe { libc::geteuid() } != 0 {
        eprintln!("{}", rust_i18n::t!("cli.service.needRoot"));
        std::process::exit(2);
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn require_root() {
    platform::require_admin();
}

/// install.rs 步骤 4 转发:服务安装(装载/拉起)交给平台实现
pub(crate) fn install(json: bool) {
    platform::install(json);
}

/// `service uninstall` 完整流程:平台「做事」层 + 服务侧收尾回执。顶层
/// `planet-port uninstall` 只复用做事层(uninstall_service)并自出回执,
/// 不经本函数——否则「文件保留/删除」两说自相矛盾
fn uninstall(json: bool) {
    platform::uninstall_service(json);
    progress(json, platform::uninstalled_msg());
    progress(
        json,
        rust_i18n::t!("cli.service.dataKept", dir = DATA_DIR).to_string(),
    );
    json_done(json, serde_json::json!({"result": "ok"}));
}

/// 二进制更新用「临时文件 + rename」原子替换:直接 fs::copy 覆盖正在运行的
/// 二进制会因文本文件忙(macOS ETXTBSY)失败,rename 换 inode 则不受影响。
pub(crate) fn copy_exe(src: &Path, dst: &str) {
    let tmp = Path::new(dst).with_extension("tmp");
    let _ = fs::remove_file(&tmp);
    if let Err(e) = fs::copy(src, &tmp) {
        eprintln!("{}", rust_i18n::t!("cli.service.copyFailed", src = src.display(), dst = tmp.display(), e = e));
        std::process::exit(1);
    }
    if let Err(e) = fs::rename(&tmp, dst) {
        let _ = fs::remove_file(&tmp);
        eprintln!("{}", rust_i18n::t!("cli.service.renameFailed", path = dst, e = e));
        std::process::exit(1);
    }
}

/// 定位与当前可执行文件同目录的 daemon 二进制:CLI 运行时取兄弟
/// planet-portd,从 daemon 自身运行时用自身;找不到则报错退出 1。
/// 仅 unix 平台:Windows 二进制带 .exe 后缀,按无后缀名比对命不中,
/// windows.rs 另有同构实现
#[cfg(not(target_os = "windows"))]
pub(crate) fn locate_daemon_src() -> std::path::PathBuf {
    let exe = std::env::current_exe().unwrap_or_else(|e| {
        eprintln!("{}", rust_i18n::t!("cli.service.exeNotFound", e = e));
        std::process::exit(1);
    });
    // macOS 的 current_exe 原样返回调用路径、不解析软链:经 PATH 入口
    // (/usr/local/bin/planet-port → 统一 bin 目录真身)运行时,兄弟查找会落进
    // /usr/local/bin,那里只有 CLI 软链没有 daemon。先解析到真身再找;
    // 解析失败退回原路径,保持 Linux 等已解析平台的既有行为
    let exe = fs::canonicalize(&exe).unwrap_or(exe);
    if exe.file_name().and_then(|n| n.to_str()) == Some("planet-portd") {
        return exe;
    }
    let sibling = exe.parent().unwrap_or_else(|| std::path::Path::new(".")).join("planet-portd");
    if !sibling.exists() {
        eprintln!(
            "{}",
            rust_i18n::t!(
                "cli.service.daemonMissing",
                dir = exe.parent().map(|p| p.display().to_string()).unwrap_or_default(),
                // 二进制名由调用方给:Windows 侧带 .exe 后缀(与实际文件名一致)
                name = "planet-portd"
            )
        );
        std::process::exit(1);
    }
    sibling
}

/// 探测 daemon 是否在线:HTTP 有应答(含 401)即在线,返回端口。
/// 尊重 PLANET_PORT_URL:env 指向哪就探哪(旧版恒探真实 daemon,排障误导)
pub(crate) fn probe_online() -> Option<u16> {
    let client = Client::new_lenient(std::env::var("PLANET_PORT_URL").ok());
    match client.get_json(endpoints::version()) {
        Ok(_) | Err(CliError::Api(..)) => {
            Some(read_port_file().unwrap_or_else(|| port_of(client.base())))
        }
        Err(_) => None,
    }
}

/// 轮询等待 daemon HTTP 接口应答(在线),达成返回 true,超时返回 false。
/// 每次探测都按新 port 文件构造:启动可能绑定新端口,旧值会失效
pub(crate) fn wait_online(timeout: std::time::Duration) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if probe_online().is_some() {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(400));
    }
}

// ---- 工具 ----

/// 读 port 文件(daemon 启动写入;存在即活性信号)
pub(crate) fn read_port_file() -> Option<u16> {
    fs::read_to_string(port_file()).ok()?.trim().parse().ok().filter(|p| *p != 0)
}

/// 从 base URL 提取端口(兜底展示用)
pub(crate) fn port_of(base: &str) -> u16 {
    base.rsplit(':').next().and_then(|p| p.parse().ok()).unwrap_or(0)
}

// ---- 安装布局决策(纯函数,便于单测) ----

// Linux 落盘使用的迁移决策;linux.rs 经 cfg 只在 Linux 编译,决策逻辑上收到
// 本模块,单测才能在 mac 开发机随 cargo test 一并跑(test 目标下其余平台也编译)
#[cfg(any(target_os = "linux", test))]
#[derive(Debug, PartialEq)]
pub(crate) enum LayoutPlan {
    /// 全新安装:直接落 BIN_DIR + 建软链
    Fresh,
    /// 旧直落形态:先把 /usr/local/bin 真实文件移入 BIN_DIR,再重建软链
    Migrate,
    /// 已是新形态:仅覆盖 BIN_DIR 内文件,软链不动
    InPlace,
}

/// prev_real: /usr/local/bin/planet-port 存在且不是软链(旧形态真实文件)
/// link_ok: CLI_BIN 位置已是软链(仅判形态,不校验指向是否 BIN_DIR 目标;
/// 悬空链/外指也计为 true,指向由 ensure_links 事后无条件重建兜底)
#[cfg(any(target_os = "linux", test))]
fn plan_layout(prev_real: bool, link_ok: bool) -> LayoutPlan {
    if link_ok {
        LayoutPlan::InPlace
    } else if prev_real {
        LayoutPlan::Migrate
    } else {
        LayoutPlan::Fresh
    }
}

// ---- 子命令实现 ----

fn status(json: bool) -> Result<(), CliError> {
    // 宽松构造:token 缺失不报错;连接成功即在线(401 等任何 HTTP 响应都算,
    // 探测超时/连接失败才算不在线)。URL 尊重 PLANET_PORT_URL
    let client = Client::new_lenient(std::env::var("PLANET_PORT_URL").ok());
    match client.get_json(endpoints::version()) {
        Ok(v) => {
            let port = read_port_file().unwrap_or_else(|| port_of(client.base()));
            if json {
                let planets = client
                    .get_json(endpoints::status())
                    .ok()
                    .and_then(|s| s.get("planets").cloned())
                    .unwrap_or_else(|| serde_json::json!([]));
                print_json(&serde_json::json!({
                    "running": true, "port": port, "version": v, "planets": planets
                }));
            } else {
                println!("{}", rust_i18n::t!("cli.service.running", port = port));
                // planet 概览:名称 + 在线状态;daemon 在但无 planet 也一眼可见
                match client.get_json(endpoints::status()) {
                    Ok(s) => {
                        if let Some(planets) = s.get("planets").and_then(|p| p.as_array()) {
                            if planets.is_empty() {
                                println!("{}", rust_i18n::t!("cli.service.noPlanets"));
                            }
                            for p in planets {
                                let name = p.get("name").and_then(|v| v.as_str()).unwrap_or("?");
                                let state = if p.get("online").and_then(|v| v.as_bool()).unwrap_or(false) {
                                    // API 序列化为 camelCase(latencyMs/networkCount)
                                    let ms = p.get("latencyMs").and_then(|v| v.as_u64());
                                    match ms {
                                        Some(ms) => format!("ONLINE {ms}ms"),
                                        None => "ONLINE".into(),
                                    }
                                } else if p.get("status").and_then(|v| v.as_str()) == Some("running") {
                                    rust_i18n::t!("status.connecting").to_string()
                                } else {
                                    "stopped".into()
                                };
                                let nets = p.get("networkCount").and_then(|v| v.as_u64()).unwrap_or(0);
                                println!("{}", rust_i18n::t!("cli.service.planetRow", name = name, state = state, nets = nets));
                            }
                        }
                    }
                    Err(CliError::Api(401, _)) => {}
                    Err(_) => println!("{}", rust_i18n::t!("cli.service.planetsUnavailable")),
                }
            }
            return Ok(());
        }
        Err(CliError::Api(401, _)) => {
            let port = read_port_file().unwrap_or_else(|| port_of(client.base()));
            println!("{}", rust_i18n::t!("cli.service.tokenFailed", port = port));
            // 异常态非零退出(1):「进程在但鉴权失败」不该被脚本读作健康
            std::process::exit(1);
        }
        // daemon 应答了非 401 的错误:进程在线,原样透传状态
        Err(e @ CliError::Api(..)) => return Err(e),
        Err(CliError::Offline) | Err(CliError::Io(_)) | Err(CliError::Usage(_)) => {}
    }

    // 不在线诊断留给平台实现,不在线 = 异常态,退出码 3(与 CLI 的 Offline 语义一致)
    platform::offline_diag();
    std::process::exit(3);
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    #[test]
    fn fresh_when_nothing_installed() {
        assert_eq!(plan_layout(false, false), LayoutPlan::Fresh);
    }

    #[test]
    fn migrate_from_legacy_real_file() {
        assert_eq!(plan_layout(true, false), LayoutPlan::Migrate);
    }

    #[test]
    fn inplace_when_cli_entry_is_symlink() {
        assert_eq!(plan_layout(false, true), LayoutPlan::InPlace);
    }

    #[test]
    fn link_wins_over_legacy() {
        // 软链已就位时即使误判有真实文件也走 InPlace(软链存在则真实文件必已迁走)
        assert_eq!(plan_layout(true, true), LayoutPlan::InPlace);
    }
}
