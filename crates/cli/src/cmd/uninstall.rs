//! 顶层 `planet-port uninstall`:删除工具自身(与 `service uninstall` 分工)。
//!
//! `service uninstall` 只拆系统服务(launchd/systemd/SCM 与日志轮转附属),
//! 所有文件保留;本命令在其之上继续删除工具本体(daemon/CLI 二进制、PATH
//! 入口、bin 目录)。数据目录(planet 配置/身份等)默认保留,`--clear-data`
//! 才一并清除——卸载工具不该默认连带毁掉用户数据。需 root。
//!
//! 与 install.rs 的对偶关系:install 是「落盘 + 建软链 + 装服务」三步,
//! 本命令按反序回收(服务 → 工具本体 → 可选数据),平台细节收敛在
//! `cmd::service` 平台模块(macos.rs/linux.rs/windows.rs)。

use super::service;

pub fn run(clear_data: bool, json: bool) {
    service::require_root();
    // 服务部分复用 service uninstall 的平台「做事」层,两命令对服务侧行为保持
    // 一致;回执(removed/dataKept)归 `service uninstall` 入口,这里不代打,
    // 否则「服务文件保留」与「随后删工具本体」两说自相矛盾
    service::uninstall_service(json);
    let mut warnings = service::uninstall_tool(json);
    if clear_data {
        let cleared = service::clear_data();
        warnings += cleared;
        // 清除失败时 clearFailed 警告已说明,不再打「已删除」假成功回执
        if cleared == 0 {
            service::progress(
                json,
                rust_i18n::t!("cli.uninstall.dataCleared", dir = service::DATA_DIR).to_string(),
            );
        }
    } else {
        service::progress(
            json,
            rust_i18n::t!("cli.uninstall.dataKept", dir = service::DATA_DIR).to_string(),
        );
    }
    // 顶层终态归本命令:内层做事层不再出 json_done,-j 模式 stdout 恰一条 JSON。
    // 有删除失败时附 warnings 计数(成功路径保持两字段形态不变),脚本消费方
    // 机器可读地感知残留;退出码仍为 0——部分成功不算整体失败
    let mut result = serde_json::json!({"result": "ok"});
    if warnings > 0 {
        result["warnings"] = serde_json::json!(warnings);
    }
    service::json_done(json, result);
}
