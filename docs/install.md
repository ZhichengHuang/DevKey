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
3. 如需模拟五种网络申请，初始化后、启用后台服务前点「创建网络测试示例」。它只会新建 ~/.devkey/network.json。已有策略会保留。如只想登记个别目标，跳过此按钮并按[网络测试](network.md#选择代理开关)准备策略。
4. 在「接入设置」先[检查安装文件](#检查安装文件)，确认没有待处理的恢复记录后点击「启用后台服务」。macOS 如果提示需要批准，进入「系统设置 → 通用 → 登录项与扩展」核对开发者与应用，在同意后回到应用再次点击启用。注册状态只表示 macOS 是否允许任务运行，授权服务在线状态请看概览。
5. 服务在线并配置 HTTPS 通道后，可以在接入设置中[显示二维码并用 iPhone 扫码](bridge.md#扫码连接-mac)。也可点击「复制配对码」，把整行交给手机，在手机输入对应域名及配对码，刷新并确认 Mac ID。iPhone 支持[切换最多 8 条连接](bridge.md#在-iphone-切换多台-mac)。同一台 Mac 的预览和系统模式要分别添加。
6. 在「接入 Codex」点「复制 Codex 配置」，核对[绑定配置](codex.md#绑定本机授权服务)中的 mcp-bound、预览模式和绝对路径，将内容合并到 ~/.codex/config.toml。若已存在 mcp_servers.devkey，更新该表，避免重复声明。在项目目录中用 [codex-check 核对当前配置](codex.md#核对-codex-实际配置)，重启 Codex 会话，使用 `codex mcp list` 检查注册。把[调用说明](../devkey/codex/AGENTS.example.md)合并到测试项目的 AGENTS.md。首次接入或升级后按[Codex 只读检查](codex.md#只读检查)核对 get_deployment 和 mac_list_operations 的项目及 preview 标志与预期一致，确认 get_deployment 的 bindingChecked 为 true，再验证 mac_current_task 可用。

退出桌面窗口不会停止后台授权服务和手机桥。可选的[桌面提醒](alerts.md#从-mac-桌面启动)需要应用保持运行。「紧急停止」会撤销授权并尝试恢复网络，服务在本次运行中保持停止状态。需要重新启用时，先停用并注销，再注册。不要同时手动启动同一模式下的服务。

如果启用了[独立隧道登录项](../deploy/tunnel/README.md)，先在 Mac 撤回任务并确认网络恢复，再停用隧道，最后注销手机桥。应用内注销不会移除外部 cloudflared 登录项。

## 检查安装文件

核对构建来源和签名后，先把 DevKey.app 放到固定位置。预览模式需要完成初始化，系统模式需要管理员先安装策略。在 Mac 选择相应模式，点「接入设置 → 后台服务 → 检查安装文件」。检查可在服务离线时运行，不启动服务、不读取配置内容、不写入恢复记录，也不需要管理员密码。

也可用普通用户运行包内命令。按安装模式二选一。预览包如果装在其他目录，请修改命令中的路径。

```sh
"$HOME/Applications/DevKey.app/Contents/Helpers/devkey" check-install
```

```sh
"/Applications/DevKey.app/Contents/Helpers/devkey" --system check-install
```

| 结果 | 如何判断 |
| --- | --- |
| 命令失败 | 先核对位置和模式。应用包要求清单完整、内部归属一致、无链接或额外文件，组和其他用户不可写。预览包可归当前用户或 root，系统包必须归 root。系统模式每次点击启用时会重新核对应用包。 |
| `metadataOnly: true` | 文件属性检查通过。配置目录应归对应用户所有，预览使用 0700，系统使用 root 所有的 0755。config.json 需为 0600 的单链接普通文件。配置文件大小限制为 1 至 16384 字节。 |
| `preview` 与 `systemJobs` | 前者表示本次选择的模式，后者表示是否同时有系统授权服务和桥的文件。正式包也能选择预览。文件存在不能证明服务已注册或运行。 |
| `networkPolicy` | 表示检测到符合文件属性要求的 network.json。上线后用[检查网络设置](network.md)核对实际目标。 |
| `recoveryRecord: true` | 发现 pending-network.json 目录项，包括失效链接。正在测试时也可能出现。请先结束测试、核对实际设置与恢复结果，再执行[升级与卸载检查](#升级与卸载检查)。切勿手动删除恢复记录。 |

检查不会验证文件内容、上级目录的控制权、ACL、签名、公证或开发者身份，也无法保证检查后文件不再改变。正式版需独立执行[发布验证](release.md)，管理员还应核对策略内容、应用和配置目录的实际访问权限。要检查在线状态，请按[接入说明](codex.md#只读检查)查询正在运行的服务。

## 安装前核对系统权限

要确认某个项目能申请哪些操作，先由实际使用 Codex 的普通用户在 Mac 上运行 `review-policy`。它只读取**当前目录**的候选策略，忽略 DEVKEY_HOME，不需要 sudo、签名身份或已运行的后台服务。预览包和正式包都能生成清单。正式启用前请再用最终版本核对。

### 准备候选文件

下面仅用于新装。替换项目名与手机上复制的两把公钥，使用可信版本的程序。命令会创建一个私有临时目录，输出的位置留在本机。若是升级，请在单独目录检查拟保留的原配置，避免重新初始化导致 Mac ID 改变。更换手机应按[换机流程](devices.md#系统模式)操作。

```sh
helper='/Applications/DevKey.app/Contents/Helpers/devkey'
stage="$(mktemp -d)" && (
  set -eu
  umask 077
  cd "$stage"
  "$helper" --system init Example 'READER.APPROVER' > config.json
  "$helper" review-policy
  printf '候选目录 %s\n' "$stage"
)
```

默认只允许配置网络目标，尚未指定任何目标时 capabilities 是空数组。确认需要测试某个操作后，再准备 network.json。例如已预置可信的本机 HTTPS 代理时，可在**同一终端**生成单个目标并检查。按实际服务名及端口修改，勿照搬未核实的配置。

```sh
(
  set -euC
  umask 077
  cd "${stage:?}"
  printf '%s\n' '[{"kind":"https","service":"Wi-Fi","port":8080}]' > network.json
  "$helper" review-policy
)
```

候选目录须由当前用户拥有，权限 0700。只接受 config.json 和可选的 network.json，两者均须归当前用户、权限 0600、单链接普通文件，大小各为 1 至 16384 字节。不要把报告、备份、恢复日志或任何其他文件写进该目录。发现其他条目时请新建干净目录，切勿通过删除恢复记录来通过检查。检查会拒绝示例 VPN 占位符，需使用真实测试服务的 UUID 或删除该目标。每种网络操作最多一个目标。

### 逐项核对结果

- `scope` 应为 `systemCandidate` 且 `offline` 为 true。核对 uid、project、mac 和手机上「复制配对公钥」显示的四段 phoneId。项目名是标识，同一用户下的其他进程也能提交申请。
- 检查每一项 operation、resource、effect 和 policy.options。上例应仅有 network.https，目标为 `system|Wi-Fi|127.0.0.1:8080|300s`。一次批准的使用期限和生效后的恢复时限分开计算，多轮批准则共用 300 秒，最多三轮。若出现 service.restart，确认确实需要重启该指定测试服务。
- `sha256` 绑定本次读取的文件字节。让管理员独立核查策略及受保护的安装副本，在启用前对照下方摘要。任何变动都应重新审查。报告包含机器标识、手机指纹及网络目标，请勿公开。
- 清单使用与服务的 list_capabilities 相同的规则。它不会联系手机、读取撤销历史、检查 ACL、探测网络、启动服务、修复中断的测试或授予权限。签名、安装文件、在线状态与实际恢复仍需分别验证。

## 系统模式的准入条件

仅限具备管理员权限的测试人员在隔离环境中验收。当前预览包不含 LaunchDaemon，正式分发必须先完成签名、公证和真机验收。不要直接把仓库中的 plist 复制到系统路径。程序通过 SMAppService 注册应用包内的服务。

1. 按[正式版发布流程](release.md)检查最终下载包，用 mac-verify 核对可信 Team ID、公证票据和系统信任结果，再把应用安装到受管理员控制的 /Applications/DevKey.app，在使用应用内工具前运行[安装位置核对](release.md#5-核对已安装的正式版)并确认 `reviewed-digest matched`，核对应用及内部文件均归 root 所有，普通用户无法写入或替换。检查目标网络服务、VPN 与测试代理确实受信任。
2. 按[安装前核对系统权限](#安装前核对系统权限)生成候选文件，核对手机指纹和权限清单。默认 service 为 network-only。只有确实需要重启管理员预置的测试服务，才在 init 的公钥参数后额外传入一个 devkey.test.* 标签。
3. 管理员独立审查 config.json 和 [network.json](network.md)，再按[首次安装已审查的策略](#首次安装已审查的策略)写入。若 /Library/DevKey 已存在，请走下方升级流程。不要直接覆盖或为了重新安装而移动原目录。
4. 在 DevKey 中切到系统服务，再进入「接入设置」[检查安装文件](#检查安装文件)。确认包含系统服务文件，核对策略和网络状态后点击启用。管理员在 macOS 系统设置中核准授权服务，返回 DevKey 再次启用以注册当前用户的手机桥。系统桥转发到 8792。重新复制配对码，按下方「用已审查的摘要生成配置」取得 Codex 配置，检查 command 指向稳定安装位置，args 是 `["--system", "mcp-bound", "校验值"]`。使用复制的实际校验值。重连 Codex 后，确认 get_deployment 中的 preview 为 false 且 bindingChecked 为 true。
5. 程序不会放宽 sudo、隐私或系统扩展授权。网络与 VPN 操作范围见[限制](network.md)。常驻进程中只有授权服务使用系统身份，桌面、Codex、桥接器均为普通用户进程。系统模式[离线更换手机](devices.md#系统模式)由管理员在本机单独执行。
6. 完成安装后，按[系统网络实机验收](system-network.md)从拒绝场景开始，用普通用户核验 Codex 申请、手机审批和 macOS 网络设置恢复。

### 首次安装已审查的策略

以下是第 3 步。前两条命令可用预览版离线练习。实际写入只使用经核验的完整正式版。沿用上文的 helper 和 stage，普通用户在候选目录之外创建私有文件。transfer 必须是绝对路径。

```sh
transfer_dir="$(mktemp -d)" && transfer="$transfer_dir/DevKey.policy" && (
  set -euC
  umask 077
  cd "${stage:?}"
  "$helper" pack-policy > "$transfer"
)
```

包内含原始文件、手机公钥、项目及网络目标，没有加密或签名。仅在本机私下交接。若管理员是另一位用户，请将副本存入管理员控制的 0700 目录，文件归管理员所有，权限为 0600，只有一个硬链接。管理员在自己的终端设置 helper 和 transfer 为已验证的应用与副本路径。无论是否同一用户，都需独立确认使用 Codex 的用户编号、手机指纹和操作范围。从已审查的原始文件核对两个 SHA-256 摘要，请勿只信任随包提供的摘要。

```sh
policy_uid='替换为目标用户的十进制 uid'
DEVKEY_CONFIG_SHA256='替换为 config.json 的 64 位小写摘要'
DEVKEY_NETWORK_SHA256='替换为 network.json 的 64 位小写摘要或 none'
"$helper" verify-policy "$policy_uid" "$DEVKEY_CONFIG_SHA256" "$DEVKEY_NETWORK_SHA256" < "${transfer:?}"
```

只有缺少 network.json 才用 `none`，空数组也要核对摘要。报告应与 review-policy 完全一致。仅接受文件重定向，不可使用管道。任何检查失败都应停止。

#### 安装前核对网络初始状态

策略包含网络目标时，可以先用目标 Mac 上日常运行 Codex 的账号执行以下只读检查。使用该账号自己的私有策略包和独立核对的摘要。请勿加 sudo 或 --system。更新网络策略前也可以对新包和新摘要运行同一检查。没有网络目标时跳过。

```sh
"$helper" check-policy-network "$policy_uid" "$DEVKEY_CONFIG_SHA256" "$DEVKEY_NETWORK_SHA256" < "${transfer:?}"
```

即使用预览包内的 helper，这条独立命令也会通过 networksetup 和 scutil 读取真实 Mac 的已选设置。它不连接后台服务、不改设置、不发起审批，也不测试实际流量。输出按策略顺序列出操作名和状态，省略服务名、端口、VPN 编号和系统工具原文。

| 状态 | 下一步 |
| --- | --- |
| baseline | 设置符合该项[初始条件](network.md#先做一次可重复验证)。另行核对测试服务可信且可用 |
| active | 已处于目标状态。先核实谁在使用，不要接管或自动关闭 |
| unknown | 目标不存在、设置不符、系统输出无法识别或读取失败。检查目标、设置和访问权限 |

至少有一个目标且全部为 baseline 时，才返回成功和 `allAtBaseline: true`。无目标、存在其他状态或无法验证策略包时均返回非零。未通过包校验不会输出报告。状态可能随时变化，启用服务后仍要[检查当前设置](network.md#检查当前设置)，执行前服务会再次核对。

#### 写入已确认的系统策略

确认应用、/Library 及其访问控制列表不允许普通用户替换文件，且不存在 /Library/DevKey。管理员在交互终端执行一次下方命令。

```sh
sudo /Applications/DevKey.app/Contents/Helpers/devkey --system install-policy "$policy_uid" "$DEVKEY_CONFIG_SHA256" "$DEVKEY_NETWORK_SHA256" < "${transfer:?}"
```

sudo 可能要求系统身份验证。再次核对终端显示的完整清单，输入屏幕指定的确认语，例如目标 uid 为 501 时输入 `INSTALL 501`。回车留空即可取消。不要将管理员密码交给 DevKey 或 Codex。此步骤不保存密码，不改 sudoers，也不会批准或启动后台服务。

安装程序只读取已经打开的文件，先比对摘要，再解析和检查策略。确认后在 /Library 下新建临时目录，写入、同步并回读文件，最后一次性创建 /Library/DevKey，拒绝覆盖已有目录或链接。目录权限为 0755，文件归 root 所有且权限为 0600。意外中断可能留下 .DevKey-install- 开头的临时目录。若提示 `policy published but parent sync failed`，策略已经写入，请先由管理员核实文件和摘要，切勿盲目重试。

成功后返回[第 4 步](#系统模式的准入条件)完成系统设置授权。确认服务加载了相同的策略后，安全移除不再需要的临时副本，保留独立审查记录。

### 真机首次安装验收

只在可重置且从未安装过系统策略的测试 Mac 上操作。先完成签名、公证、应用位置和实际权限核验，使用专用测试手机。没有破坏原安装或真实网络设置的测试前提时，请保留为未验收。

1. 普通用户完成上述离线核对。有网络目标时，在测试 Mac 上对照系统设置核实只读报告，确认检查前后设置不变且无授权弹窗。另用错误的摘要运行 verify-policy，确认拒绝且没有输出报告。让管理员用自己的私有副本重做核对，确认目标 uid 并未变成管理员账号。
2. 管理员使用正确参数运行首次安装，看到清单后回车取消。确认没有创建 /Library/DevKey、注册服务或触发手机申请。若系统没有把标准输入保留为普通文件，命令会拒绝。记录 macOS 与 sudo 版本，不要改动系统安全配置。
3. 再次执行并确认。核对实际文件、所有者、权限和摘要，检查系统设置中尚未注册新服务。用相同参数再次请求首次安装，确认拒绝且文件未变。记录系统身份验证次数及 DevKey 确认次数，两者分开统计。
4. 按系统模式第 4 步启用并核对服务。使用错误摘要运行下方命令应拒绝生成配置，正确摘要才输出绑定配置。换回普通用户验证 Codex 绑定、手机拒绝与[真实网络恢复](system-network.md)。不要把安装时的确认算作任何一次网络操作的授权。

### 用已审查的摘要生成配置

**桌面流程**　首次接入或策略发生确认过的变化时，普通用户切到系统服务，打开「接入设置 → 接入 Codex」。从独立审核的记录中分别粘贴 config.json 和 network.json 的 SHA-256。网络策略文件不存在时第二项填 `none`，不要留空。不要输入管理员密码、手机配对码或任何私钥。

点击「核对策略并复制配置」。桌面会先检查正式包、系统策略文件属性、网络策略有无和恢复记录，再用包内辅助程序发起下面的核对。成功时只复制标准的系统绑定配置。失败时不改剪贴板，旧内容可能仍在，请勿粘贴。预览应用不含系统服务，不能完成这项操作。

将成功复制的配置合并到自己的 Codex 用户配置，保留其他设置。用「Codex 接入自检」检查后重启 Codex 会话，再[核对实际生效的配置](codex.md#核对-codex-实际配置)。自检无需重复输入摘要，也不执行安装或授权操作。

**终端流程**

普通用户从独立核对过的 review-policy 报告中复制两个 64 位小写十六进制摘要。未设置网络策略时第二项必须写成 `none`，即使内容为空数组的文件也有自己的摘要。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
export DEVKEY_CONFIG_SHA256='替换为 config.json 摘要'
export DEVKEY_NETWORK_SHA256='替换为 network.json 摘要或 none'
"$helper" --system codex-config --reviewed "$DEVKEY_CONFIG_SHA256" "$DEVKEY_NETWORK_SHA256"
```

只有系统服务启动时解析的文件与审核记录逐字节一致，且服务未停止、手机未撤销、没有等待审批、仍可用或正在执行的任务，且没有待恢复记录时，命令才会输出绑定到该服务的 TOML。它会核对同一连接的系统身份、用户及工具版本，不读取 root 的文件，也不更改 Codex 配置。将结果用于[接入 Codex](codex.md)。这两个摘要只在生成时检查，后续连接仍核对实际权限、设备和工具绑定。Mac 前台与后台应一起更新。缺少空闲检查确认的旧服务会被拒绝。为兼容保留的不带 --reviewed 的终端命令不执行这次文件比对。

没有输出或报错时先核对安装版本与服务状态。替换文件后按升级流程安全重启，再重新核对。不要通过去掉参数来跳过失败的比对。摘要无法证明管理员身份、应用签名或审批设备在线。


## 升级、回滚与卸载

使用[模型列表](catalog.md)时，升级前核对密钥位置。新版只读当前用户的默认钥匙串，旧版可能在多个钥匙串中查找。回滚前先停用外部访问并核对是否有同名旧项。卸载时如需清理专用密钥，在完成下方检查、注销预览服务后，先[移除本地项](catalog.md#在-mac-管理模型密钥)，再移除应用和配置。服务商端的撤销需要单独完成。

使用[个人 APNs 提醒](alerts.md)时，先在原连接中关闭提醒，逐个模式检查桌面提醒已停止，并退出手动启动的 notify。维护检查可提示本应用当前模式的桌面提醒仍在运行。请另行确认手动启动的 notify 和其他用户的进程。检查不会清理推送密钥。升级后请核对签名和钥匙串权限，按需重新登记。卸载时单独移除本机对应钥匙串项目，并在确认不影响其他用途后撤销专用密钥。

### 代理策略兼容性

本版为 Codex 增加了 mac_check_network。工具定义变化时，即使项目、配对和安装路径未变，旧版 mcp-bound 校验值也会失效。替换后在 Mac 确认对应版本的服务已启动，再重新复制本机配置并用 [codex-check](codex.md#核对-codex-实际配置) 核实。回滚时也要核对目标版本的绑定配置。不要混用不同版本的辅助程序和服务。

现有 DNS、SOCKS、VPN 目标格式不变。升级前请检查[网络策略文件属性](network.md#策略文件要求)，尤其是链接、文件大小和权限。升级不会自动添加目标。计划使用 [HTTP 或 HTTPS 代理](network.md#选择代理开关)时，先完成下方检查和两端升级，再单独登记需要的开关。旧版 Mac 无法处理 http 或 https 策略和对应的恢复记录，旧版手机会拒绝包含这些操作的申请。回滚前先用当前版本确认网络恢复且无待处理记录，注销后移除新目标，再安装旧版本。

### 升级与卸载检查

在 Mac 选择要维护的模式，打开「接入设置 → 升级与卸载检查」。检查只读取当前模式的状态，不会停止任务、撤销授权、修改网络或卸载应用。每个用过的模式都要单独检查。预览包无法核实系统模式，请使用原来安装的正式应用检查系统服务。

| 看到的提示 | 如何处理 |
| --- | --- |
| 有等待审批、已批准或网络测试中的任务 | 先结束相关 Codex 任务和网络测试。可在概览[撤销单项申请](devices.md#在-mac-撤销单项申请)，随后核对实际网络。关闭外部隧道，退出手动启动的 grant-status。需要立即中止时可用「紧急停止」，随后核对网络。 |
| 手机撤销或网关暂停未保存 | 保持服务进程运行，隔离外部访问，修复存储。在 Mac 重试[撤销手机](devices.md)或[暂停同一环境](environments.md)，确认已保存。不要重启、升级或注销。 |
| 网络未恢复、存在恢复记录或无法读取 | 保留应用、策略与 pending-network.json，按[网络恢复说明](network.md)核对。不要删除记录来通过检查。 |
| 状态不完整、无法连接或检测到手动进程 | 检查应用版本、服务进程、配置目录与 control.sock。手动服务须先用对应模式的 stop 确认恢复及保存状态，再退出 serve 和 bridge。不要直接删除控制文件。 |
| 后台任务已登记或待批准 | 处理上述问题后，点击「停用并注销后台服务」并再次确认。等待系统处理后重新检查。 |
| 本模式的桌面提醒仍在运行 | 在「iPhone 审批提醒」停止后复查。该检查只读取本应用中的提醒状态。 |
| 隧道登录项仍处于加载状态 | 即使手机桥已停，独立登录项仍可能每 90 秒重试。按[隧道停用步骤](../deploy/tunnel/README.md#停止升级和卸载)核对并停用同一模式的登录项。 |
| 隧道登录项文件仍在 | 先确认对应任务已停用，核对文件归属与原计划，再将其移出登录目录。不要只删除程序。 |
| 无法确认隧道登录项已移除 | 在登录用户的图形会话中复查。核对目录、链接和 launchctl 查询权限。保留原应用及计划。 |
| 手机桥端口未确认释放 | 检查当前用户的登录项和占用端口的程序。检查只尝试连接本机 127.0.0.1 的预览端口 8791 或系统端口 8792，不发送应用数据。其他程序也可能占用该端口，不会自动结束进程。 |

预览模式的本机令牌校验已成功或失败、目标符合校验格式且剩余次数为零时，即使原 Codex 连接还开着，也不会单独阻止注销。其他检查仍然生效。

确认注销时，桌面应用会重新检查。已登记且正在运行的授权服务按下列顺序停用。

1. 向当前授权服务发送一次 stop，核对模式、申请与授权是否结束、暂停与撤销是否保存、网络是否恢复，以及磁盘上是否还有恢复记录。
2. 注销手机桥。复查手机桥确已注销、授权服务的登记状态未变。使用第一步的同一条连接发送一次 status，复核停止状态和恢复记录，再注销授权服务。即使手机桥已经关闭也要复核。仅待系统批准且尚无控制连接的情况，前后都必须确认控制文件和恢复记录不存在。
3. 若提示手机桥尚未注销，等待 macOS 更新登记状态。若连接中断、控制文件更换或复核失败，本次不会发起授权服务注销，也不会自动向新进程发送 stop。此时手机桥可能已经关闭，原授权也可能撤销。请保留应用、配置和恢复记录，重新运行「升级与卸载检查」，核实当前进程、保存状态和实际网络。只要原服务仍在运行，停止状态下也能重试保存。确认安全后由本人重新发起停用。

复核和 macOS 注销是两次独立操作，最后一次检查后仍可能发生变化。不要同时操作系统设置或启动其他服务。直接退出进程、关机或从系统设置移除登录项会绕过应用内检查。完成后仍要重新检查。

「未发现阻塞项」仅代表检查当时没有发现上述问题。还需独立确认其他模式、其他用户、手动进程、自定义端口、外部隧道、签名和备份。服务离线时检查无法验证历史记录的完整性。

### 只读核对隧道登录项

已安装的可信辅助程序支持单独检查。即使桌面应用或授权服务未运行、隧道工具已移走，也可用此命令排查。请在自己的 Mac 上以普通用户执行。下面分别给出两种安装的命令，按实际使用的模式选择。

```sh
"$HOME/Applications/DevKey.app/Contents/Helpers/devkey" check-tunnel-login
/Applications/DevKey.app/Contents/Helpers/devkey --system check-tunnel-login
```

- 预览和系统桥分别对应 dev.devkey.tunnel.preview 和 dev.devkey.tunnel.system。两者均在当前用户的图形会话中运行。命令从系统的账户记录取得主目录，检查 Library/LaunchAgents 下同名 plist 的目录项，不读取文件内容。自定义 HOME 或 DEVKEY_HOME 不会改变检查位置。
- loginFile 表示是否发现目录项，包括失效链接。jobLoaded 表示能否在当前用户的 gui 域查询到该任务，即使进程已经退出，任务也可能仍然处于加载状态。仅当 launchctl 明确返回找不到服务且图形会话可查询时才判断未加载。任一字段为 null 表示未确认。
- 仅当两项都是 false，才输出 clear 为 true 并以 0 退出。其他结果退出码非零。检查不会启动、停用或删除任何服务，不显示文件路径、凭据或系统查询的原始输出，不访问 Cloudflare。只有本次检查的固定名称和当前用户在范围内。前台隧道、其他名称、其他账户以及 DNS 和云端路由仍须独立复核。
- 该命令不能代替桌面维护检查。紧急停止和撤销仍然可用。停用应用自带的服务不会注销独立隧道，移除文件也不会停止已加载的任务。

### 单独更新系统网络目标

**只有修改允许测试的目标时才需要管理员。** 例如将测试用 HTTPS 代理端口从 8080 改成 8888，或增加一个已配置的 VPN。日常申请继续由已登记的手机审批。更新不会启动服务、修改实际网络设置或授予 Codex 权限。只能更改 network.json，不能更改项目、用户、Mac ID、手机密钥或重启服务的范围。换机请走[独立流程](devices.md#系统模式)。

#### 先用普通用户审查差异

从上次独立核验的本地备份准备 previous 目录。在另一个 proposed 目录中保留逐字节相同的 config.json，只修改 network.json。不要重新运行 init。两个目录都要符合[候选文件要求](#准备候选文件)，不能直接使用线上服务目录。备份与当前安装不符时停止。下列命令还会生成可用于反向审查的旧策略包。仅在本机私下保管这些文件。

```sh
helper='/Applications/DevKey.app/Contents/Helpers/devkey'
previous='/absolute/path/to/previous'
proposed='/absolute/path/to/proposed'
transfer_dir="$(mktemp -d)" && (
  set -euC
  umask 077
  cd "${previous:?}"
  "$helper" review-policy
  "$helper" pack-policy > "$transfer_dir/old.policy"
  cd "${proposed:?}"
  "$helper" review-policy
  "$helper" pack-policy > "$transfer_dir/new.policy"
  printf '交接目录 %s\n' "$transfer_dir"
)
```

分别核对两份清单、手机指纹、用户、启用的操作及独立保存的文件摘要。只有文件不存在时对应的值才是 none。内容为空数组的文件仍有摘要。以下参数必须用实际核实的值替换。同一终端运行。

```sh
policy_uid='替换为目标普通用户的十进制 UID'
config_sha='替换为相同的 config.json 的 SHA-256'
old_sha='替换为当前 network.json 的 SHA-256 或 none'
new_sha='替换为新 network.json 的 SHA-256 或 none'
(
  set -eu
  cd "${previous:?}"
  "$helper" review-network-update "$policy_uid" "$config_sha" "$old_sha" "$new_sha" < "${transfer_dir:?}/new.policy"
  cd "${proposed:?}"
  "$helper" review-network-update "$policy_uid" "$config_sha" "$new_sha" "$old_sha" < "${transfer_dir:?}/old.policy"
)
```

第一份报告是正向变更，第二份是回滚。核对 added、removed 和 unchanged 的完整操作及目标，改端口会同时出现一个移除项和一个新增项。可重启的测试服务只能出现在 unchanged 中。比较使用当前版本的规则，无法判断旧程序的实现是否相同。仅改变格式或顺序时可能没有权限差异，摘要仍会改变。两个摘要完全相同时拒绝提交。报告含私有配置，切勿上传。

#### 管理员离线确认

仅限完成签名、公证和安装位置验证的完整正式版。先按[升级与卸载检查](#升级与卸载检查)结束所有任务并确认网络恢复，停用并注销后台服务，等待进程退出，关闭外部隧道和手动启动的桥。管理员独立核实 /Library、应用、服务目录及 ACL 不允许普通用户替换或写入，且有可用的原始策略备份。不要在预览包、生产网络或无法恢复的设备上尝试。

- 仅适用于已经启动过且正常停用的系统服务，须有原有的单链接 0600 服务锁。禁止手动创建锁、删除控制套接字、删除恢复日志或清理撤销记录来绕过检查。
- 要求已安装的 config.json 和存在的 network.json 均为 root 所有的单链接 0600 普通文件。若手机已撤销、撤销历史不一致或有遗留记录，先按[设备管理](devices.md)和[恢复说明](network.md)处理。
- 使用前述四个核实过的参数。若管理员为另一用户，应独立接收并核实旧、新候选文件和私有交接包，按[首次安装](#首次安装已审查的策略)中的归属和权限要求保存。命令只从重定向的文件读取新策略包。sudo 可能要求本机身份验证，不要交给 Codex 或通过聊天发送。

```sh
sudo /Applications/DevKey.app/Contents/Helpers/devkey --system update-network-policy "${policy_uid:?}" "${config_sha:?}" "${old_sha:?}" "${new_sha:?}" < "${transfer_dir:?}/new.policy"
```

程序锁定服务目录内原有的 server.lock，根据**实际已安装文件**重算差异。确认终端清单与正向审查结果一致后才输入提示中的确认语，例如 NETWORK 501。留空回车取消。确认后再次核对锁、旧策略、设备历史、套接字和恢复记录。在管理员独占维护的前提下，新文件写入私有临时文件并同步回读，再同目录重命名。新摘要指定 none 且新包确实没有 network.json 时会移除该文件。写入后同步目录并回读。如果报错提示 network policy already changed，或进程意外退出，请保持停服，由管理员核实磁盘文件再决定下一步。切勿盲目重试。临时文件名以 .DevKey-network- 开头。

回到桌面「检查安装文件」，重新启用同版本服务。系统模式启用前也会重新核对应用和策略文件属性。使用新摘要[核对并生成 Codex 配置](#用已审查的摘要生成配置)，核实 list_capabilities 的准确范围和连接指纹，再按[真机检查](system-network.md)从拒绝和恢复开始测试。旧授权不可复用。

回滚也需要先结束任务、恢复网络、注销服务并再次审查。只在磁盘仍是已核实的新版策略、原配置与配对未变化且旧策略仍受信任时，按反向审查结果执行下方命令。随后用旧摘要重新核对。不要还原整个服务目录或覆盖撤销历史。

```sh
sudo /Applications/DevKey.app/Contents/Helpers/devkey --system update-network-policy "${policy_uid:?}" "${config_sha:?}" "${new_sha:?}" "${old_sha:?}" < "${transfer_dir:?}/old.policy"
```

[隔离测试](../checks/network-update.py)覆盖两种服务配置、五种网络操作、文件缺失、空数组、重排和反向变更，核对 180 组清单、20 组相同摘要及 10 组身份变更拒绝。Rust 测试仅在临时目录模拟确认和文件替换。真实 sudo、系统服务、管理员终端、APFS 持久性及变更后设备审批仍须在测试 Mac 验收。

### 替换或移除应用

- 确认两个任务均已关闭、系统已处理注销，旧进程已退出。保留原签名版本和配置备份，在相同路径替换应用。按[核对已安装的正式版](release.md#5-核对已安装的正式版)比对目标版本和实际应用。回滚时重新使用原版本的源码和摘要，早期版本如缺少此检查，按其签名流程并独立核对文件及权限。重新启用并验证服务、密钥和 Codex 配置。遇到问题先停用新版，再恢复兼容的旧版。按[备份与回滚](devices.md#备份与回滚)保留最新的两份撤销清单和数量下限。使用过[网关环境暂停](environments.md)的预览目录还需保留两份暂停清单，启用后逐项核对。请检查 config.json 和撤销文件均为 0600、所有者正确的单链接普通文件。不要降级到不支持这些保护的版本或明文桥。
- 彻底退出并注销服务后，可以移除应用和对应的 Codex 配置表，取消隧道与 DNS 路由。用户配置、系统策略和审计数据默认保留。确认网络已恢复后，再由对应所有者按自己的留存要求归档或移除 ~/.devkey 和 /Library/DevKey。清除 iPhone 连接信息不会撤销旧手机公钥，换机前请按[撤销与更换手机](devices.md)处理。

### 真机维护验收

在隔离 Mac 上记录构建版本、macOS 版本、模式和每步结果。使用测试配对和测试策略，保留本机控制权。记录中不要附上密钥、配对码或完整审计文件。

1. 注册后台服务。在 Codex 发起未审批的测试申请，执行检查。确认显示等待数量，手机仍能查看并拒绝原申请。存在测试授权时再检查，确认检查本身不终止授权。
2. 预览模式下发起一次模拟网络测试。确认检查会提示尚未恢复，正常结束并复核。系统模式按[实机验收流程](system-network.md)单独验证网络恢复。故障写盘用下方临时目录测试覆盖，勿在实机破坏策略文件。
3. 如启用了隧道登录项，先核对两项均在。停用后复查任务已卸载但文件仍在，移出核实过的文件后再查两项都已消失。关闭外部入口，按上文停用并注销。复查两项注册状态、控制连接、网络恢复记录与默认端口。重新登录后验证后台服务未自行重启。
4. 备份并升级，核对签名、策略、手机配对、暂停与撤销记录，验证已撤销的设备和旧授权继续无效，新申请须重新批准。使用兼容的上一个版本重复回滚验证。
5. 再次注销，按上文卸载。重启后确认登录项、系统服务、旧进程、监听端口、外部路由及 Codex 入口已移除，网络与基线一致。复核原有归档仍可读取。

以下自动化测试只验证本地判断、控制请求与临时服务的持久化重试。SMAppService 注册、登录及重启必须在 Mac 上另行验收。

```sh
cargo test --locked --manifest-path devkey/desktop/Cargo.toml --lib services::
cargo test --locked --manifest-path devkey/Cargo.toml --test preview pause_retry_after_stop
```

下列专项测试用独立临时目录启动两个先后运行的普通用户预览进程。第一个停止后重启服务，旧连接必须无法通过复核，第二个进程应保持运行，直到发出新的一次停用请求。不接触已有服务，不注册登录项。请从已核对的源码目录运行。

```sh
(
  set -e
  CARGO_TARGET_DIR="$(mktemp -d)"
  export CARGO_TARGET_DIR
  printf '编译目录 %s\n' "$CARGO_TARGET_DIR"
  cargo build --locked --manifest-path devkey/Cargo.toml --bin devkey
  DEVKEY_TEST_REMOVAL_HELPER="$CARGO_TARGET_DIR/debug/devkey" \
    cargo test --locked --manifest-path devkey/desktop/Cargo.toml --lib \
      services::removal::tests::removal_survives_real_preview_restart_without_stopping_the_new_process -- --ignored --exact
)
```

确认输出包含 1 passed。测试进程的临时目录由测试程序回收。上例单独创建的编译目录可在核实后清理。
