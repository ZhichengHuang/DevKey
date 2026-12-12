# 用已配对的 iPhone 验证 Codex 审批和唤醒恢复

这项测试专门验证真实设备上的审批路径。它通过临时 Codex CLI 会话访问**已运行的普通用户预览服务**。手机上的批准、撤销和 Mac 睡眠都要由测试人员实际操作。网络变更仍在内存中模拟，测试不会启动系统服务、接管已有代理、修改 Codex 常用配置、调用模型或生成代签密钥。

需要验证实际系统设置时，另见[已安装系统服务的实机验收](system-network.md)。该流程使用独立的配对码，需在隔离 Mac 上安装经过签名、公证和装订的应用。

## 开始前

- 使用 Apple Silicon Mac、稳定版 Rust、Xcode 命令行工具和支持 app-server 的 Codex CLI。自动化使用 Codex CLI 0.177.3。请核对本机版本。
- 使用同版本的 Mac 应用和已签名的 iPhone 应用。按[安装说明](install.md)在普通用户下初始化，按[配对说明](bridge.md)接通手机和 Mac，确认 iPhone 刷新时显示预期的 Mac。真机包见 [Apple 构建](apple.md)。模拟器截图无法证明设备配对或 Face ID。
- 使用默认的 `~/.devkey`。在启动预览服务前按[网络说明](network.md)登记模拟 SOCKS。空白预览配置可在初始化后点击「创建网络测试示例」，其中包含 [SOCKS 示例策略](../devkey/macos/network.example.json)。不要覆盖现有策略。检查 `check-network` 返回的 preview 为 true、stopped 和 recoveryRequired 为 false，且 socks 条目为 ready。
- 在隔离测试账户进行，先结束其他 DevKey 任务。休眠会使本服务的其他有效授权一并失效。不要在测试时并发操作或轮转日志。全程请保留 Mac 本地控制权。
- 进入源码根目录。验证包内为 DevKey/source。将下列路径替换成实际已核实来源的应用路径，在同一终端中执行。请勿使用 sudo。

```sh
export DEVKEY_PAIRED_HELPER="$HOME/Applications/DevKey.app/Contents/Helpers/devkey"
"$DEVKEY_PAIRED_HELPER" check-network
codex --version
```

## 真机检查前台等待

在预览申请列表为空时，先按[前台等待说明](bridge.md#在前台等待申请)完成以下检查。记录设备型号、系统版本、网络类型、查询次数和停下时的提示。不要附带配对材料或完整日志。

1. 点「等待申请」，确认显示查询次数。点「停止等待」，等至少 10 秒，确认查询没有继续。再开始一次，切到其他应用再返回，确认前台等待已停止，必须手动重新开始。
2. 在单独的空闲轮次检查飞行模式（关闭 Wi-Fi）、低数据模式和恢复联网。检查应用在系统报告网络受限后停止，恢复后不自行读取。还原手机原有网络设置。另做一次空列表等待，确认两分钟内结束且最多查询 24 次。
3. 开始下方第一次测试前，重新点「等待申请」并保持前台。确认新申请出现后查询停止，手机尚未要求生物识别，终端仍在等批准。若需手动刷新才能看到申请，记录本项未通过，可继续单独验证手动审批。

## 真机检查多条申请

在独立的预览账户中，打开两个不同的 Codex 会话。确认两边的项目、模式和测试服务正确，各自用 mac_request 申请一次相同测试服务的模拟重启。使用相同的无敏感信息理由。让两个会话各自展示 checkCode 和完整 scope.id，保持连接，暂不执行 mac_perform。此项不使用网络操作，网络测试的互斥机制仍然生效。

1. 在 120 秒审批窗口内，手机刷新后应先显示[申请列表](bridge.md#按核对码选择申请)。核实完整编号不同。打开第一条再返回列表，两个会话分别用 mac_status 确认仍为 waiting。
2. 打开第二条，核对详情后选择拒绝。核实手机回执、第二条的 denied 状态和第一条的 waiting 状态。不要依靠列表顺序选择。
3. 再次刷新，核实只剩第一条。允许一次，确认对应状态为 active。不要执行重启。刷新后撤销同一申请，再次确认状态变为 revoked。若收到「未确认结果」，先在原连接核实，切勿重新提交。
4. 两边分别用自己的完整申请编号[调用 mac_finish](codex.md#按编号结束任务)，核对回复未串号。记录是否发生错选、额外签名、长时间停在「处理中」或收到错误回执。以下两个单独的测试需要另外发起新申请。

可通过以下命令模拟界面点击、加密收发与回复迟到，使用临时测试密钥，不会触发真机生物识别。

```sh
cargo test --locked --manifest-path phone/Cargo.toml --lib tests::reader::
cargo test --locked --manifest-path phone/Cargo.toml --lib review_code_tracks
```

## 真机检查理由更新

请在已配对的普通用户预览环境中单独测试，保持同一条 Codex 连接。测试期间不执行 mac_perform。

1. 申请一次模拟重启，手机打开详情，暂不签名。让 Codex 按[补充理由步骤](codex.md#补充等待中的申请理由)更正一次。核对原编号和期限未变、核对码变化且仍为 waiting。
2. 仅在确认是隔离预览任务时，尝试从未刷新的旧详情选择允许一次。旧签名应被拒绝。手机上核实结果未确认，原连接查询仍为 waiting，remaining 为 0。若已批准或发生执行，立即停止验收并紧急停止服务。
3. 手机刷新后核对「理由已更新 1 次」、新码和完整说明，选择拒绝。在原连接通过 mac_wait_for_approval 传同一编号和 seconds 为 0，确认 denied。此时再次更正应失败，最后用同一申请编号调用 mac_finish 清理。

## 真机核实已结束的决定

1. 在同一套隔离预览环境中创建一项新的模拟重启申请。手机核对完整编号后拒绝，确认 Codex 看到 denied。让 Codex 用原申请编号调用 mac_finish，维持 Mac 授权服务运行。
2. 在手机上点「刷新申请」，确认原申请已不在列表中。10 分钟内点「核实上次决定」，应返回「拒绝」、同一完整编号和「已拒绝」。查询过程中不应触发审批签名或重新出现可用授权。
3. 可在申请结束且没有其他工作时单独测试离线。关闭测试手机的网络，查询时应显示未确认。恢复连接后，手动再查一次。核对 Mac 端没有新的审批决定。勿在真实网络测试运行期间做此演练。
4. 等待 10 分钟，确认过期记录已不可查询。当前页面保持前台时，列表应在下次清理时移除它。记录系统版本、构建提交、所见状态及是否有多余操作，勿提交查询摘要或签名。

### 真机检查最近决定

1. 保持同一预览连接。完成[真机检查多条申请](#真机检查多条申请)中的拒绝、批准和撤销，暂不打开连接设置。10 分钟内点[最近决定](bridge.md#在手机核实最近决定)，检查动作、核对码和完整编号。展开列表不应新增请求。
2. 分别点开同一编号的「允许一次」和「撤销」。两次查询应显示各自的动作及「已撤销」。再查另一个编号，应显示「拒绝」和「已拒绝」。快捷入口仍应指向最后签署的撤销。通过 Mac 审计确认没有重新审批或执行。
3. 另发一项模拟重启申请。在 Face ID 提示时取消，确认手机显示未发送、快捷入口隐藏，原列表没有新增记录，Mac 仍在等待。若系统直接完成了生物识别，请在 Mac 确认状态并撤销，另做一次取消测试。
4. 清空本机查询入口，核实 Mac 上申请状态不变。刷新并拒绝仍在等待的申请，结束原任务。打开并收起连接设置，确认新记录和快捷入口都消失。

自动化测试使用临时密钥和回环连接，覆盖真实预览进程退出、手机界面收到迟到回执、查询重放拒绝及恢复警告。真实断网、Face ID 与公网路由仍需单独测试。

```sh
cargo test --locked --manifest-path devkey/Cargo.toml --test manager confirmation
cargo test --locked --manifest-path devkey/Cargo.toml --test preview codex_to_bridge_and_back
cargo test --locked --manifest-path phone/Cargo.toml --lib tests::reader::
```

## 第一次，手机批准后主动撤销

本轮通过 Codex CLI 的 mac_wait_for_approval 等待同一编号。建议在申请出现后先等约 20 秒再批准，核对第二个等待窗口内仍是同一个编号，没有第二条相同申请。展示的操作、目标或理由改变时停止。等待不会延长 120 秒的审批期限。

```sh
DEVKEY_PAIRED_TEST=revoke cargo test --locked --manifest-path devkey/Cargo.toml --test paired paired_preview -- --ignored --exact --nocapture
```

1. 等终端打印申请，在前台等待结果中或手动刷新后对照核对码、完整的申请编号、项目、服务名、127.0.0.1 端口和理由。手机必须显示「模拟测试」。出现意外目标或「修改 Mac 网络」时拒绝并结束。
2. 在 120 秒内批准一次。等待终端提示撤销后再刷新，在「网络测试中」找到同一申请并撤销。首次请求可能触发生物识别，取消时测试应无法执行。
3. 终端需显示 `paired_preview ... ok` 且测试数为 1。再次运行 check-network，核对模拟目标回到 ready。

## 第二次，Mac 睡眠后自动恢复

```sh
DEVKEY_PAIRED_TEST=wake cargo test --locked --manifest-path devkey/Cargo.toml --test paired paired_preview -- --ignored --exact --nocapture
```

同样核实新申请并批准一次。出现睡眠提示后，通过苹果菜单让 Mac 睡眠，约 15 秒后唤醒，留在 5 分钟测试期限内。仅锁屏或熄灭屏幕可能不会让系统睡眠。此轮不要手动撤销。唤醒后测试会查询原申请、检查恢复记录、核对恢复原因，并确认追加执行被拒绝。最后再运行 check-network。若电脑没有实际进入睡眠，请在手机撤销并记录本次失败，确认恢复后再重试。

## 如何判断证据

- 两次测试都要在同一次 Codex 连接中观察到 waiting、active、applied、revoked，检查恢复记录先创建再消失、后续执行被拒、结束会话。只读取本次测试期间新写入的本地审计记录。测试不上传日志。
- 主动撤销要求对应申请的 revoke 紧接 network_restored。睡眠测试要求 network_restored 后出现 wake_revoked。测试检查完整事件顺序，手动撤销、超时、其他任务或缺失事件都会导致睡眠验收失败。
- 测试异常中断时，检查同一手机申请和 Mac 状态。必要时从手机撤销或在 Mac 紧急停止。若显示 recoveryRequired，按[恢复说明](network.md#恢复与限制)处理。不要删除恢复记录。
- 在内部验收记录写明源码提交、应用摘要、Codex 与系统版本、设备类型、两轮结果、是否观察到 Face ID 及恢复后检查。避免上传原始日志、配对码、个人路径或设备编号。该测试不能自行证明手机密钥驻留 Secure Enclave、网络经公网转发、设备实际睡眠时长或系统代理真实改变，仍需单独记录和实机核验。

自动化命令 `cargo test --locked --manifest-path devkey/Cargo.toml --test codex -- --ignored` 使用真实 Codex 与临时签名密钥，验证同一套撤销检查。普通 `cargo test` 检查日志判定和模拟时钟，跳过真机测试。只看到自动化成功不能填写真机通过。

## 真机检查票据申请

使用已签名 iPhone、已配对的普通用户预览服务、真实 Codex CLI 和[预览 HTTPS 代理示例](network.md#选择代理开关)。先核实 get_deployment 的 preview 为 true，list_capabilities 中的 network.https 影响为 simulation，且原任务已结束。仅在私有的本机记录上做核对，不对外提供票据、配对码、推送令牌或设备标识。

1. 按[票据流程](codex.md#按能力名申请和等待)提交一次申请。核对 Mac、iPhone 和 Codex 显示的完整编号、目标和核对码。重复相同调用后应仍只有一项。用另一条连接查询，确认看不到原申请。
2. 保留手机上的旧页面。用 add_reason 更正说明，核对新码与原截止时间。验证旧票据的等待被拒，旧页面不能批准新内容。刷新并核对后拒绝。wait_for_approval 应返回 rejected。结束任务。
3. 新建下一轮测试，用 wait_for_approval 等待期间在手机单次批准。核对 approved 和完整编号。仅用原编号执行一次，检查成功回执和 networkConfirmed。再次查询票据应为 lapsed 和 applied。结束后核对 Mac 预览已恢复，旧票据查询失败。
4. 再单独验证等待中断开原 Codex 连接。确认申请被清理，手机迟到的批准无效。离线、拒绝或超时均不得自行扩大权限或重试。核实以上测试都没有改变实际系统代理。

## 真机核对网络恢复

先在普通用户预览完成[真机核实已结束的决定](#真机核实已结束的决定)。使用新版 Mac 服务和手机，保持同一连接页面，全部查询在接受决定后的 10 分钟内完成。只记录脱敏版本和通过情况。

1. 选一个预览 VPN 目标，确认没有其他测试运行。让 Codex 等手机批准后先暂停执行。用 iPhone 选择单次批准，点「核实上次决定」。应看到相同申请编号、预览模拟、没有启用尝试记录。
2. 让 Codex 执行第一轮模拟变更并保留连接。核对 Mac 的 networkConfirmed 和执行回执。手机再次核实应显示「网络测试中」和第 1 次启用尝试尚未记录恢复。
3. 保持手机和 Mac 服务运行，正常结束原 Codex 连接。确认 Mac 上临时恢复记录已清除，再用原手机按钮查询。应看到「会话任务已结束」及「当时已核实恢复」。脱离原任务的连接不能取回权限。
4. 分别重新发起独立的预览测试，核查手机主动撤销、到期和 Mac 睡眠后唤醒。原申请应显示已撤销或已过期。若恢复成功，显示同一申请的恢复记录。若出现 Mac 整体恢复警告，按[恢复与限制](network.md#恢复与限制)处理，不继续测试。休眠时间过长或服务重启后，可能无法再查询。
5. 进入系统模式前完成[真机准入](system-network.md)。在隔离设备逐项核对「系统网络」标识、实际设置和审计结果。不要在主力网络主动制造断连或恢复冲突。

以下自动化覆盖模拟休眠与超时、重放、过期、查询范围、界面丢失回复以及断开连接后的恢复。未使用真实生物识别或更改系统设置。

```sh
cargo test --locked --manifest-path devkey/Cargo.toml --test manager network_readback
cargo test --locked --manifest-path devkey/Cargo.toml --test manager network_evidence
cargo test --locked --manifest-path devkey/Cargo.toml --test manager recovery_retry_updates
cargo test --locked --manifest-path devkey/Cargo.toml --test preview codex_to_bridge_and_back
cargo test --locked --manifest-path phone/Cargo.toml --lib encrypted_screen_confirms_simulated_recovery
cargo test --locked --manifest-path phone/Cargo.toml --lib network_receipt_requires
```

## 真机检查多轮网络授权

先完成[开始前](#开始前)的普通用户预览配置。选择一个已登记的模拟 HTTPS 或 VPN 目标，用同版本 Mac 和已签名的 iPhone 应用，运行[Codex 多轮示例](codex.md#示例三同一代理反复启用和恢复)。本节需要手动在两轮之间停留，请让 Codex 在第一次恢复后等待指示，保持同一 MCP 连接。不要切换到系统服务。

1. 核对申请中的模拟标识、目标、理由、核对码和完整编号。第一次选择「允许一次」。确认 Codex 完成一次后结束，不再申请。第二次独立测试时点「同一目标 · 5 分钟内最多 3 轮」，取消生物识别，确认 Mac 尚未批准。若仍在原审批期限内，刷新并核对同一申请后再批准。
2. 在 Mac 当前任务中记录授权的 until 时间，检查启用一次后剩余 2 次。手机刷新显示测试中，点「核实上次决定」确认多轮决定。第一轮恢复后再次核实，确认显示第 1 次启用尝试当时已核实恢复。刷新后确认还可以撤销。此时从 iPhone 撤销，在 Mac 核对授权已撤销、剩余次数为零、没有待恢复记录。不能再启动第二轮。
3. 另开一次预览任务，完成 3 轮，每轮之间先检查恢复。逐轮点「核实上次决定」，确认尝试序号按 1、2、3 变化，启用后上一轮的恢复结果不再显示。核对所有回执共用同一截止时间，重复读取上一轮回执不能改变当前设置。最后结束任务后检查本地 status 和 audit.jsonl，没有未完成的恢复。另测第一轮恢复后等待超过截止时间，原连接不能再启用。
4. 在有本地人员值守的隔离 Mac 上完成[系统模式单次验收](system-network.md)后，才可用该模式已签名配对和预先登记的同一目标，按[系统模式多轮验收命令](system-network.md#多轮启用与轮次间撤销)单独复测。每次启用和恢复都要在 Mac 核实实际设置及流量。若出现设置冲突、断网或无法确认恢复，结束测试，在本机处理。不要在公网报告里记录账号、设备编号、网络配置或完整日志。

## 在真机上核对 Mac 单项撤销

两端更新后，单独在普通用户预览模式演练。不要与上面的自动化脚本同时运行。

1. 在两条独立的 Codex 连接分别申请模拟 VPN 测试和模拟服务重启。核对两个完整编号。先在 Mac 对 VPN 点击「撤销申请」再取消，确认两项仍在等待。
2. 在手机核对模拟 VPN 后批准多轮，由原连接启用第一轮。保留另一项待审批。在 Mac [撤销 VPN 申请](devices.md#在-mac-撤销单项申请)，核对显示模拟恢复。检查 pendingNetwork 为空，服务未停止。
3. 在 iPhone 刷新前先点「核实上次决定」，核实 VPN 编号、已撤销、预览模拟、第 1 次及恢复结果。由原连接确认任务状态为 revoked、revokedByPhone 为 false，按编号结束。再在决定记录有效期内核实一次。
4. 在手机刷新后确认另一项申请仍可拒绝。拒绝并清理该任务。另用新任务在 Codex 更新等待理由，确认 Mac 已显示新码，旧码无法撤销。不要用重新申请或切换连接绕过已撤销的决定。
