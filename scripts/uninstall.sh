#!/bin/bash
# planet-port 卸载脚本(macOS)
#
# 用法: sudo ./uninstall.sh [--purge]
#
# 行为: 调 planet-port uninstall 停服务并删工具本体(服务定义、二进制、
# PATH 软链与 bin 目录);数据目录(planet 注册表/身份/网络数据)默认保留。
# --purge 传 --clear-data 一并删除数据目录与日志。
# CLI 软链缺失或执行失败时,回落到脚本内兜底清理(先补服务卸载再删文件)。

set -euo pipefail

APP_DIR="/Library/Application Support/planet-portd"
LINK="/usr/local/bin/planet-port"

die() { echo "错误: $*" >&2; exit 1; }

[[ "$(uname -s)" == "Darwin" ]] || die "仅支持 macOS"
if [[ "$(id -u)" -ne 0 ]]; then
    exec sudo bash "$0" "$@"
fi

PURGE=0
for arg in "$@"; do
    case "$arg" in
        --purge) PURGE=1 ;;
        *) die "未知参数: $arg" ;;
    esac
done

# 主体交给顶层 uninstall(停服务 + 删二进制/软链/bin 目录;--purge 连数据
# 目录与日志);CLI 软链缺失或损坏(执行失败)时走下方兜底删除
CLI_OK=0
if [[ -x "$LINK" ]]; then
    if [[ "$PURGE" -eq 1 ]]; then
        "$LINK" uninstall --clear-data && CLI_OK=1
    else
        "$LINK" uninstall && CLI_OK=1
    fi
else
    echo "未找到 ${LINK},走兜底清理"
fi

if [[ "$CLI_OK" -ne 1 ]]; then
    # 兜底分支必须先补服务卸载:CLI 缺失,或旧版 CLI 不认识 uninstall 子命令时,
    # 只删文件不停服务会留下 plist,launchd KeepAlive 会把 daemon 反复拉起
    if [[ -x "$LINK" ]]; then
        "$LINK" service uninstall || true
    fi
    # 服务卸载再兜死一层:label 新旧两代都 bootout,plist 两个路径都删,
    # 防止 CLI 兜底那步因同样原因没生效
    launchctl bootout system/cn.imgozi.d.planetport.daemon 2>/dev/null || true
    launchctl bootout system/com.planetport.daemon 2>/dev/null || true
    rm -f "/Library/LaunchDaemons/cn.imgozi.d.planetport.daemon.plist" \
          "/Library/LaunchDaemons/com.planetport.daemon.plist" \
          "/etc/newsyslog.d/planet-portd.conf"
    rm -f "$LINK"
    rm -rf "${APP_DIR}/bin"

    if [[ "$PURGE" -eq 1 ]]; then
        rm -rf "$APP_DIR" /Library/Logs/planet-portd
        echo "已删除数据目录与日志(--purge)"
    else
        echo "数据目录保留: ${APP_DIR}(彻底清除: sudo $0 --purge)"
    fi
fi

echo "卸载完成"
