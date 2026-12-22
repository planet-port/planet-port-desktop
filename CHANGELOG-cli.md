# cli 更新日志

版本号遵循[语义化版本](https://semver.org/lang/zh-CN/)。仅记录 cli 侧用户可感知变更。

## planet-port/v0.10.0（2026-12-23）
### 新增

- **cli：**install 新增 --no-downgrade 跳过降级

## planet-port/v0.9.2（2026-12-11）
### 修复

- **install：**homebrew tap 公式推送增加版本回退守卫

## planet-port/v0.9.1（2026-12-11）
### 修复

- **cli：**Windows 经 SSH/服务会话安装时 PATH 提示语如实告知生效条件

## planet-port/v0.9.0（2026-12-05）
### Feat

- **daemon：**每网络设置对齐官方四设置
### 新增

- **cli：**set 命令原生支持官方三设置并同步文档契约

## planet-port/v0.8.0（2026-11-30）
### 修复

- **install：**install.ps1 版本解析适配组件化 tag
- **install：**修复一行安装管道场景的两个断点
- **install：**同步安装脚本至组件化 tag 适配版本,恢复一行安装
- **zt-core：**TCP 兜底触发计时只认 planet roots 来源的直包
- **zt-core：**托管路由跳过 via 指向本成员自身地址的条目
- **cli：**资产迁移预览仅文本模式输出
- **cli：**身份导入迁移回执三处缺口
- **zt-core：**接口占用探测改用 CString 满足 if_nametoindex 的 C 串约束
- **zt-core：**修复 macOS 过滤链未用变量告警
- **zt-core：**macOS 设备名映射适配内核单元号硬约束
- **zt-core：**localSocket 未指定(-1/0)时从全部绑定 socket 冗余发送
- **zt-core：**directPaths 枚举为空时跳过重灌并记日志
- **zt-core：**pathCheck 补托管路由目标网段并加物理同网段豁免
- **zt-core：**全零掩码的物理网段按 /32 兜底
- **cli：**macOS 全新安装先建 bin 目录再落盘二进制
- **zt-core：**隧道收包改喂 localSocket=-1,UDP 恢复即自然 fail-forward
### 新增

- **cli：**identity import 资产迁移预览与逐项回执
- **zt-core：**网络设备名按 nwid 后 8 位 hex 确定派生
- **zt-core：**peer 端点持久化加固与重启重连加速
- **zt-core：**灌注本机地址为核心 directPaths,补齐 LAN 本地发现
- **zt-core：**注册 pathCheckFunction 拒绝 ZT-over-ZT 路径
- **zt-core：**睡眠唤醒检测,唤醒即重灌通道并触碰缓存对端
- **zt-core：**接口枚举统一为 direct_path_ifaces(v4+v6)并加宽黑名单
- **zt-core：**Unix 逐地址绑定 socket 池,收发按池与接口锚定
- **zt-core：**通道巡检 30s diff 池增删与回落自愈
- **cli：**拆分卸载语义,新增顶层 uninstall 命令

## planet-port/v0.7.0（2026-11-28）
### 修复

- **cli：**显式版本安装旧 tag 识别回归
- **zt-core：**网段冲突自动断开后误判 rc=1000 致 planet 整体停机
### 新增

- **cli：**命令面收敛为 join/leave/remove
- **cli：**listnetworks 冲突网络在 IP 列显示提示文字

## planet-port/v0.6.0（2026-11-26）
### 修复

- **cli：**--version 构建时间统一为本地时间无时区后缀
- **cli：**install.sh 显式版本参数适配组件化 tag
### 新增

- **cli：**--version 分行列出 cli 与 daemon 版本

## planet-port/v0.6.0-beta.1（2026-11-26）
### 修复

- **cli：**--version 构建时间统一为本地时间无时区后缀
- **cli：**install.sh 显式版本参数适配组件化 tag
### 新增

- **cli：**--version 分行列出 cli 与 daemon 版本

