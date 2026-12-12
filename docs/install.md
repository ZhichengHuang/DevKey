# Mac 安装、升级与移除

需要 Apple Silicon Mac 和 macOS 14 或更新版本。DevKey 处于开发验证阶段。预览适合验证配对、Codex 工具与审批，不能用来证明系统网络已改变。

## 选择构建

| 构建 | 服务 | 监听地址 | 签名与用途 |
| --- | --- | --- | --- |
| mac | 当前用户的预览服务和手机桥 | 127.0.0.1:8791 | 本地 ad hoc 签名，用于开发 |
| mac-release 签名候选版，经公证及装订后 | 包含预览服务，另有系统级授权服务和用户级系统桥 | 系统桥为 127.0.0.1:8792 | 需要 Developer ID Application 签名、Apple 公证和管理员批准 |

两种模式有不同的配置目录、Mac ID 和配对码。手机审批通过[加密桥](bridge.md)。如独立启用[模型列表](catalog.md)，普通用户服务会直接向所选服务商发出只读 HTTPS 请求。手机桥只在对应用户登录后运行。系统服务没有 HTTP 监听器，默认没有服务重启权限。

### 构建或核对预览包

按照 [Apple 构建](apple.md) 在本机打包。在 GitHub [Actions](https://github.com/ZhichengHuang/DevKey/actions/workflows/check.yml) 成功运行的 Artifacts 中也可下载对应提交的预览归档，保留七天。解开外层归档，在包含 SHA256SUMS 的目录中执行

```sh
shasum -a 256 --check SHA256SUMS
```

核对输出和同一运行的 Check preview contents 步骤。可在对应的源码根目录执行 `cargo run --locked --manifest-path xtask/Cargo.toml -- mac-preview-check /absolute/path/to/DevKey.app` 检查解压后的预览版。校验和用于检查文件完整性，不能替代 Apple 签名或公证。下载的 ad hoc 应用可能被 Gatekeeper 或后台服务策略拒绝。请使用本机构建或经公证版本，不要关闭系统保护。

### 从桌面接入

1. 把应用移到稳定位置，例如用户目录下的 Applications，确认没有另一份 DevKey 正在运行。已手动运行 serve 和 bridge 的用户，先用 stop 检查恢复状态，再退出这两个进程。
2. 在 [iPhone 测试包](apple.md#iphone) 中选择「复制配对公钥」。按[手机指纹核对步骤](devices.md)确认公钥，在 Mac 的「接入设置」填写项目名和两把公钥，点击「初始化预览」。使用默认的 ~/.devkey 目录，已有配置不会被覆盖。不要给桌面或后台服务设置 DEVKEY_HOME。
3. 如需模拟网络申请，在启用后台服务前按[网络测试](network.md)准备 ~/.devkey/network.json。
4. 点击「启用后台服务」。macOS 如果提示需要批准，进入「系统设置 → 通用 → 登录项与扩展」核对开发者与应用，在同意后回到应用再次点击启用。注册状态只表示 macOS 是否允许任务运行，授权服务在线状态请看概览。
5. 服务在线后点击「复制配对码」，将整行交给手机。配置 HTTPS 通道后，在手机输入对应域名及配对码，刷新并确认 Mac ID。iPhone 支持[切换最多 8 条连接](bridge.md#在-iphone-切换多台-mac)。同一台 Mac 的预览和系统模式要分别添加。
6. 点击「复制 Codex 配置」，核对绝对路径，将内容合并到 ~/.codex/config.toml。若已存在 mcp_servers.devkey，更新该表，避免重复声明。重启 Codex 会话，使用 `codex mcp list` 检查注册。把[调用说明](../devkey/codex/AGENTS.example.md)合并到测试项目的 AGENTS.md。确认 mac_list_operations 的 preview 标志与预期一致。首次接入时按[Codex 演练](codex.md)验证 mac_current_task 可用。

退出桌面窗口不会停止后台服务。「紧急停止」会撤销授权并尝试恢复网络，服务在本次运行中保持停止状态。需要重新启用时，先停用并注销，再注册。不要同时手动启动同一模式下的服务。

## 系统模式的准入条件

仅限具备管理员权限的测试人员在隔离环境中验收。当前预览包不含 LaunchDaemon，正式分发必须先完成签名、公证和真机验收。不要直接把仓库中的 plist 复制到系统路径。程序通过 SMAppService 注册应用包内的服务。

1. 按[正式版发布流程](release.md)检查最终下载包，用 mac-verify 核对可信 Team ID、公证票据和系统信任结果，再把应用安装到受管理员控制的 /Applications/DevKey.app，核对应用及内部文件均归 root 所有，普通用户无法写入或替换。检查目标网络服务、VPN 与测试代理确实受信任。
2. 用要接入 Codex 的普通用户运行包内的 `Contents/Helpers/devkey --system init PROJECT READER.APPROVER`，将标准输出保存到私有目录中的 config.json，核对实际 UID、项目、Mac ID 与手机公钥。此命令只生成配置，不启动系统进程。默认 service 为 network-only。只有确实需要重启管理员预置的测试服务，才额外传入一个 devkey.test.* 标签。
3. 管理员独立审查 config.json 和 [network.json](network.md)，检查没有多余的授权项。首次安装时可在只含审核后文件的私有目录中使用下列命令。若 /Library/DevKey 已存在，先执行下面的升级流程，禁止直接覆盖。仅在确定需要网络操作时安装 network.json。

```sh
sudo /usr/bin/install -d -o root -g wheel -m 0755 /Library/DevKey
sudo /usr/bin/install -o root -g wheel -m 0600 config.json /Library/DevKey/config.json
sudo /usr/bin/install -o root -g wheel -m 0600 network.json /Library/DevKey/network.json
```

4. 在 DevKey 中切到系统服务，再进入「接入设置」点击启用。管理员在 macOS 系统设置中核准授权服务，返回 DevKey 再次启用以注册当前用户的手机桥。系统桥转发到 8792。重新复制配对码和 Codex 配置，检查 command 指向稳定安装位置，args 是 `["--system", "mcp"]`。
5. 程序不会放宽 sudo、隐私或系统扩展授权。网络与 VPN 操作范围见[限制](network.md)。常驻进程中只有授权服务使用系统身份，桌面、Codex、桥接器均为普通用户进程。系统模式[离线更换手机](devices.md#系统模式)由管理员在本机单独执行。
6. 完成安装后，按[系统网络实机验收](system-network.md)从拒绝场景开始，用普通用户核验 Codex 申请、手机审批和 macOS 网络设置恢复。

## 升级、回滚与卸载

- 先结束 Codex 任务并关闭外部隧道。若手动运行了 grant-status，请在启动它的终端退出，确认测试端口已释放。在每个已启用的模式点击「停用并注销后台服务」，再次确认。程序先停止授权，再核验网络恢复结果，随后分别注销桥和授权服务。在服务启用却失联或恢复结果不确定时，不会强行注销。
- 如果显示需要恢复，保留应用、策略及 pending-network.json。按[网络恢复说明](network.md)核对后重试。不要仅凭窗口已退出就替换文件。
- 确认两个任务均已关闭、系统已处理注销，旧进程已退出。保留原签名版本和配置备份，在相同路径替换应用。重新启用并验证服务、密钥和 Codex 配置。遇到问题先停用新版，再恢复兼容的旧版。按[备份与回滚](devices.md#备份与回滚)保留最新的两份撤销清单和数量下限。使用过[网关环境暂停](environments.md)的预览目录还需保留两份暂停清单，启用后逐项核对。请检查 config.json 和撤销文件均为 0600、所有者正确的单链接普通文件。不要降级到不支持这些保护的版本或明文桥。
- 彻底退出并注销服务后，可以移除应用和对应的 Codex 配置表，取消隧道与 DNS 路由。用户配置、系统策略和审计数据默认保留。确认网络已恢复后，再由对应所有者按自己的留存要求归档或移除 ~/.devkey 和 /Library/DevKey。清除 iPhone 连接信息不会撤销旧手机公钥，换机前请按[撤销与更换手机](devices.md)处理。
