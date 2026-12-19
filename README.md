# Planet Port Desktop 🪐

**Planet Port Desktop** 是一款开源的桌面端 ZeroTier 客户端，基于 ZeroTier 1.16 官方核心（Rust FFI 直链）打造。它让你在 macOS / Linux / Windows 上轻松完成异地组网与虚拟局域网管理：多 Planet 并存（官方 + 自建私有 Planet），默认路由与 DNS 全自由掌控。采用「特权 daemon + 薄客户端」架构：`planet-portd` 守护进程持核心与虚拟网卡，`planet-port` CLI 与 GUI 都是纯 API 客户端，GUI 不开、隧道照跑。

> 非官方客户端，与 ZeroTier, Inc. 无隶属关系。

## 当前状态与路线图

| 平台 | CLI | GUI |
|---|---|---|
| macOS | ✅ | ✅ |
| Linux | ✅ | ✅ |
| Windows | ✅ | ✅ |

✅ 可用 · 📐 规划中

CLI 与 GUI 都是 `planet-portd` daemon 的薄客户端；GUI 基于 Tauri 2（托盘常驻），桌面安装包随 tag 发布：macOS dmg / pkg（Apple Silicon / Intel）、Windows NSIS 安装器、Linux deb / rpm。安装包自带 daemon 与 CLI，pkg / NSIS / deb / rpm 在安装阶段即装好后台服务，dmg 为拖放安装、首次启动时引导安装；重跑安装包幂等，也不会把已装的更新版 daemon 打回旧版。GUI 不开、隧道照跑。

> **macOS 安装提示**：dmg / pkg 尚未做 Developer ID 签名与公证，pkg 首次安装 installer 会提示未识别开发者（右键 → 打开，或系统设置 → 隐私与安全性 → 仍要打开）；macOS 15+ 对下载来的未签名应用会提示"已损坏，无法打开"。执行以下命令解除 Gatekeeper 隔离后即可正常打开：
>
> ```bash
> sudo xattr -rd com.apple.quarantine "/Applications/Planet Port.app"
> ```

### 系统支持与最低版本

产物形态由 cargo-dist 生成（命名 `planet-port-<target>.tar.xz`，Windows 为 `planet-port-x86_64-pc-windows-msvc.zip`；预编译二进制 + 安装脚本，后续按系统补 deb / MSI 等安装包）：

| 系统 | 产物类型 | 完成程度 | 最低系统版本 |
|---|---|---|---|
| macOS（Apple Silicon / Intel） | tar.xz + 安装脚本 | ✅ 已发布可用（launchd 服务、feth 数据面、DNS 托管完整） | macOS 12+ |
| Ubuntu / Linux Mint 等 Debian 系 | tar.xz + 安装脚本（后续 deb） | ✅ 已发布可用（systemd 服务全流程 e2e：多机实测覆盖 amd64 / arm64、升级后数据保留与 planet 自动恢复、与官方 zerotier-one 共存） | Ubuntu 20.04+ / Mint 20+ |
| Debian | 同上（与 Ubuntu 共用 Linux 产物） | ✅ 同上 | Debian 11+ |
| Windows | zip + 安装脚本（后续 MSI） | ✅ 已发布可用：wintun 数据面、SCM 服务化、CLI 全命令、DNS NRPT、install.ps1 / 离线 zip 安装链路；Win11 实机安装级 e2e 通过，Win10 纸面支持未实测 | Windows 10+ |
| Termux（Android） | 不提供 | ❌ 不计划支持 Termux 环境安装，Android 请直接使用 Android 应用 | 不适用 |
| Rocky Linux 9 等 RHEL 系 | tar.xz + 安装脚本 | ✅ 安装级可用（Rocky 9 容器实测：安装、systemd 服务、启停与恢复全通过；SELinux enforcing 未测不在承诺内） | Rocky 8+ |
| 其它（FreeBSD / Arch 等） | 待定 | 📐 待定 | 待定 |

> 最低版本说明：Linux 系在 manylinux_2_28 容器内构建（glibc ≥ 2.28，覆盖 RHEL/Rocky 8+、Ubuntu 20.04+、Debian 11+ 等主流发行版）；macOS 12+ 为设计目标，当前仅在 macOS 26（Apple Silicon）实测；Windows 10+ 为纸面下限（按支持面收敛），当前仅在 Windows 11 实测。桌面 GUI 安装包：Linux deb / rpm 在 ubuntu-22.04 构建，要求 glibc ≥ 2.35（与 CLI 的 manylinux 2.28 基线不同）；rpm 依赖 webkit2gtk-4.1，RHEL / Rocky 8/9 官方源只有 4.0，GUI rpm 不支持这两个系统（Fedora 等可用）；macOS dmg / pkg 分 Apple Silicon / Intel 两包。详见 [docs/install.md](docs/install.md) 的「GUI 安装包」。

## 特色

- **多 Planet 管理**：官方与多份私有 Planet 同机并存，每 planet 独立数据目录；身份按全局 identityMode（默认共享）共享或独立；本地文件 / URL 导入，别名、启停、导出、临时分享链接一站管理；join / leave、跨 planet 聚合查询（网络 / peers / moons）
- **默认路由与 DNS 自由掌控**：`routeViaZeroTier` 开关、`dnsMode=none|network|custom`，全部陈述式配置，脚本友好
- **网络连接/断开与分享**：`leave` 断开网络但保留本地配置与名字快照（列表以 DISCONNECTED 占位行可见），`join` 一键恢复原 route/DNS 配置（命中断开区自动恢复），`remove` 彻底删除记录；`share` 终端二维码 + 网络 ID 剪贴板，扫码即填
- **Moon 支持**：orbit / deorbit / 导入 `.moon` 文件
- **UDP 三通道降级**：主口 9993 优先；UDP 被滤时自动换绑副口（随机 20000-65499，离线 120s 触发），仍无直连 60s 自动建 TCP 隧道兜底，恢复后 30s 内自动回 UDP
- **TCP 兜底 relay**：`planet set-relay` 按 planet 配置 TCP 兜底中继（需部署官方 tcp-proxy），与三通道降级配合兜住 UDP 全被滤的严苛网络
- **身份模式**：daemon 级全局开关，默认共享——所有 planet 复用 config 根全局身份（`identity.public/secret`，同一节点地址）；`identity use shared|independent` 一键切换，independent 下每 planet 在各自 dataDir 各持一份身份；`identity import` 导入官方 ZeroTier 身份（自动停禁官方服务，沿用原节点地址与网络成员资格）
- **服务化常驻**：launchd（macOS）/ systemd（Linux）/ Windows 服务一键安装，开机自启、崩溃自动拉起；SIGTERM 优雅退出（逐 planet 红线收尾）；daemon 重启后按派生规则自动恢复 planet（enabled 且已加入本地网络才运行），并自动 re-join 已加入网络
- **事件日志**：`events --follow` 按 ts 游标增量跟踪状态变更
- **多语言 CLI**：简中 / 繁中 / 英语，跟随系统语言自动选择（无需配置），语言文件可扩展

## 快速开始

> **系统要求**：macOS（Apple Silicon / Intel）、Linux（amd64 / arm64，glibc ≥ 2.28，需 systemd）、Windows（x86_64）。安装细节见 [docs/install.md](docs/install.md) ，各系统支持程度与最低版本见上方「系统支持与最低版本」。

```bash
# 一条命令:下载二进制 + 装软链 + 装 launchd 服务并启动
curl -fsSL https://raw.githubusercontent.com/planet-port/planet-port-desktop/main/scripts/install.sh | sudo bash

# 指定版本 / 只装二进制不装服务
curl -fsSL https://raw.githubusercontent.com/planet-port/planet-port-desktop/main/scripts/install.sh | sudo bash -s -- v0.4.0 --no-service

# 卸载(数据目录默认保留;--purge 彻底清除)
sudo bash scripts/uninstall.sh [--purge]
```

二进制落在 `/Library/Application Support/planet-portd/bin/`，`/usr/local/bin/planet-port` 为软链（Linux 上直接落 `/usr/local/bin/`，服务为 `/etc/systemd/system/planet-portd.service`；Windows 安装见 [docs/install.md](docs/install.md) 的 Windows 章节）；升级重跑安装脚本即可（停止前记录运行中的 planet，装完自动拉回）。

首次使用：

```bash
planet-port planet add ./planet.mine --name mine  # 导入私有 planet(只登记,join 网络后按派生规则自动运行,也可用官方 planet)
eval $(planet-port use mine)                   # 设默认 planet(本 shell)
planet-port join 5cf54f181554090f              # 加入网络(16 位 ID)
planet-port listnetworks                       # 等控制器在 ZeroTier Central 授权后状态变 RUNNING
planet-port info                               # 聚合状态总览
```

GUI 挂了 / 不开不影响隧道——daemon 独立常驻，全部功能均可经 CLI 完成。

## 核心用法

### 服务管理

```bash
sudo planet-port service install     # 拷贝二进制 + 写系统服务(launchd / systemd / Windows 服务) + bootstrap(开机自启/崩溃拉起)
sudo planet-port service start       # 拉起 daemon,并按派生规则自动恢复 planet
planet-port service status           # 无需 root 查看状态
sudo planet-port service stop        # SIGTERM 优雅退出;登记不变,start 后按派生规则恢复
```

### planet 定位与命令参考

多 planet 并存时，变更类命令（join / leave / enable / disable / share / set / get / orbit / deorbit / dump / moon import）按定位链落到恰好一个 planet：显式 `--planet` > 环境变量 `PLANET_PORT_PLANET`（`eval $(planet-port use <x>)` 设置）> 唯一 running 自动选中 > 多 planet 歧义时报 `409 planetAmbiguous` 并在 stderr 列出候选，不猜、不做选择；查询类命令默认聚合展示，`--planet` 为过滤。

完整 CLI 规范（全局选项、地址与鉴权协商、多 planet 定位规则、全部命令、行为说明、退出码）见 [COMMANDS.md](COMMANDS.md) 。

## 架构

```mermaid
flowchart LR
    CLI["planet-port(CLI 薄客户端)"]
    GUI["Planet Port GUI"]
    subgraph DAEMON["planet-portd(root daemon,系统服务常驻)"]
        API["本地 REST API(127.0.0.1:port,X-ZT1-Auth 鉴权)"]
        REG["registry(planet 登记:数据目录/UDP 端口/本地网络配置)"]
        INST["planet 实例 × N(zt-core FFI 直链 libzerotiercore 1.16.2)"]
        DEV["虚拟网卡(feth / tap / wintun) + managed IP/路由/DNS 应用器"]
    end
    CLI -- "port/authtoken 文件协商地址与鉴权" --> API
    GUI -.-> API
    API --> REG
    API --> INST --> DEV
```

- **特权收敛**：提权只有一次 `service install`；daemon 以 root 建虚拟网卡、装路由，CLI / GUI 永不提权（ZeroTier / Tailscale 同款模式）
- **Planet 隔离**：每 planet 一个 zt-core Node 实例，独立数据目录、独立 UDP 端口（身份随全局 identityMode 共享或各持一份）
- **活性协商**：daemon 启动写 `port` 文件（实际监听端口）与 `authtoken.secret`；port 文件存在即活性信号，daemon 退出时最后删除它。CLI 未显式指定 URL 时靠它协商地址
- **自动恢复**：planet 运行由派生规则决定——**enabled 且已加入本地网络**（registry `net_local` 非空）才运行，`running` 只是实际运行登记；`service stop`（SIGTERM 优雅退出）不改变登记，daemon 启动时按派生规则拉起 planet 并按登记的本地网络配置逐网络 re-join（zt-core 的 `networks.d/<nwid>.conf` 只是 netconf 缓存，不承载成员关系）；`planet disable` 是持久禁用（重启后不拉起），`planet enable` 则置回，有本地网络时自动拉起

### 目录

| crate | 说明 |
|---|---|
| `crates/cli`(planet-port + planet-portd) | CLI 薄客户端 + 真实 daemon:daemon 内嵌 zt-core,管理多 planet 实例 |
| `crates/api`(planet-port-api) | REST 契约类型与端点构造(CLI 与 daemon 共用) |
| `crates/zt-sys` / `crates/zt-core` | ZeroTier 1.16.2 核心 FFI(-sys 绑定 + safe wrapper) |
| `crates/pocs` | 可行性验证代码 |
| `crates/poc4` | Windows POC 遗存（独立 driver / store / sa 实现，未进产品链路） |

## 开发

### 源码构建与前台调试

```bash
cargo build --workspace
# 前台运行需 sudo:实例要建 feth 网卡、装路由
sudo ./target/debug/planet-portd --config-dir "$HOME/Library/Application Support/planet-portd"
```

`--config-dir` 缺省时按三级解析：env `PLANET_PORT_CONFIG_DIR` → `/Library/Application Support/planet-portd`（已存在时）→ `~/Library/Application Support/planet-portd`。同一 config 目录内有 flock 单实例守卫（`daemon.lock`）。

### 环境变量与请求行为

CLI 侧环境变量（`PLANET_PORT_URL` / `PLANET_PORT_TOKEN` / `PLANET_PORT_CONFIG_DIR` / `PLANET_PORT_PLANET`）、API 地址与鉴权协商、请求超时说明见 [COMMANDS.md](COMMANDS.md) 。

### 回归验证

CLI 手工回归清单（对 planet-portd 实测的基准）见 [docs/cli-regression-checklist.md](docs/cli-regression-checklist.md) 。

### 发版流水线

发版由 cargo-dist CI 自动完成：推 tag（如 `v0.4.0`）触发 [.github/workflows/release.yml](.github/workflows/release.yml)（由 `dist generate` 生成），构建并上传各平台产物。该 workflow 内含对 `DIST_RELEASE_TOKEN` 的手工替换；重新生成后必须复查该替换是否保留。

## 致谢

- [ZeroTier](https://github.com/zerotier/ZeroTierOne) — 网络核心

## 捐赠

如果 Planet Port Desktop 帮到了你，欢迎请作者喝杯咖啡 ☕

**BTC**（Taproot）

```
bc1p5426677uuazuvfy9fptmczv4zwv550qlu9umw9jyptw5q7ln420qe03ae6
```

**ETH**（Ethereum）

```
0xbaa7a263a95bddb2ff364d1c47e385ed9f54a66a
```

**SOL**（Solana）

```
CFjZhq1dYdQCFKgkhbBwQEzg21WKwoNAm9KZ9uk2nJyf
```
