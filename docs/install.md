# planet-port 安装指南

适用平台:macOS(Apple Silicon / Intel)、Linux(amd64 / arm64,glibc≥2.28,
RHEL/Rocky 8+ / Ubuntu 20.04+ / Debian 11+ 等主流发行版,需 systemd)、
Windows(x86_64;纸面支持 Win10+,实测基线为 Win11,见下文「Windows 安装」)。

安装后的系统落点(所有安装方式一致,按平台区分):

**macOS**

| 路径 | 内容 |
|---|---|
| `/Library/Application Support/planet-portd/bin/planet-port` | CLI |
| `/Library/Application Support/planet-portd/bin/planet-portd` | daemon |
| `/usr/local/bin/planet-port` | 指向 CLI 的软链(PATH 可见) |
| `/Library/LaunchDaemons/cn.imgozi.d.planetport.daemon.plist` | launchd 服务(开机自启、崩溃自动拉起) |
| `/Library/Logs/planet-portd/daemon.log` | 日志(newsyslog 5MB 轮转) |

**Linux**

| 路径 | 内容 |
|---|---|
| `/usr/local/bin/planet-port` | CLI(直接落 PATH 规范位,无软链层) |
| `/usr/local/bin/planet-portd` | daemon |
| `/etc/systemd/system/planet-portd.service` | systemd 服务(开机自启、异常退出自动拉起) |
| `/var/lib/planet-portd` | 数据目录(unit 显式 `--config-dir`) |
| `journalctl -u planet-portd` | 日志(journald,无需轮转配置) |

**Windows**

| 路径 | 内容 |
|---|---|
| `C:\Program Files\planet-port\planet-port.exe` | CLI(自动注册 Machine PATH,重开终端直接可用) |
| `C:\Program Files\planet-port\planet-portd.exe` | daemon |
| `C:\Program Files\planet-port\wintun.dll` | wintun 0.14.1(随装,再分发许可见 third_party/wintun/README.md) |
| `C:\ProgramData\planet-port\` | 数据目录(安装时以 icacls 收敛为 SYSTEM/Administrators 可写) |
| SCM 服务 `planetportd` | 开机自启(`start= auto`)+ 异常死亡 5s 后自拉起(`sc failure … restart/5000`) |
| 日志 | Windows 服务 stdout 不落盘(SCM 无重定向),`service logs` 不支持 |

## 在线安装(推荐)

有外网的机器,一条命令:

```bash
curl -fsSL https://raw.githubusercontent.com/planet-port/planet-port-desktop/main/scripts/install.sh | sudo bash
```

脚本行为:识别平台架构 → 从 GitHub Releases 下载对应
`planet-port-<target>.tar.xz`(macOS:`aarch64-apple-darwin` /
`x86_64-apple-darwin`;Linux:`x86_64-unknown-linux-gnu` /
`aarch64-unknown-linux-gnu`)→ 解压 → 调用包内
`planet-port install` 完成安装(见下;macOS 装 launchd 服务,Linux 装
systemd 服务)。发版由 cargo-dist CI 在推 tag 时自动完成。

指定版本 / 跳过服务:

```bash
curl -fsSL …/install.sh | sudo bash -s -- v0.4.0        # 指定版本
curl -fsSL …/install.sh | sudo bash -s -- --no-service  # 只落盘二进制(macOS 含软链),不装服务
```

## 离线安装

**方式一:`planet-port install`(推荐,无任何依赖)**

把与目标机器平台匹配的发布包 tar.xz 拷过去(U 盘/内网传输),解压后:

```bash
# macOS(Apple Silicon)
tar -xJf planet-port-aarch64-apple-darwin.tar.xz
sudo ./planet-port install

# Linux(amd64;arm64 换 aarch64-unknown-linux-gnu 包)
tar -xJf planet-port-x86_64-unknown-linux-gnu.tar.xz
sudo ./planet-port install
```

一步完成:同目录的 planet-port / planet-portd 落盘预设路径 → 装
平台服务(macOS 建 `/usr/local/bin/planet-port` 软链 + 写 plist 装载
launchd 服务;Linux 直接落 `/usr/local/bin/` + 写 unit,均立即启动、
随开机自启)。全程无网络、无脚本依赖。

**方式二:经 install.sh 的本地包入口**

目标机上已有 install.sh(如随发布包分发)时:

```bash
sudo PLANET_PORT_TARBALL=./planet-port-x86_64-unknown-linux-gnu.tar.xz ./install.sh
```

与在线安装等价,仅"下载"一步替换为本地包。

## GUI 安装包(独立安装包)

GUI 安装包自带 daemon 与 CLI,安装阶段就装好后台服务,首启即在线;重跑安装包幂等,
不会产生重复项,也不会把已装的更新版 daemon 打回旧版(CLI `install --no-downgrade`)。
安装钩子失败不会让安装失败——GUI 照常装上,首次启动时按引导安装。

| 系统 | 安装包 | daemon 安装时机 | 卸载 GUI 时 |
|---|---|---|---|
| macOS | `.dmg`(拖放进 /Applications) | 首次启动时引导(一屏说明,确认后授权) | daemon 保留,`sudo planet-port uninstall` 卸 |
| macOS | `.pkg` | installer 的 postinstall(需管理员密码一次) | 同上(pkg 无卸载器,app 拖进废纸篓) |
| Windows | `-setup.exe`(NSIS) | 安装器的安装钩子(安装器本身要管理员) | 卸载器确认框,默认一并移除服务,数据目录保留 |
| Ubuntu / Debian 系 | `.deb` | `apt install` 的 postinst | 默认一并移除(终端 `apt remove` 会询问),数据目录保留 |
| Fedora 等提供 webkit2gtk-4.1 的发行版 | `.rpm` | `dnf install` 的 %post | 固定一并移除;要保留见下 |

**保留 daemon 地卸载 GUI**

- Windows:卸载器确认框选「否」。
- deb:终端 `apt remove` 时按提示选否;非交互环境(`DEBIAN_FRONTEND=noninteractive`、软件中心)取默认=移除。
- deb / rpm 通用:卸载前 `sudo mkdir -p /etc/planet-port && sudo touch /etc/planet-port/keep-on-uninstall`,
  钩子读到标志文件即保留 daemon 且删除标志(一次性)。

**rpm 支持面**:Tauri 2 依赖 webkit2gtk-4.1,RHEL / Rocky 8/9 官方源只有 4.0,
GUI rpm 不支持这两个系统(CLI / daemon 的 rpm 不受影响);rpm 已声明对 webkit2gtk4.1 等
运行库的依赖,在这两个系统上 `dnf install` 会因依赖无法满足而直接拒绝,不会装出启动不了的 GUI。
Fedora、openSUSE 等可用,所需的运行库(WebKitGTK 4.1、GTK 3、应用指示器库)由包管理器自动拉取。
rpm 在 ubuntu-22.04 构建,glibc ≥ 2.35。

**已装更新版 daemon 的机器**:安装包不会降级它(`install --no-downgrade` 跳过),
GUI 状态栏也不提示(已装新于内嵌属兼容态,无动作);版本差异在设置抽屉关于区的
组件版本行可查看。状态栏「可升级」角标只在已装旧于内嵌时出现。

## Windows 安装(x86_64)

支持 Windows 10+(纸面,按支持面收敛),实测基线为 Windows 11
build 26200,Win10 未实测。产物为 zip(`planet-port-x86_64-pc-windows-msvc.zip`,
内含 planet-port.exe / planet-portd.exe / wintun.dll / install-offline.ps1),
安装时含 Machine PATH 注册。
本版本**不做代码签名**,SmartScreen 拦截属预期,见下文「故障排查」。

### 在线安装

管理员 PowerShell(右键开始菜单 → 终端(管理员))中,下载安装脚本后落地执行:

```powershell
Invoke-WebRequest -UseBasicParsing https://raw.githubusercontent.com/planet-port/planet-port-desktop/main/scripts/install.ps1 -OutFile install.ps1
powershell -ExecutionPolicy Bypass -File .\install.ps1                 # 装 latest(最新非 prerelease)
powershell -ExecutionPolicy Bypass -File .\install.ps1 -Version v0.4.0  # 指定版本:v0.4.0 / 0.4.0 / 0.4.0-beta.1 均可
```

在 cmd(旧命令行)中同样可装:cmd 不识别 .ps1,但上面的
`powershell -ExecutionPolicy Bypass -File ...` 命令在 cmd 里原样可用,
无需切换到 PowerShell 窗口(管理员 cmd:开始菜单搜 cmd → 右键 → 以管理员身份运行)。

脚本行为:强制 TLS 1.2 → 管理员校验 → GitHub API 解析版本 → 下载
`planet-port-x86_64-pc-windows-msvc.zip` 并解压 → 包内容完整性预检(三件套
缺一即给全量缺件清单)→ 调起包内 `planet-port.exe service install` 完成落盘、
ACL 收敛与服务注册。脚本用 param 块接收 `-Version`,iex 管道无法传参且
无法落地校验,故采用下载后 `-File` 执行的形态。

### 离线安装

把 zip 拷到目标机(U 盘/内网传输),解压后在管理员 PowerShell 中:

```powershell
cd <解压目录>
powershell -ExecutionPolicy Bypass -File .\install-offline.ps1   # 方式一:随包脚本(含三件套完整性预检)
.\planet-port.exe install                                        # 方式二:CLI 一键自安装(同目录须有 planet-portd.exe 与 wintun.dll)
```

cmd 中同样可执行(特例同上文在线安装节)。

两条路径最终都走 `service install`:三件套拷到 `C:\Program Files\planet-port\` 并注册 Machine PATH,
数据目录 `C:\ProgramData\planet-port\` 以 icacls 收敛(里面存 authtoken.secret,
不该对 Users 开放写位),再 `sc.exe create` 注册服务 `planetportd`
(`start= auto` 开机自启)+ `sc failure` 置失败自拉起(异常死亡 5s 后由 SCM
重启)+ start 并等 15s 在线确认。

### 与 macOS/Linux 的差异

- **PATH 自动注册(Machine 级)**:安装时自动把 `C:\Program Files\planet-port`
  写入系统 PATH 并广播环境变更,重开终端后 `planet-port` 可直接使用;卸载时
  自动移除。已开着的终端读的是启动时环境快照,需重开窗口。
- **无 sudo,用管理员令牌**:install / uninstall(顶层与 service 子命令)/
  start / stop 校验管理员权限,非管理员提示并退出码 2(对齐 unix 的 root
  校验);
- **升级会先停旧服务**:运行中的 daemon 锁着 exe 映像,install 自动
  stop → delete → 等「标记待删」落定后重装(unix 靠 rename 免停的通道在
  Windows 不存在);版本差异确认(`--yes` / 拒绝退出码 130)与升级兜底
  (装完自动拉回此前 running 的 planet)语义不变;
- **日志不落盘**:`service logs` 在 Windows 报「暂不支持」(退出码 1);
  排查用 `sc.exe query planetportd` 与 `service status`;
- **服务状态解析抗本地化**:非英文系统上 sc.exe 的标签列会本地化,CLI 以
  STATE 数值为主解析,中文系统可用。

### 卸载与验证

```powershell
& 'C:\Program Files\planet-port\planet-port.exe' uninstall
# 停服务 + sc delete + 按前缀清理本产品 NRPT 规则 + 删程序目录三件套与 Machine PATH 入口;数据目录保留
# 注意:planet-port.exe 自身因映像锁无法自删,会输出警告,需手动删除或重启后删

& 'C:\Program Files\planet-port\planet-port.exe' uninstall --clear-data
# 在上者基础上连数据目录 C:\ProgramData\planet-port 一并删除(彻底清除)

& 'C:\Program Files\planet-port\planet-port.exe' service uninstall   # 只卸服务定义(SCM),程序目录/PATH/数据目录全保留
& 'C:\Program Files\planet-port\planet-port.exe' service status   # 运行中(端口 9998);未安装/未运行退出码 3
& 'C:\Program Files\planet-port\planet-port.exe' info
sc.exe query planetportd
```

### 故障排查

- **SmartScreen / 下载拦截**:本版本不签名,首次运行弹 SmartScreen 属预期
  ——点「更多信息」→「仍要运行」;下载的 zip / ps1 被标记时,在文件属性里
  勾「解除锁定(Unblock)」后重试;脚本执行策略用 `-ExecutionPolicy Bypass`;
- **家宽出口 UDP 过滤(卡 REQUESTING_CONFIGURATION)**:部分家宽出口对根
  服务器的新建 UDP 会话丢弃(已建立流放行、新建流零回包),表现为客户端反复
  发 HELLO 但一直 `REQUESTING_CONFIGURATION` 不上线;伪装热点的出口也可能
  桥接回同一家庭宽带(tracert 二跳即家宽网关可辨)。换真实移动网络可对照
  验证。POC 实机排查已确认:Windows 防火墙无需手动放行,出站发起的
  UDP 流由有状态检测放行回包;
- **IPv6 已知边界**:wintun 为 L3 设备 + ARP 垫层,设备面 IPv6 帧静默丢弃
  (计 v6drop),IPv6 地址与托管路由不安装;IPv4 数据面不受影响;
- **wintun.dll 许可**:随包分发的 wintun 0.14.1 依官方 Prebuilt Binaries
  License 再分发,详见 third_party/wintun/README.md 与同目录 LICENSE.txt。

## `install` 命令细节

- **需 root**(`sudo`),幂等:与已装版本相同时直接重装,不产生重复项、不提示;
- **版本差异确认**:已装版本与本次不同(无论升降级)时先提示
  `已安装 0.1.0,本次将安装 0.1.2(升级/降级),继续? [y/N]`,回车外的输入
  即取消(退出码 130);脚本场景加 `--yes` 跳过,`-j` 下版本不同必须配
  `--yes`(否则退出码 2)——降级同样走这条路,快速回滚就是装旧版包时答 y;
- **`--no-downgrade`**:已装版本比本次新时跳过,退出码 0(`-j` 回 `{"result":"skipped"}`)。
  GUI 安装包的安装钩子用它防降级,不影响升级与同版本重装;
- 二进制替换用「临时文件 + rename」原子方式,**升级时无需先停服务**;
- **升级兜底**:安装前记录正在运行的 planet,新 daemon 拉起后自动恢复——
  覆盖"旧版 daemon 被 SIGTERM 后落 stopped"的升级场景,新版幂等;
- `-j` 输出:进度走 stderr,stdout 仅 `{"result":"ok"}`。

**Linux 与 macOS 的差异**

- **无软链层**:CLI / daemon 直接落 `/usr/local/bin/`(PATH 规范位),
  macOS 的「App Support/bin + `/usr/local/bin` 软链」两级结构不存在;
- **服务语义**:systemd unit 用 `Restart=on-failure` +
  `RestartSec=2`,对应 macOS 的 `KeepAlive={SuccessfulExit=false}`——
  异常退出自动拉起,SIGTERM 优雅退出 / `systemctl stop` 不拉起;
  enable 即开机自启,对应 `RunAtLoad=true`;
- **日志走 journald**:unit 不写文件日志,无轮转配置,`journalctl -u
  planet-portd` 查看,`service logs` 在 Linux 亦转 journalctl;
- **启动超时提示**:install / `service start` 等 15s 未在线时,
  提示改为 `journalctl -u planet-portd` 排查;
- **`service status` 不在线诊断**:unit 文件不存在 = 未安装;存在则
  给 `systemctl is-active` 状态摘要(替代 macOS 的 launchctl 摘要),
  退出码同为 3。

## 开发机自装

从源码构建后直接安装(等价离线方式一,源即 `target/release/`):

```bash
cargo build --release -p planet-port --bins
sudo ./target/release/planet-port install
```

## 升级与卸载

(Windows 的升级 / 卸载 / 验证命令见上文「Windows 安装」。)

- **升级**:重复执行任一安装方式即可(数据目录与 planet 登记保留,daemon 按
  派生规则自动恢复);
- **卸载**:

```bash
sudo planet-port uninstall            # 停服务、删二进制/软链/plist/unit;数据目录保留
sudo planet-port service uninstall    # 只卸服务定义(launchd plist / systemd unit),文件全保留

# 要连数据目录一起清除,须在 uninstall 时直接带上 --clear-data(一次到位;
# 它是 uninstall 的参数,不是追加步骤——上一步执行完 CLI 已删,再补会
# command not found):
sudo planet-port uninstall --clear-data   # 连数据目录与日志(macOS)一并删除
```

## 验证

```bash
planet-port service status   # 运行中(端口 9998);未安装/未运行时退出码 3
planet-port info             # planet 聚合状态
journalctl -u planet-portd   # Linux 下查日志
```

---

## 附:安装程序(.pkg)说明

macOS 提供两种安装方式,payload 是同一个 `.app`:`.dmg` 拖放,首次启动引导装
daemon;`.pkg` 由 `pkgbuild` 打包,postinstall 以 root 跑内嵌 `planet-port install`,
装完服务已就位。两者都未做 Developer ID 签名与公证,Gatekeeper 提示见 README。
pkg 无卸载器(macOS 惯例):app 拖进废纸篓,daemon 用 `sudo planet-port uninstall`。
