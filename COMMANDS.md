# planet-port CLI 规范

`planet-port` 是 planet-portd 守护进程的 CLI。命令命名对齐 `zerotier-cli`
(info / listpeers / listnetworks / join / leave / set / dump / orbit / deorbit);
在此基础上,网络级 join / leave / remove / share 为顶层命令,行星管理
(add / remove / list / show / rename / set-relay / enable / disable / export /
share)统一走 `planet` 子命令,均不与 zerotier-cli 现有命令冲突。

命令按三组组织,分组判据:

| 组 | 判据 | 命令 |
|---|---|---|
| [网络命令](#网络命令需指定网络) | 使用时需指定网络 | networkinfo / join / leave / remove / set / get / share |
| [行星命令](#行星命令操作对象为行星或行星下资源) | 操作对象为行星或行星下资源 | planet 子命令(add / remove / list / show / rename / enable / disable / set-relay / export / share)、use、orbit / deorbit / listmoons / moon import |
| [应用命令](#应用命令跨行星聚合与应用生命周期) | 跨行星聚合视图与应用生命周期 | info / listnetworks / listpeers / dump / events / identity / install / uninstall / service |

分组仅是文档视角,不改变命令行为。

## 全局选项

| 选项 | 说明 |
|---|---|
| `--planet <name\|id>` | 定位 planet:变更类命令的目标选择器,查询类命令的过滤器;省略时取环境变量 `PLANET_PORT_PLANET`,再省略由 daemon 按「单 running 自动选择 / 多 running 报歧义」处理,无交互选择器 |
| `-j, --json` | JSON 输出(stdout 仅 JSON,人话提示走 stderr) |
| `--api-url <URL>` | 覆写 daemon API 地址;省略时读配置目录 port 文件,再回退 `127.0.0.1:9998`。也可用环境变量 `PLANET_PORT_URL` |

## API 地址与鉴权协商

- 鉴权走 `X-ZT1-Auth` 头:优先取 `PLANET_PORT_TOKEN` 环境变量,未设置时读取
  token 文件(`<config_dir>/planet-portd/authtoken.secret`)。
- 未设置 URL 时 CLI 先读 port 文件(`<config_dir>/planet-portd/port`,planet-portd
  启动写入):存在且内容为 1-65535 的合法端口 → `http://127.0.0.1:<该端口>`;
  读不到或非法 → 默认 `http://127.0.0.1:9998`。`--api-url` / `PLANET_PORT_URL`
  显式指定时完全跳过端口文件。

## 环境变量

| 变量 | 作用 | 优先级 |
|---|---|---|
| `PLANET_PORT_URL` | 覆盖 daemon API 地址 | 高于端口文件协商,低于 `--api-url` 显式传参 |
| `PLANET_PORT_TOKEN` | 鉴权 token(`X-ZT1-Auth` 头) | 高于 token 文件(`<config_dir>/planet-portd/authtoken.secret`) |
| `PLANET_PORT_CONFIG_DIR` | 配置目录 | daemon 与 CLI 共用同一解析规则,测试/多实例隔离用 |
| `PLANET_PORT_PLANET` | 默认 planet(定位链②) | 低于 `--planet` 显式传参,高于 daemon 侧自动定位(③④) |

## 多语言

CLI 文案支持简体中文(zh-Hans,源语言)/ 繁体中文(zh-Hant)/ 英语(en),**跟随系统语言自动选择,无需配置**:按 `LC_ALL` > `LC_MESSAGES` > `LANG` > 系统语言探测,均无法判定时回退简体中文。表格表头与协议级字段(如 `ONLINE` / `status`)保持英文,对齐 zerotier-cli 惯例;daemon 事件消息属 API 数据,暂不本地化。

新增语言:在 `crates/cli/locales/` 下新建 `<locale>.yml`(键结构参照现有文件)并补充 `main.rs` 中 `map_locale` 的映射即可,无需改动其它代码。

## planet 定位链

变更类命令(join / leave / remove / set / get / networkinfo / share / orbit / deorbit / dump / moon import)必须落到
**恰好一个** planet 实例,按以下顺序解析:

| 优先级 | 来源 | 说明 |
|---|---|---|
| ① | `--planet <name\|id>` | 显式指定,优先级最高 |
| ② | 环境变量 `PLANET_PORT_PLANET` | 由 `eval $(planet-port use <x>)` 设置 |
| ③ | 唯一**登记**行星自动选中 | 计数只看登记,不看连接状态;登记 1 个(即使未启用)自动落到它,未启用的报 `409 planetNotRunning` |
| ④ | 登记 ≥2 个行星 | 即使只有 1 个在运行也报 `409` 列出全部候选(标注 running/stopped),退出码 2,不猜 |

查询类命令(info / listnetworks / listpeers / listmoons)**默认聚合展示**,
`--planet` 与环境变量在其上的语义是**过滤**,不受上述链约束。
**events 例外**:必须落到具体 planet,定位与 dump 同款——显式 `--planet` >
仅登记 1 个行星时自动;登记 ≥2 未指定时报用法错误(退出码 2)。
显式指定已停止的 planet 仍可查其历史事件。

`--planet` 同时接受别名(name)与 worldId,**别名不区分大小写**;服务端解析,命中即返回 canonical id
(表格 PLANET 列显示的是 canonical id,如 company 显示 `2187945993`)。

---

## 网络命令(需指定网络)

本组命令使用时都必须指定网络,而网络挂在 planet 下,planet 的指定方式按
优先级(定位链在本组的正式表述):

| 优先级 | 方式 | 性质 | 适用 |
|---|---|---|---|
| ③ 自动 | 仅当只有一个(登记)planet 时默认选中唯一的 | 隐式 | 命令行交互 |
| ② shell 上下文 | `planet-port use <x>` 设置 `PLANET_PORT_PLANET` | 隐式,**覆盖③** | 命令行交互 |
| ① 显式参数 | `--planet <name\|id>` | **强制覆盖②③** | 自动化脚本 |

登记 ≥2 个 planet 且无 ②① 时报 `409` 列候选,不猜;新命令
remove / share 遵循同款。

`<nwid>` 参数同样接受已加入网络的**名字**(不区分大小写;含空格/中文的名字
直接引号包裹即可),同名多条报 409 列候选;`join` 只认 nwid——未加入的网络
名字无从得知;`leave` / `remove` 无显式 `--planet` 时按 nwid 跨行星唯一定位:只挂一个
行星直接执行,挂多个行星报 409 列候选要求显式指定。

| 命令 | 说明 |
|---|---|
| `networkinfo <nwid>` | 单网络详情视图:planet 落点、状态、MAC、设备名、mtu、assigned IP、managed routes、DNS 三件套、allowManaged/allowGlobal/allowDefault 三设置一屏可见;`<nwid>` 同样接受网络名;行星未运行时不拒绝,展示 registry 登记配置的 STOPPED 占位详情并 stderr 反馈动态字段缺失原因;网络已断开时展示断开前登记配置(DISCONNECTED 占位详情)并 stderr 提示可用 `join` 恢复;`-j` 输出完整 NetworkEntry |
| `join <nwid>` | 连接网络;**幂等**:对已加入网络重复 join 静默成功(`{"result":"ok","idempotent":true}`),批量脚本可重入;命中断开区(已 leave 的网络)时自动恢复**断开前的本地配置**(allowManaged/allowGlobal/allowDefault / DNS 三件套原样),不报错;planet 未运行时按派生规则自动拉起;名字定位走**断开区快照**(planet stopped 态下断开的网络快照仍在断开区,join 不受影响) |
| `leave <nwid>` | 断开网络:脱离(设备面拆除 + DNS 还原)并把 id / 本地配置 / 名字快照迁入断开区;该 planet 的 net_local 因此清空时按派生规则 idle 停机;**幂等**:重复 leave 静默成功;planet 本身被禁用时报 `409 planetDisabled` |
| `remove <nwid>` | 彻底删除:在网先脱离,清除全部本地记录(net_local 与断开记忆 net_detached),列表不再显示;重新 join 按控制器默认配置重来;**幂等**:无记录时 remove 静默成功;跨行星唯一定位同 `leave` |
| `set <nwid> <k>=<v>...` | 客户端本地配置(官方四设置之三 + DNS):`allowManaged=0\|1`(off 后地址与路由全不进数据面)、`allowGlobal=0\|1`(off 后剔除公网 IP 空间的地址与路由)、`allowDefault=0\|1`(**off 仅默认路由不经过 ZeroTier,其余托管路由照常**;与旧版「off 托管路由全清」不同,属对齐官方语义的破坏性变更)、`routesDisabled=<JSON 数组>`(全量替换;命中网络自身网段的条目报 400 `ownSubnetRouteLocked`)、`dnsMode=none\|network\|custom`、`customDns=<逗号分隔>`;布尔键非 0/1 退出码 2;旧键 `routeViaZeroTier` 作为 allowDefault 的兼容别名仍接受(请求统一发新键);未知 key 或不带任何 k=v 退出码 2;zerotier-cli 旧 key `allowDNS` 报错时提示等价 key 映射;对断开的网络报 404(一期不做「断开期间预改配置」,先 join 再改) |
| `get <nwid> <key>` | 读单个网络配置值(脚本友好):key 取 NetworkEntry 的 camelCase 字段——`nwid`/`name`/`status`/`conflict`/`type`/`mac`/`mtu`/`assignedAddrs`/`managedRoutes`/`dnsServers`/`allowManaged`/`allowGlobal`/`allowDefault`/`allowDefaultLocked`/`dnsMode`/`customDns`;字符串裸输出,数组/对象紧凑 JSON;未知 key 退出码 2(同样带旧 key 映射提示) |
| `share <nwid>` | 分享网络:终端输出二维码 + 网络名 + 网络 ID,并把网络 ID 复制到系统剪贴板(无显示服务器等不支持环境降级提示手动复制,不报错中断);二维码内容为网络 ID 16 位 hex **纯文本**(与 App 内扫码填 ID 互逆,非 URL),纠错级别 M,对齐 iOS 版规范;任何网络状态(ACTIVE / STOPPED / DISCONNECTED)可用,名称用快照或 nwid;`-j` 输出完整 NetworkEntry(二维码/剪贴板属展示层) |

---

## 行星命令(操作对象为行星或行星下资源)

本组操作行星本身或行星下资源(moon 等)。**注意命名空间隔离:
`planet enable` / `planet disable` 作用于行星(持久开关,决定实例是否可运行),
与网络命令组的顶层 `remove`(作用于单个网络)对象不同。**

### planet 管理(子命令)

| 命令 | 说明 |
|---|---|
| `planet add <file\|URL> [--name <别名>] [--data-dir <绝对路径>] [--port <UDP端口>]` | 导入 planet 文件完成登记(**只登记不自动拉起**,是否运行由 `planet enable` 与派生规则决定);支持本地路径与 `http(s)://` URL(URL 下载后走同一套校验,超时 30s、响应体上限 8MB);容器导入返回 `501 notImplemented`;`--data-dir`/`--port` 为开发验证覆写(如复用既有 dataDir),日常省略 |
| `planet remove <name\|id> [--yes]` | 删除登记;**自动批量 leave 全部已加入网络并停止实例**后再删除(单个 leave 失败记录事件不阻断);交互确认提示走 stderr(stdout 纯净),**确认拒绝退出码 130**(脚本不会误判已删),`--yes` 供脚本跳过;`-j` 下必须配 `--yes`,否则退出码 2 |
| `planet list` | 登记清单(ICON emoji / ID / STATUS / NETWORKS / PORT);STATUS 为 `running`/`stopped`/`disabled` 三值——底层 status 为 running 时显示 `running`,否则整值替换为 `disabled`(enabled=false)或 `stopped`,避免「stopped 但其实被禁用」的误读(禁用是持久开关,与运行状态正交) |
| `planet show <name\|id>` | 详情(worldId、类型、roots、transport(UDP/TCP 端口与 relay)、relay、来源、大小、修订时间、端口等);修订时间文本模式为本地时间,`-j` 保留 epoch |
| `planet rename <name\|id> <新名>` | 重命名别名 |
| `planet set-relay <name\|id> [--relay <ip:port>]` | 设置/清除 **per-planet** TCP 兜底 relay(需自行部署官方 tcp-proxy,见 docs/deploy-tcp-proxy.md);不带 `--relay` 标志 = 清除;`--relay` 支持精简形,展开规则:完整 `ip:port` 原样;`:端口` 与裸端口(纯数字)复用 planet **首个根端点 IP** 且端口取所给值;仅 `--relay` 标志不带值时端口取缺省 9443(与 tcp-proxy 编译默认监听口一致);展开发生在 CLI 层,registry 永远存完整形;地址格式由服务端校验 |
| `planet enable <name\|id>` | 启用(持久):有本地网络 → daemon 侧按派生规则自动拉起并按登记配置 re-join |
| `planet disable <name\|id>` | 禁用(持久):在跑立即停;禁用期间 join / enable 恢复 / boot 一律不运行,重启后也不拉起 |
| `planet export <name\|id> [-o <file>]` | 导出 planet 二进制;缺省 `-o` 写 stdout |
| `planet share <name\|id> [--ttl <秒>]` | 生成临时下载链接并打印 URL 与过期时间(默认 300s);URL 按 CLI 实际访问的 base 改写(经 `PLANET_PORT_URL` 指到远端时对他人可达),回环地址时 stderr 提示换局域网 IP;过期时间文本模式为本地时间,`-j` 保留 epoch |

历史上的顶层 `start` / `stop` 命令已移除:启停语义并入 `planet enable` /
`planet disable`(持久开关),实例是否运行由「enabled 且有本地网络」的
派生规则决定,不再有独立的一次性启停操作。顶层 `add` / `remove` 也已迁入
`planet` 子命令(直接迁移,不留兼容别名,旧顶层入口报未知命令)。

### shell 上下文

| 命令 | 说明 |
|---|---|
| `use <name\|id>` | stdout 输出 `export PLANET_PORT_PLANET=<id>` 供 `eval`;人话提示走 stderr;planet 不存在时退出码 2 且 stdout 无输出;`-j` 输出 `{"planet":"<id>","name":"<name>"}` |

用法:`eval $(planet-port use company)`。CLI 是一次性子进程,无法修改父 shell 环境,
故必须 eval;状态存于环境变量,可见、可覆盖、脚本可自省。

### moon 操作(按定位链落到单一 planet)

| 命令 | 说明 |
|---|---|
| `orbit <moonid> <seed>` | orbit 一个 moon |
| `deorbit <moonid>` | deorbit |
| `moon import <file>` | 导入本地 `.moon` 文件(成功 201);当前仅支持本地文件路径 |
| `listmoons [--planet]` | moons 聚合表;`--planet` 过滤 |

---

## 应用命令(跨行星聚合与应用生命周期)

| 命令 | 说明 |
|---|---|
| `info` | 所有 planet 聚合状态表(PLANET/ADDRESS/VERSION/STATUS/LATENCY/RELAY/NETWORKS);STATUS 三态口径:`未连接`(停止)/ `连接中`(running 但根不可达)/ `已连接`(running 且根可达);RELAY 列显示 TCP 兜底 relay **配置态**(`planet set-relay` 设置值,未配置为 `—`,隧道实时状态看 dump / `planet show`);NETWORKS 为网络数(运行中取实时 join 数,停止回退登记配置;禁用网络不算在用,与派生规则口径一致) |
| `listnetworks [--planet]` | 按**全部登记行星**分组列出网络(不只在线的),行星头 `id (name) [三态]` 标注 `已连接/连接中/未连接`,无网络行星显示 `(无网络)`;`--planet` 过滤(支持 id/别名);多 managed IP 在 MANAGED-IPS 列内逐行堆叠(全量展示,不截断);停止/禁用行星下的已加入网络以 STOPPED 占位行保留可见;网络无 DISABLED 状态(禁用是行星级概念,见 planet enable/disable),断开区记录以 DISCONNECTED 占位行保留可见(name 用断开时快照,动态字段 `—`)——已添加/已断开的网络是用户资产,不从列表消失;卡在 `AUTHENTICATION_REQUIRED` 时 stderr 提示去控制器放行 |
| `listpeers [--planet]` | peers 按 planet 分组展示 |
| `dump [--planet]` | **单一 planet** 状态 dump(networks/peers/events),不聚合;歧义时报候选列表 |
| `events [--planet] [--limit N] [--follow]` | 事件日志表,定位与 dump 同款(**必须指定 planet**,仅登记 1 个行星时自动;显式指定已停止 planet 可查历史);`--limit` 默认 40;`--follow` 每 2s 轮询按 ts 游标增量输出,Ctrl-C 退出;daemon 断开/不可达时命令报错退出(exit 3),不会静默重连,长时挂着需自行拉起与保活 |

### 身份管理(identity)

身份模式是 **daemon 级全局开关**(非 per-planet):`shared`(默认)= 全部
planet 复用同一身份;`independent` = 各 planet 保持自有身份。与官方
zerotier-one 并存时,导入官方身份可让两套客户端共用同一节点地址、保留
控制器侧成员资格。

| 命令 | 说明 |
|---|---|
| `identity`(缺省)/ `identity list` | 当前身份模式与身份清单:全局身份节点地址,各 planet 的 node id 与 running/stopped 状态;`-j` 输出完整 IdentityOverview |
| `identity import [--path <file\|dir>] [--force] [--mode shared\|independent] [--planet-identity official\|keep]` | 导入官方 ZeroTier 身份为全局身份,并**默认完整迁移资产**:登记官方在用的 planet(官方默认名 `official`,自定义名 `official-<worldId>`)、逐网络 join 恢复连接(不拷贝 conf 缓存,成员资格真源为身份 + 控制器)、导入 moons;单项失败不阻塞,回执逐项报告。preflight 返回 `identityMatch`(全局身份已与官方一致)与资产清单——一致时跳过身份覆写(`--force` 不再必需),存量主机重跑即补齐迁移。其余 `--path`/`--force`/`--mode`/`--planet-identity` 语义不变。 |
| `identity use <shared\|independent>` | 切换全局身份模式(shared = 各 planet 复用导入身份,运行地址会变;independent = 各 planet 身份保持不变);切换被 409 拒绝时如实报错,不做任何变更 |

### 安装

| 命令 | 说明 |
|---|---|
| `install [--yes] [--no-downgrade]` | 需 root:一键自安装(在线/离线共用)。把 CLI 同目录的二进制套装(planet-port + planet-portd)拷到系统落点并完成 `service install`——macOS:`/Library/Application Support/planet-portd/bin/` + `/usr/local/bin/planet-port` 软链 + plist;Linux:直接落 `/usr/local/bin/planet-port{,d}`(无软链层)+ systemd unit;**幂等**,同版本重装不提示;版本不同(升降级)时先确认(同 remove,拒绝退出码 130),`--yes` 跳过,`-j` 下必须配 `--yes`;升级场景自动记录 running planet 并在装完后拉回(旧版 daemon 升级时 SIGTERM 落 stopped 的兜底,新版幂等);`-j` 回执同 service install;`--no-downgrade`:已装版本比本次新时跳过落盘,退出码 0,`-j` 回 `{"result":"skipped","installed":…,"embedded":…}`、文本模式 stdout 一行说明——GUI 安装包钩子用,内嵌版本固定,不把经 brew/apt 等通道装的更新版打回;不影响升级与同版本重装 |

在线安装(`curl … install.sh | sudo bash`)与离线安装(解压发布包后 `sudo ./planet-port install`)最终都走本命令,详见 [docs/install.md](docs/install.md) 。

Windows 上 `install` 同样可用:把同目录三件套(planet-port.exe / planet-portd.exe / wintun.dll)拷到 `C:\Program Files\planet-port\` 后接 `service install`;需管理员令牌(退出码语义同 root);升级时因 exe 映像锁会先停旧服务再重装(unix 的 rename 免停通道在 Windows 不存在),版本确认 / `--yes` / `-j` 约束与升级兜底(planet 自动恢复)不变。

### 卸载

| 命令 | 说明 |
|---|---|
| `uninstall [--clear-data]` | 需 root:删除工具自身,按反序回收 install 的三步——先 `service uninstall` 停服务并删服务定义,再删二进制与 PATH 入口(macOS 删 `/Library/Application Support/planet-portd/bin/` 下两二进制与指向本产品的 `/usr/local/bin/planet-port` 软链;Linux 删 `/usr/local/bin/planet-port{,d}` 入口与 `/usr/local/lib/planet-port/bin` 真身目录;Windows 删 `C:\Program Files\planet-port\` 三件套并移除 Machine PATH;注意 Windows 的 exe 有映像锁,**经 planet-port.exe 自身发起卸载时该 exe 无法自删**,会输出警告提示手动删除或重启后删);**删除失败不假报成功**:任一删除失败(不存在除外)时「已删除工具本体 / 数据目录已删除」回执不再输出,改为 stderr 警告;**数据目录默认保留**(回执给出路径),`--clear-data` 才一并删除(macOS 连 `/Library/Logs/planet-portd`;Linux `/var/lib/planet-portd`;Windows `C:\ProgramData\planet-port`)——卸载工具不默认连带毁掉用户数据;文本模式进度与回执走 stdout,`-j` 时进度人话走 stderr、stdout 仅 `{"result":"ok"}`,存在删除失败时附警告计数 `{"result":"ok","warnings":<n>}`(退出码不变) |

### service 服务管理

| 命令 | 说明 |
|---|---|
| `service install` | 需 root,按平台落系统服务:**macOS** 拷贝二进制到 `/Library/Application Support/planet-portd/bin/planet-portd`,写 `/Library/LaunchDaemons/cn.imgozi.d.planetport.daemon.plist` 并 `launchctl bootstrap system/`,RunAtLoad=true(装载即随开机启动)、KeepAlive={SuccessfulExit=false}(崩溃等异常退出自动拉起,SIGTERM 优雅退出不拉起);**Linux** 拷 daemon 到 `/usr/local/bin/planet-portd`,写 `/etc/systemd/system/planet-portd.service` 后 `systemctl daemon-reload + enable + restart`,`Restart=on-failure`(异常退出自动拉起,语义对齐 KeepAlive)、WantedBy=multi-user.target(开机自启);两平台均幂等,重装先卸载旧服务;装完等 daemon 在线确认(仅 Linux,macOS 靠 RunAtLoad 装载即拉起、无在线等待);`-j` 时进度人话走 stderr、stdout 仅 `{"result":"ok"}`(macOS 已装载重入附 `"idempotent":true`) |
| `service uninstall` | 需 root:**只卸服务,文件全保留**——**macOS** `launchctl bootout` + 删 plist(含旧版标识清理)与 newsyslog 轮转配置(日志文件保留供查阅);**Linux** `systemctl stop + disable + daemon-reload + reset-failed` + 删 unit;二进制/软链/数据目录一律不动(删工具本体走顶层 `uninstall`);`-j` 回执同 install |
| `service start` | 需 root:macOS `launchctl kickstart -k …` / Linux `systemctl restart planet-portd`(幂等重启);daemon 启动时按派生规则自动恢复 planet;`-j` 成功回执 `{"result":"ok","port":N}`,15s 未在线超时 `{"result":"error"}`(文本模式提示查日志:macOS `daemon.log`、Linux `journalctl -u planet-portd`) |
| `service stop` | 需 root:macOS `launchctl kill TERM …` / Linux `systemctl stop planet-portd`(自带等优雅退出),命中 daemon 的信号优雅退出路径(逐 planet 红线收尾;**保留运行登记**,start 后按派生规则恢复;`planet disable` 禁用的行星不恢复);`-j` 回执 ok / `{"result":"error"}`(超时,仅 macOS)/ `{"result":"warning"}`(KeepAlive 拉起,仅 macOS);Linux 恒 ok 或硬失败 exit 1 |
| `service logs [--lines N] [--follow]` | 无需 root:macOS tail daemon 日志(`/Library/Logs/planet-portd/daemon.log`,默认末 50 行),日志文件不存在时退出码 1;Linux 转 `journalctl --no-pager -n N [-f] -u planet-portd`(journald 无"文件缺失"概念,unit 不存在时 journalctl 报错原样透传);`--follow` 持续跟踪,Ctrl+C 退出 |
| `service status` | 无需 root:尊重 `PLANET_PORT_URL`;ping `/version` 成功 → `运行中(端口 N)`(N 取自 port 文件,**退出码 0**);token 校验失败 → 退出码 1;不在线时按服务定义文件是否存在(macOS plist / Linux unit)区分「未安装」/「已安装未运行」并给出 launchctl / `systemctl is-active` 状态摘要,**退出码 3** |

#### Windows(SCM 服务 planetportd)

服务经 `sc.exe` 管理:程序目录 `C:\Program Files\planet-port\`,数据目录
`C:\ProgramData\planet-port\`(安装时以 icacls 收敛 SYSTEM/Administrators 可写)。
特权校验为管理员令牌,语义对齐 unix root——install / uninstall / start / stop
需管理员(顶层 `install` / `uninstall` 与 `service` 子命令同),非管理员提示并退出码 2;status / logs 无需管理员。

| 命令 | Windows 行为 |
|---|---|
| `service install` | 三件套(CLI / daemon / wintun.dll)落 `C:\Program Files\planet-port\`(exe 同目录找到 wintun.dll 才装,缺位报错引导);已装旧服务先 stop → delete 并等「标记待删」落定再重装;`sc create`(binPath 内嵌 `--service --config-dir`,`start= auto` 开机自启)+ `sc failure … reset= 86400 actions= restart/5000`(异常死亡 5s 后 SCM 拉起,对齐 KeepAlive)+ start 等 15s 在线(超时提示 `sc.exe query planetportd`,服务已建不算安装失败) |
| `service uninstall` | stop + `sc delete` + 按 Comment 前缀 `planet-port:` 清理本产品 NRPT 规则(不触碰他产品规则);程序目录/Machine PATH/数据目录一律不动(删工具本体走顶层 `uninstall`),提示已保留路径 |
| `service start` | 服务 RUNNING 时先 stop 再 start(幂等重启,对齐 kickstart -k);15s 未在线 `-j` 回 `{"result":"error"}` |
| `service stop` | `sc stop` 后等真正 STOPPED(30s,超时 taskkill /F 强杀);强杀属异常死亡,会触发 failure 策略 5s 拉回——等满该窗口如实报告,被拉回时 `-j` 回 `{"result":"warning"}`(对齐 macOS) |
| `service logs` | **不支持**:Windows 服务 stdout/stderr 不落盘(SCM 无重定向),报错退出码 1 |
| `service status` | 在线判定与退出码同 mac/linux;不在线时按 `sc query` 区分「未安装」(查无此服务)/「已安装未运行」(附 SCM 状态名与 pid),退出码 3;sc 输出标签在非英文系统本地化,按 STATE 数值为主解析 |

卸载:`& 'C:\Program Files\planet-port\planet-port.exe' uninstall [--clear-data]`(删服务 + 程序目录 + Machine PATH 入口;数据目录默认保留,`--clear-data` 一并删除;planet-port.exe 自身因映像锁无法自删,会输出警告,需手动删除或重启后删)。安装路径详见 [docs/install.md](docs/install.md) 的 Windows 章节。

## 行为说明

- 单操作成功输出为简式并带 planet 落点,如 `gozi25(3530253632) 200 join OK`(定位链②③生效时用户看不到目标,回执自报家门;落点拿不到时退化为 `200 join OK`);`moon import` 为 `201 moon import OK`;网络 `leave` / `remove` 同款风格(如 `smoke(3530253632) 200 leave OK`)。
- 变更类 `-j` 输出真实响应体:join 为 `{"result":"ok"}`(幂等重入时附 `"idempotent":true`),leave/orbit 为 `{"result":"ok"}`;remove 为 200 JSON 体、deorbit 为 204 空体兜底,两者输出均为 `{"result":"ok"}`,不再是 `null`。
- 网络断开是**记忆而非删除**:断开的网络在 listnetworks(DISCONNECTED 占位行)、networkinfo / get / share 均可见可查,`join` 恢复,`remove` 清除;断开的网络 `set` 报 404。
- 文本模式时间戳本地化(`events` TS、`planet show` 修订时间、`share` 过期时间);`-j` 一律保留原始 epoch(游标/脚本语义不变)。
- `dump -j` 为结构化对象(`planet`/`networks`/`peers`/`events` 各取自对应 JSON 端点),不再是被 quote 一层的 JSON 字符串;`listnetworks` / `listpeers` / `listmoons` 的 `-j` 为分组结构 `planets[]`,各带对应条目数组与该行星 status/online。
- 定位类 409(`planetAmbiguous`/`noPlanetRunning`)在人话层改写为 `--planet` 指引 + 候选列表(跟随 CLI 语言);其余 API 错误原样透传 `error <code>: <message>`。
- 常规请求全局 10s 超时,超时以错误退出(不误报 daemon 未在线);`events --follow`
  的轮询请求无超时,长挂不受影响。
- `set` 的 `allowDefault`/`allowManaged`/`allowGlobal`/`routesDisabled` 在写完
  net_local 后由 daemon 即时重放设备面(路由差分幂等,该撤的立即回撤);
  旧键 `routeViaZeroTier` 等价 `allowDefault`。
- `set` 的校验:布尔键(`allowManaged`/`allowGlobal`/`allowDefault`)仅接受
  `0|1`(其它值返回 400,退出码 2),`dnsMode` 仅接受 `none|network|custom`;
  `routesDisabled` 条目命中网络自身网段(target 与分配地址同网段,停用即切断
  本段)返回 400 `ownSubnetRouteLocked`,退出码 2。
- `dnsMode`/`customDns` 算出的 servers 非空时(仅真实 daemon)经 `networksetup`
  写入主网络服务;servers 为空(不再托管)或 leave 网络 / 停止或删除 planet 时
  还原为自动获取;失败只记事件,不影响网络数据面。

## 退出码

| 码 | 含义 |
|---|---|
| 0 | 成功 |
| 1 | 运行错误(API 4xx/5xx、IO 错误) |
| 2 | 用法错误(非法参数、未知 set key)、planet 歧义(409 + 候选列表)、需 root 命令未提权(install / uninstall / service 组的 install/uninstall/start/stop;Windows 对应管理员令牌缺失,同码) |
| 3 | daemon 不在线,提示 `planet-portd is not running (try: planet-port service start)` |
| 130 | 用户中止:`planet remove` / `install` 确认拒绝 |

---

详细行为背景见 [README.md](README.md) ,手工回归清单见 [docs/cli-regression-checklist.md](docs/cli-regression-checklist.md) 。
