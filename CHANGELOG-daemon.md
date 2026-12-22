# daemon 更新日志

版本号遵循[语义化版本](https://semver.org/lang/zh-CN/)。仅记录 daemon 侧用户可感知变更。

## planet-portd/v0.9.1（2026-12-23）
### 修复

- **install：**homebrew tap 公式推送增加版本回退守卫
- **daemon：**网络自身网段的托管路由禁止停用

## planet-portd/v0.9.0（2026-12-11）
### 修复

- **daemon：**allowManaged off 切断网络下发 DNS 并补 allowDefault 旧键 alias
### 新增

- **daemon：**每网络设置对齐官方四设置
- **daemon：**sink 与 set 端点接入地址过滤并透出本段网段标记

## 未发布
### 破坏性变更

- **daemon：**每网络设置对齐官方四设置,routeViaZeroTier 迁移为 allowDefault(serde alias 无损兼容旧键)
- **daemon：**allowDefault off 语义由托管路由全清改为仅默认路由(0.0.0.0/0、::/0)不生效,其余托管路由照常
### 新增

- **daemon：**新增 allowManaged(默认 true)与 allowGlobal(默认 false)设置,托管路由四级过滤
- **daemon：**路由逐条停用匹配改为网段归一化口径,新增本段网段标记透出

## planet-portd/v0.8.0（2026-12-04）
### 修复

- **daemon：**net_set 设备面重放补 stopping 防护
- **daemon：**设备面重放的 stopping 防护移入持锁闭包
### 新增

- **daemon：**NetLocal 增加托管路由按条停用清单
- **daemon：**netconf 与冲突重扫应用按条停用的托管路由
- **daemon：**set 端点支持 routesDisabled 并即时重放路由面

## planet-portd/v0.7.0（2026-11-30）
### 修复

- **install：**install.ps1 版本解析适配组件化 tag
- **install：**修复一行安装管道场景的两个断点
- **install：**同步安装脚本至组件化 tag 适配版本,恢复一行安装
- **zt-core：**TCP 兜底触发计时只认 planet roots 来源的直包
- **zt-core：**托管路由跳过 via 指向本成员自身地址的条目
- **daemon：**身份导入模式快照收敛进门闩内
- **zt-core：**接口占用探测改用 CString 满足 if_nametoindex 的 C 串约束
- **zt-core：**修复 macOS 过滤链未用变量告警
- **zt-core：**macOS 设备名映射适配内核单元号硬约束
- **zt-core：**localSocket 未指定(-1/0)时从全部绑定 socket 冗余发送
- **zt-core：**directPaths 枚举为空时跳过重灌并记日志
- **zt-core：**pathCheck 补托管路由目标网段并加物理同网段豁免
- **zt-core：**全零掩码的物理网段按 /32 兜底
- **zt-core：**隧道收包改喂 localSocket=-1,UDP 恢复即自然 fail-forward
### 新增

- **daemon：**identity import 资产迁移盘点函数
- **daemon：**identity import 预检返回身份一致标志与资产清单
- **daemon：**identity import 默认完整迁移 planet/网络/moons
- **zt-core：**网络设备名按 nwid 后 8 位 hex 确定派生
- **zt-core：**peer 端点持久化加固与重启重连加速
- **zt-core：**灌注本机地址为核心 directPaths,补齐 LAN 本地发现
- **zt-core：**注册 pathCheckFunction 拒绝 ZT-over-ZT 路径
- **zt-core：**睡眠唤醒检测,唤醒即重灌通道并触碰缓存对端
- **zt-core：**接口枚举统一为 direct_path_ifaces(v4+v6)并加宽黑名单
- **zt-core：**Unix 逐地址绑定 socket 池,收发按池与接口锚定
- **zt-core：**通道巡检 30s diff 池增删与回落自愈

## planet-portd/v0.6.0（2026-11-28）
### 修复

- **zt-core：**网段冲突自动断开后误判 rc=1000 致 planet 整体停机
### 新增

- **daemon：**网络级启用/禁用概念移除,改为连接/断开
- **daemon：**join/leave 语义对齐用户层,remove 独立彻底删除

## planet-portd/v0.5.1（2026-11-26）
### 修复

- **daemon：**--version 与 /version 构建时间统一为本地时间无时区后缀

## planet-portd/v0.5.1-beta.1（2026-11-25）
### 修复

- **daemon：**--version 与 /version 构建时间统一为本地时间无时区后缀

