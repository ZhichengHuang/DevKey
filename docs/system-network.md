# 在 Apple Silicon Mac 和 iPhone 上验收真实网络变更

仅在**隔离的测试 Mac** 上操作。一次只选一个目标、一种场景。多轮场景可能自动连续切换同一设置三次。批准后可能断网，须有人在 Mac 旁边，能直接查看系统设置和恢复原值。只想试用审批时，请先跑[普通用户预览](paired.md)，无需开通系统服务。

这里验证已安装应用、系统服务、Codex CLI 和配对手机之间的审批与恢复。测试通过临时 Codex 配置调用应用内的 `--system mcp`，不会调用模型、生成手机签名、安装服务、修改策略或请求管理员密码。网络写入只通过现有系统服务，操作范围由管理员预先确定。macOS 对系统扩展、VPN 和隐私的授权仍按系统要求办理。

## 先核对安装和测试条件

1. 使用 macOS 14 或更新版本、稳定版 Rust、Xcode 及 Codex CLI。自动化使用 Codex 0.177.3。请在对应应用版本的可信源码根目录操作。验证包内为 DevKey/source。请同时更新 Mac 应用、辅助程序、系统服务和测试源码。验收需要 `mac_current_task`、`revokedByPhone` 和能明确拒绝旧轮次的 `check-network-recovery --round`。
2. 按[发行检查](release.md)和[系统安装](install.md#系统模式的准入条件)完成签名、公证、装订和安装。应用固定在 /Applications/DevKey.app，应用及包内文件均应归 root 所有，管理员应先检查所有者、写权限和访问控制列表。系统服务目录为 /Library/DevKey。预览包缺少系统服务，无法通过检查。
3. 用[已签名的 iPhone 真机应用](apple.md#iphone-真机)配对**系统模式**的 Mac ID 和公钥。按[加密桥说明](bridge.md)将测试域名的 HTTPS POST /devkey/v2 转发至 Mac 回环端口 8792。若已在桌面启用服务，勿再手动启动。确认手机刷新正常，结束其他任务。远程验收另需在手机使用蜂窝网络时复测。
4. 用管理员批准的普通用户在 Mac 本机交互终端执行下列命令。将 Team ID 占位值换成你从开发者账户核实的十位标识。不要使用 sudo，也无需把私钥、密码或配对码传给脚本。

```sh
export DEVKEY_CONFIG_SHA256='替换为已审查的 config.json 摘要'
export DEVKEY_NETWORK_SHA256='替换为已审查的 network.json 摘要'
export DEVKEY_BUNDLE_SHA256='替换为独立核实的正式应用 bundle-sha256'
export DEVKEY_APPLE_TEAM_ID='A1B2C3D4E5'
helper='/Applications/DevKey.app/Contents/Helpers/devkey'
cargo run --locked --manifest-path xtask/Cargo.toml -- mac-installed-check
```

先确认[已安装应用的内容及权限](release.md#5-核对已安装的正式版)核对成功，且输出 `reviewed-digest matched`，再运行其余命令。验收脚本也会在开始时调用同一检查。

```sh
codex --version
"$helper" --system codex-config --reviewed "$DEVKEY_CONFIG_SHA256" "$DEVKEY_NETWORK_SHA256"
"$helper" --system status
"$helper" --system check-network
```

核对 Mac ID、项目、用户与手机指纹。对照[安装前的权限清单](install.md#安装前核对系统权限)，按[只读检查](codex.md#只读检查)逐项比对 list_capabilities 的操作、目标、实际影响和审批上限。发现漏项、多余权限或目标不符时先停下核查。grants 为空、pendingNetwork 为 null，preview、stopped、phoneRevoked、recoveryRequired 均应在各自报告中为 false。记录目标初始设置和本地恢复步骤。只选 checks 内 readiness 为 ready 的目标。检查配置符合[初始条件](network.md)，并单独确认本机解析器、代理或 VPN 的可信性和可用性。

验收脚本在本机确认之前读取系统服务的[配置摘要](codex.md#绑定本机授权服务)，并调用已安装的辅助程序[核对服务实际加载的策略](install.md#用已审查的摘要生成配置)。两份配置必须完全一致才会创建临时 Codex 配置。提交申请前核对 bindingChecked、系统模式、项目和停止标志。出现不匹配时请停止并核实安装版本、配对和策略。

## 选定一个已登记目标

对照 check-network 输出的 target 对象，用下面格式填写 DEVKEY_SYSTEM_TARGET。服务名、端口和 UUID 需要完全匹配。命令只传递期望值，不能注册或修改服务上的目标。

| 已登记的目标 | 期望值示例 | 执行和恢复时应观察到的设置 |
| --- | --- | --- |
| socks，Wi-Fi，端口 1080 | `network.socks:system\|Wi-Fi\|127.0.0.1:1080\|300s` | 预置的无认证本机 SOCKS 从关闭到开启，再关闭，地址和端口不变 |
| http，Wi-Fi，端口 8080 | `network.http:system\|Wi-Fi\|127.0.0.1:8080\|300s` | 只切换网页代理 (HTTP)，安全网页代理及 SOCKS 保持原状 |
| https，Wi-Fi，端口 8080 | `network.https:system\|Wi-Fi\|127.0.0.1:8080\|300s` | 只切换安全网页代理 (HTTPS)，网页代理及 SOCKS 保持原状 |
| dns，Wi-Fi | `network.dns:system\|Wi-Fi\|127.0.0.1\|300s` | 从自动 DNS 到 127.0.0.1，再恢复自动 DNS |
| vpn，已有 scutil 配置 | `network.vpn:system\|00000000-0000-4000-8000-000000000001\|300s` | 从 Disconnected 到 Connected，再回到 Disconnected。请替换示例 UUID |

例如，只有第一项完全匹配时才能使用以下值。单引号要保留，避免终端解释竖线。

```sh
export DEVKEY_SYSTEM_TARGET='network.socks:system|Wi-Fi|127.0.0.1:1080|300s'
```

## 先做只读预检

在上文的普通用户终端设置好应用、配置、网络策略的三个摘要、团队及目标后，执行下面一条命令。此检查无需选择 DEVKEY_SYSTEM_END，不启动 Codex，不创建申请，不发送手机决定，也不请求网络变更。仍需已在运行的正式系统服务。若服务有到期任务，它自己的安全恢复机制仍会正常运行。

```sh
cargo test --locked --manifest-path devkey/Cargo.toml --test system installed_network_preflight -- --ignored --exact --nocapture
```

- 预检与实机验收都会要求提供 DEVKEY_BUNDLE_SHA256，核对签名、公证、安装权限以及 `reviewed-digest matched`。单独运行 mac-installed-check 时可以省略该值，但省略后无法通过这里的预检。服务必须提供与已审查配置和网络策略一致的绑定。网络目标必须在该操作下唯一登记且 ready。
- 预检在普通用户身份下核查系统设置、授权状态、恢复记录和服务报告，重复观察两次。成功应看到 `installed_network_preflight ... ok`、通过数为 1，以及一条 `installed-network-preflight-v1` JSON。检查 operation 与目标相符、reviewedBundle、reviewedPolicy 和 baselineConfirmed 均为 true，approvalRequested 和 networkChangeRequested 均为 false。此报告不能作为 25 项实机验收中的通过记录。
- HTTP、HTTPS 和 SOCKS 目标还要求 otherProxySettingsChecked 为 true。除所选代理的开关、地址、端口和认证外，程序通过固定的 networksetup 只读命令核对同一服务的**另外两个代理、例外列表、自动代理配置和自动发现**。五项输出只在内存中计算摘要并比较，不在结果中记录地址、PAC URL、例外域名或摘要。DNS 和 VPN 场景不读取这些代理设置，此字段为 false。
- 正式测试在本机确认前建立独立基线，在发起申请前、审批后、实际启用时、轮次之间和最终恢复时按本轮经过的阶段重新比对。读取失败、返回格式不支持或其他设置发生变动都会中止验收。已经核实归属的任务会尝试结束，程序不会改写其他代理或自动覆盖外部配置。请在本机核实所有开关及恢复结果，并排查是否有其他网络工具在同时改动。只读预检通过不会为后续操作保留任何权限。

## 记录实机结果

先将[25 项真机验收表](network-results.csv)复制到仓库以外的私有目录。每个版本、每组设备和每个网络环境分别保留一份。表中所有场景初始均为「未验收」。不要导入 CI 预览结果，也不要上传含设备信息的副本。变更真实系统设置前，请确保对应网络目标已经满足上面的条件。

每次只运行一项，对照 operation、end 和预期阶段核实终端末尾的 JSON。仅当脚本通过、手机决定符合预期且已在本机独立确认恢复后才填「通过」。有差异时填「未通过」，保留必要的脱敏证据并按[故障说明](#失败或断线时)处理。未运行、因环境不符而跳过或缺少证据时保持「未验收」。记录本地证据编号即可，不要粘贴完整申请、真实网络标识或凭据。

验收程序在每次启用前[核对步骤和剩余次数](codex.md#按步骤核对执行次数)，在执行后比对回执。发现编号不符、已存在回执或剩余次数不符会停止当前测试并尝试清理。仅在普通用户预览服务做[故意重复提交测试](paired.md#真机检查步骤重复提交)。

## 分轮操作

每轮先核对终端的 Mac、用户、项目、目标和场景。确认后才启动 Codex。iPhone 上点「刷新申请」，核对「修改 Mac 网络」、Mac ID、用户、项目、核对码、完整申请编号、目标和本次理由。只在全部匹配时按本轮要求操作。申请在 120 秒后失效。任何不符请拒绝并停止本轮。

**第一轮，拒绝。** 在 Mac 输入 `DENY`，在手机点拒绝。测试应收到 denied，跳过执行并核对初始状态。误点批准也不应调用 mac_perform，本轮按失败处理。

```sh
DEVKEY_SYSTEM_END=deny cargo test --locked --manifest-path devkey/Cargo.toml --test system paired_system_network -- --ignored --exact --nocapture
```

**第二轮，正常结束。** 在 Mac 输入 `APPLY`，核对手机上的新申请并批准一次。测试在确认变更后立即用完整申请编号调用 mac_finish，核对结束回执中的模式、申请编号、执行编号、审计结果和本次恢复标记，再独立核验实际设置与服务状态。

```sh
DEVKEY_SYSTEM_END=finish cargo test --locked --manifest-path devkey/Cargo.toml --test system paired_system_network -- --ignored --exact --nocapture
```

**第三轮，手机撤销。** 在 Mac 输入 `APPLY`，批准一次。等终端提示已确认系统变更，再在手机刷新，找到同一申请的「网络测试中」，在 60 秒内撤销。超时、休眠、服务停止或其他原因导致的授权失效均不能算作手机撤销。

```sh
DEVKEY_SYSTEM_END=revoke cargo test --locked --manifest-path devkey/Cargo.toml --test system paired_system_network -- --ignored --exact --nocapture
```

每个场景结束均重新查看系统设置、status 和 check-network。确认恢复后才开始新场景。对 DNS、HTTP、HTTPS、SOCKS 和 VPN 分别执行以上三种基础场景，共十五项。不能满足初始条件时将对应项记录为未验收，不要为了通过检查去覆盖已有网络配置。

代理测试还需在本机逐项人工核对。测试前记录三个开关的原值。核对手机的代理类型与端口。执行期间仅指定的开关应开启，结束后检查全部开关、服务器、端口、认证设置和例外列表与原值一致。拒绝时所有设置都应保持原状。即使 HTTP 和 HTTPS 端口相同也要分开检查。自动化按阶段读取同一网络服务的设置，无法发现两次采样之间短暂出现又消失的变化，也不检查其他服务或实际流量。

## 多轮启用与轮次间撤销

每个目标先完成以上基础验收。请将配对的两端、运行测试的源码和项目中的 Codex 指引一同升级。要测试的目标必须和 DEVKEY_SYSTEM_TARGET 完全一致。使用与上文相同的终端。新场景不会安装或启动系统服务。只有明确选择本节的命令并在本机确认后，测试才会申请多轮签名。

**第四种场景，在同一目标上完成三轮。** 在 Mac 输入 `APPLY-3`，手机核对“同一目标连续启用和恢复 3 轮”后选择「同一目标 · 5 分钟内最多 3 轮」。从批准起共用 300 秒。程序会连续启用并恢复目标三次，轮次之间不等待手动确认。只在这种切换不会中断其他工作时使用。若选择单次，测试会结束且不执行。最后一轮通过 mac_finish 恢复，覆盖结束任务时的自动清理。

```sh
DEVKEY_SYSTEM_END=rounds cargo test --locked --manifest-path devkey/Cargo.toml --test system paired_system_network -- --ignored --exact --nocapture
```

**第五种场景，恢复后撤销剩余两次。** 在 Mac 输入 `APPLY-1-REVOKE`，核对申请中的“只执行第一轮，恢复后请在手机撤销剩余次数”，手机选择同一项多轮批准。程序只启用一次。等终端提示第一轮已恢复后刷新手机，核对同一编号和剩余两次，60 秒内点「撤销现有授权」。测试须读到 revokedByPhone 为 true、剩余次数为零，再结束任务。不会为验证拒绝再次尝试真实启用。若只发生过期、失联或睡眠，本项不通过。

```sh
DEVKEY_SYSTEM_END=between-revoke cargo test --locked --manifest-path devkey/Cargo.toml --test system paired_system_network -- --ignored --exact --nocapture
```

每个网络目标两项，共十项，加上基础验收共 25 项。每次启用都要核对本轮调用编号和累计回执，系统服务的授权必须与 Codex 看到的完整授权一致。轮次间恢复时要求 [lastRoundRestore](network.md#核对轮次间的恢复) 与原回复完全相同，id 和 callId 正确、preview 为 false、baselineConfirmed 为 true。另用本机系统工具独立核对系统设置回到初始状态，恢复文件已移除，剩余次数扣减正确，原授权及截止时间不变。核验失败后测试会尝试结束任务并复查恢复。此流程不会检查具体网络流量，若需要手动验证请另做单次受控测试。

## 失败或断线时

已安装的正式版可在系统模式下[从 Mac 概览核对](network.md#在-mac-概览核对)，预览界面的模拟结果不能用于系统验收。仍有原申请编号与最新核对码时，也可用普通用户[核对该申请的恢复记录及当前设置](network.md#断线后按申请核对恢复)，务必使用 --system。若已记录本轮 roundCheck，可[指定轮次核对恢复](network.md#指定轮次核对恢复)。请在隔离设备上核对最后一轮匹配、前一轮或其他操作名被拒绝，确认结果中的 preview 为 false。即使查到恢复成功，仍要独立复核，并保持意外中断的验收项为未通过。

若服务曾重启，按[重启后核对网络恢复](network.md#重启后核对网络恢复)查看本机提示。先确认 preview 为 false。记录启动时是否更改设置和审计是否完整，再独立核对当前设置。旧任务不能继续，意外中断的实机场景不得记为通过。

- 在 Mac 检查系统设置和 `"$helper" --system status`。手机可达时撤销原申请。如仍未恢复或状态不确定，在 Mac 点击紧急停止，或运行 `"$helper" --system stop`。这会停止该服务的所有授权。请同时核对[停止命令的退出码和保存状态](install.md#从命令行确认停止)。
- 测试在核实申请归属后，即使执行回执异常、检查失败或等待超时也会尝试[按编号结束任务](codex.md#按编号结束任务)，并独立检查恢复状态。若申请本身无法核实，测试不会发送空参数结束命令，必须在 Mac 复核。进程被强制终止、服务失联或设备休眠时无法保证执行这一步。不要依赖手机连接或 300 秒时限来保证恢复。
- 若本机显示「仅核验」或 `recoveryVerifyOnly` 为 true，请保留当前服务，先按[仅核验时如何处理](network.md#仅核验时如何处理)核对目标和磁盘状态。重试停止不会替你关闭后来启用的设置。
- 如有残留，按[恢复说明](network.md#恢复与限制)人工核对并恢复到记录的初始设置。保留 pending-network.json。确认恢复、检查失败原因后再重新启用服务。普通用户无法读取相关系统设置时应中止验收，勿提权运行测试或放宽策略文件权限。

## 额外验证手动关闭后再次启用

这项测试在前面的 25 项之外单独记录。仅使用隔离设备和登记过的测试代理，确保恢复通道不依赖该代理。使用本人控制的 Codex 会话、正式系统服务和一次性批准。不要在生产网络上演练。

1. 人工核对开关初始为关闭。用 Codex 申请并启用已登记的 HTTPS 代理，用原连接 mac_current_task 确认本轮生效。暂停其他操作，保留连接。
2. 在系统设置关闭该代理。在原连接再次查询 mac_current_task。确认 networkConfirmed 为 false、没有 roundCheck、剩余次数为 0。若未确认该次关闭，停止演练，不要重新打开代理。
3. 由本人在系统设置重新启用相同代理，不改主机或端口。用原申请编号结束任务。此时应报告未能恢复。立即独立确认开关仍开着，本机 status 应显示 recoveryRequired、recoveryVerifyOnly 和 recoveryVerifyRecorded 均为 true。任何字段不符都按[恢复与限制](network.md#恢复与限制)处理，不要重启或继续测试。
4. 确认无其他使用者，由本人关闭代理。按[仅核验时如何处理](network.md#仅核验时如何处理)停止并核验，核对开关仍关闭且已无待恢复项。单独记录系统版本、操作次序、实际开关和核验结果，不记录申请编号或配对数据。

## 判断结果

每项需同时看到 `paired_system_network ... ok`、实际通过数为 1 和一条 `installed-network-v1` 结果。核对 operation 和 end 与选定场景相符、preview 为 false、reviewedBundle 为 true。代理目标还须 otherProxySettingsChecked 为 true。observations 必须以 Baseline 开始、以 Restored 结束。下表给出中间阶段和 `recovery` 内四项核验值。

| end | 中间核验阶段 | attempts | staleRoundsRejected | roundMatched | confirmed |
| --- | --- | --- | --- | --- | --- |
| Deny | 无 | 0 | 0 | false | false |
| Finish、Revoke | Approved、Applied | 1 | 0 | true | true |
| Rounds | Approved、RoundApplied(1)、RoundRestored(1)、RoundApplied(2)、RoundRestored(2)、RoundApplied(3) | 3 | 2 | true | true |
| BetweenRevoke | Approved、RoundApplied(1)、RoundRestored(1) | 1 | 0 | true | true |

在原连接关闭前，验收程序通过 get_status 核对结束回执。已启用的任务还要[复查最后一轮](codex.md#结束后复查最后一轮网络恢复)，三轮场景要求前两个编号查询均被拒绝。拒绝申请时只查拒绝回执。任何一项失败都不能通过验收。

程序在每次确认启用后暂存不同的 roundCheck。轮次之间不应再有启用编号。Codex 结束后，程序用已检查的应用内辅助程序，以普通用户身份向系统服务[核对最后一轮的恢复](network.md#指定轮次核对恢复)。三轮场景还要求服务先明确拒绝前两个编号，再确认最后一轮。拒绝申请时没有任何启用，须查到 denied、零次尝试和 noRecord，且独立检查显示设置未变。此时两个 false 符合预期。

核对参数可能短暂出现在本机进程列表中，结果摘要不含申请编号、核对码和轮次编号。无响应、命令异常、报告内容不符或遗漏旧轮次检查均不能通过。请按[失败或断线时](#失败或断线时)核查，勿自动重新申请或执行。

记录源码版本、应用摘要、设备及系统版本、Codex 版本、网络类型、手机操作与恢复后的人工检查结果。只保存必要的脱敏信息。原始终端输出含本机和申请标识，请勿公开上传。

测试会用 [mac_current_task](codex.md) 重新查询当前设置和原始回执，核对 networkConfirmed 与剩余时间。还会对照 Codex 回执、系统服务中同一会话的授权、恢复文件的存在与权限，以及普通用户进程读到的 macOS 设置。它复用服务的目标解析规则，另行比对相同网络服务的其他代理设置。恢复记录只核查文件元数据，不读取管理员的恢复文件内容和审计日志。只在服务校验了针对该申请的手机撤销签名时，revokedByPhone 才为 true。

这些结果只覆盖设置变更及恢复。流量是否实际经过代理、DNS 解析结果、VPN 路由、Face ID 和公网连通性、睡眠与崩溃恢复、升级卸载、真实 Codex 开发任务仍需分项验收。常规 CI 使用模拟网络和临时签名密钥，跳过本页的实机操作。
