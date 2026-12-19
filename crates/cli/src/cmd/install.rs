//! 顶层 `planet-port install`:一键自安装(离线安装主入口)。
//!
//! 把 CLI 同目录的二进制套装(planet-port + planet-portd)装到系统预设路径,
//! 建 PATH 入口,并装载系统服务(macOS: launchd;Linux: systemd)。具体落点
//! 与软链层随平台不同,收敛在 `cmd::service` 平台模块(macos.rs/linux.rs)。
//!
//! 与 install.sh 的分工:install.sh 只负责在线场景的「下载 + 解压」,落盘后
//! 同样走本命令;解压后的发布包里直接 `sudo ./planet-port install` 即完成
//! 全套离线安装,无脚本依赖。需 root。
//!
//! 升级兜底:安装前记录 running 的 planet——旧版 daemon 被 SIGTERM 会落
//! stopped(新版才保留期望状态),装完后逐个拉回;对新版幂等,已恢复的
//! start 直接成功。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::client::{CliError, Client};
use planet_port_api::endpoints;

use super::service;

pub fn run(yes: bool, json: bool, no_downgrade: bool) {
    service::require_root();
    // 0. 版本差异确认:与已装版本不同(升级/降级)时先问一声,同版本幂等
    //    重装不提示;-j 下确认会污染 stdout,必须显式 --yes(同 remove)。
    //    --no-downgrade:已装版本更新时跳过——安装包钩子内嵌版本固定,
    //    不该把用户经其它通道装的更新版打回去
    match decide(installed_version().as_deref(), yes, no_downgrade) {
        Decision::Skip { old, new } => {
            service::progress(
                json,
                rust_i18n::t!("cli.install.skipped", old = old, new = new).to_string(),
            );
            service::json_done(
                json,
                serde_json::json!({ "result": "skipped", "installed": old, "embedded": new }),
            );
            return;
        }
        Decision::Confirm { old, new, direction } => {
            let action = match direction {
                "upgrade" => rust_i18n::t!("cli.install.upgrade").to_string(),
                _ => rust_i18n::t!("cli.install.downgrade").to_string(),
            };
            if json && !yes {
                eprintln!("error: --json requires --yes for install when version differs ({old} -> {new})");
                std::process::exit(2);
            }
            if !yes {
                eprint!(
                    "{}",
                    rust_i18n::t!("cli.install.versionConfirm", old = old, new = new, action = action)
                );
                std::io::Write::flush(&mut std::io::stderr()).ok();
                let mut answer = String::new();
                if std::io::stdin().read_line(&mut answer).is_err()
                    || !answer.trim().eq_ignore_ascii_case("y")
                {
                    eprintln!("{}", rust_i18n::t!("cli.install.aborted"));
                    std::process::exit(130);
                }
            }
        }
        Decision::Proceed => {}
    }

    // 1. 升级兜底:记录当前 running 的 planet(服务停止前取;daemon 不在线
    //    则为空,全新安装本就没有可恢复的)
    let running = running_planets();

    // 2. 定位同目录二进制套装
    let exe = std::env::current_exe().unwrap_or_else(|e| {
        eprintln!("{}", rust_i18n::t!("cli.service.exeNotFound", e = e));
        std::process::exit(1);
    });
    // 同 service::locate_daemon_src:macOS 不解析软链调用路径,先落到真身,
    // 同目录二进制套装的查找才不会落进只有 CLI 软链的 /usr/local/bin
    let exe = fs::canonicalize(&exe).unwrap_or(exe);
    let dir = exe.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let cli_src = if exe_stem(&exe) == Some("planet-port") {
        exe.clone()
    } else {
        dir.join(exe_name("planet-port"))
    };
    let daemon_src = sibling_daemon(&exe);
    for (name, p) in [
        (exe_name("planet-port"), &cli_src),
        (exe_name("planet-portd"), &daemon_src),
    ] {
        if !p.is_file() {
            eprintln!(
                "{}",
                rust_i18n::t!("cli.install.binaryMissing", name = name, dir = dir.display())
            );
            std::process::exit(1);
        }
    }
    // 从已安装路径运行 install:canonicalize 会解析软链,比对的是统一 bin 目录
    // 里的真身,同一真身才跳过自拷贝(rename 同路径会自删)
    let installed = fs::canonicalize(&cli_src).ok()
        == fs::canonicalize(service::CLI_BIN).ok();

    // 3. 落盘 + PATH 入口(两平台同构:统一 bin 目录 + /usr/local/bin 软链,
    //    macOS 是 App Support/bin,Linux 是 /usr/local/lib/planet-port/bin)
    service::install_cli(&cli_src, &daemon_src, installed, json);

    // 4. 服务安装(拷 daemon 已在上方完成,函数内的同路径自拷会跳过;
    //    写 plist + bootstrap,RunAtLoad 随装载拉起)
    service::install(json);

    // 5. 升级兜底:等新 daemon 在线后拉回此前 running 的 planet。start
    //    端点已移除,enable 等价覆盖:此前在跑 → 必然 enabled,重标无副作用,
    //    且有网络即按派生规则拉起
    if !running.is_empty() && service::wait_online(std::time::Duration::from_secs(15)) {
        let client = Client::new_lenient(None);
        for id in running {
            match client.post_empty(&endpoints::planet_action(&id, "enable")) {
                Ok(_) => service::progress(
                    json,
                    rust_i18n::t!("cli.install.planetRestored", id = id).to_string(),
                ),
                Err(e) => eprintln!(
                    "{}",
                    rust_i18n::t!("cli.install.planetRestoreFailed", id = id, e = err_str(&e))
                ),
            }
        }
    }
}

/// 版本差异判定的结论
#[derive(Debug, PartialEq)]
enum Decision {
    /// 无需确认直接装:未装 / 同版本 / 已 --yes
    Proceed,
    /// 需交互确认;direction 为 upgrade / downgrade(文案键后缀)
    Confirm { old: String, new: String, direction: &'static str },
    /// --no-downgrade 命中:已装版本更新,跳过落盘
    Skip { old: String, new: String },
}

/// 已装版本 × 本次版本(CARGO_PKG_VERSION)× 开关 → 结论。
/// 降级且 --no-downgrade 时无论 --yes 与否都跳过(不是"确认后降级"的场景)
fn decide(installed: Option<&str>, yes: bool, no_downgrade: bool) -> Decision {
    let new = env!("CARGO_PKG_VERSION");
    let Some(old) = installed else { return Decision::Proceed };
    if old == new {
        return Decision::Proceed;
    }
    let downgrade = !version_lt(old, new);
    if downgrade && no_downgrade {
        return Decision::Skip { old: old.to_string(), new: new.to_string() };
    }
    if yes {
        return Decision::Proceed;
    }
    Decision::Confirm {
        old: old.to_string(),
        new: new.to_string(),
        direction: if downgrade { "downgrade" } else { "upgrade" },
    }
}

/// 已装 CLI 的版本号(执行 `--version`,取首行第二 token);未安装/执行失败返回 None
/// (缺失或执行失败都视作未装,decide 走 Proceed 直接安装)
fn installed_version() -> Option<String> {
    if !Path::new(service::CLI_BIN).is_file() {
        return None;
    }
    let out = Command::new(service::CLI_BIN)
        .arg("--version")
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let s = String::from_utf8_lossy(&out.stdout);
    crate::output::parse_bin_version(&s)
}

/// 点分数值比较(a < b?)。覆盖本项目的版本形态:X.Y.Z(正式)、
/// X.Y.Z-beta.N、X.Y.Z-beta.N-dev(发版后的开发占位号)——序取 SemVer
/// 语义:正式版高于一切 beta,同 beta 号时 -dev 最低(beta.2-dev < beta.2)。
/// 非常规输入(非数字段)逐项退化为 0——只服务确认措辞的升降级判定,
/// 不追求语义化版本的完整序(相等时调用方已按同版本短路)
fn version_lt(a: &str, b: &str) -> bool {
    let parse = |v: &str| {
        let (core, rest) = match v.split_once('-') {
            Some((c, r)) => (c, Some(r)),
            None => (v, None),
        };
        let mut it = core.split('.');
        let mut seg = || it.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
        let core = (seg(), seg(), seg());
        // 正式版(无预发布段)序号取 MAX,天然高于一切 beta.N
        let (beta, dev) = match rest {
            Some(r) => {
                let n = r
                    .strip_suffix("-dev")
                    .unwrap_or(r)
                    .rsplit('.')
                    .next()
                    .and_then(|s| s.parse::<i64>().ok())
                    .unwrap_or(0);
                (n, r.ends_with("-dev"))
            }
            None => (i64::MAX, false),
        };
        (core, beta, dev)
    };
    let ((ca, ba, da), (cb, bb, db)) = (parse(a), parse(b));
    use std::cmp::Ordering::*;
    match (ca.cmp(&cb), ba.cmp(&bb)) {
        (Equal, Equal) => da && !db,
        (Less, _) | (_, Less) => true,
        _ => false,
    }
}

/// CLI 同目录的 daemon 二进制;从 daemon 自身(planet-portd)运行时用自身
fn sibling_daemon(exe: &Path) -> PathBuf {
    if exe_stem(exe) == Some("planet-portd") {
        return exe.to_path_buf();
    }
    exe.parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_default()
        .join(exe_name("planet-portd"))
}

/// 二进制文件名按平台补 .exe 后缀(Windows 二进制带后缀,按无后缀名比对/
/// 拼接命不中;与 service::windows::locate_sibling 的既有做法一致)
#[cfg(target_os = "windows")]
fn exe_name(stem: &str) -> String {
    format!("{stem}.exe")
}

#[cfg(not(target_os = "windows"))]
fn exe_name(stem: &str) -> String {
    stem.to_string()
}

/// 当前可执行文件的 stem(仅 Windows 剥 .exe;unix 无后缀,原样返回)
#[cfg(target_os = "windows")]
fn exe_stem(exe: &Path) -> Option<&str> {
    exe.file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.strip_suffix(".exe").unwrap_or(n))
}

#[cfg(not(target_os = "windows"))]
fn exe_stem(exe: &Path) -> Option<&str> {
    exe.file_name().and_then(|n| n.to_str())
}

/// 安装前 running 的 planet id 清单;daemon 不在线/查询失败返回空
/// (升级兜底是尽力而为,不该因此阻断安装)
fn running_planets() -> Vec<String> {
    let client = Client::new_lenient(std::env::var("PLANET_PORT_URL").ok());
    let v = match client.get_json(endpoints::status()) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    v.get("planets")
        .and_then(|p| p.as_array())
        .map(|arr| {
            arr.iter()
                .filter(|p| p.get("status").and_then(|s| s.as_str()) == Some("running"))
                .filter_map(|p| p.get("id").and_then(|i| i.as_str()).map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

fn err_str(e: &CliError) -> String {
    match e {
        CliError::Api(code, ae) => format!("error {code}: {}", ae.message),
        CliError::Usage(m) => m.clone(),
        CliError::Io(m) => m.clone(),
        CliError::Offline => "daemon offline".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 版本号取自 CARGO_PKG_VERSION,构造相对新旧
    fn v() -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    #[test]
    fn decide_fresh_install_proceeds_without_confirm() {
        assert_eq!(decide(None, false, false), Decision::Proceed);
    }

    #[test]
    fn decide_same_version_proceeds_without_confirm() {
        assert_eq!(decide(Some(v()), false, false), Decision::Proceed);
    }

    #[test]
    fn decide_upgrade_needs_confirm_unless_yes() {
        assert_eq!(
            decide(Some("0.0.1"), false, false),
            Decision::Confirm { old: "0.0.1".into(), new: v().into(), direction: "upgrade" }
        );
        assert_eq!(decide(Some("0.0.1"), true, false), Decision::Proceed);
    }

    #[test]
    fn decide_downgrade_needs_confirm_by_default() {
        assert_eq!(
            decide(Some("999.0.0"), false, false),
            Decision::Confirm { old: "999.0.0".into(), new: v().into(), direction: "downgrade" }
        );
    }

    #[test]
    fn decide_downgrade_skips_with_no_downgrade_regardless_of_yes() {
        for yes in [false, true] {
            assert_eq!(
                decide(Some("999.0.0"), yes, true),
                Decision::Skip { old: "999.0.0".into(), new: v().into() }
            );
        }
    }

    #[test]
    fn decide_no_downgrade_does_not_affect_upgrade() {
        assert_eq!(
            decide(Some("0.0.1"), false, true),
            Decision::Confirm { old: "0.0.1".into(), new: v().into(), direction: "upgrade" }
        );
    }
}
