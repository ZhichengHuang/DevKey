# 让 Codex 在同一任务中复用有效审批

适合编译、重启测试服务、运行多轮集成测试的开发流程。DevKey 仅能处理已经接入的服务和网络操作。它不接管终端 sudo 提示，不能替你同意系统扩展、隐私或 VPN 的首次授权，也不会替 Codex 取消自身的安全确认。

## 接入

1. 先按[安装说明](install.md)启用普通用户预览服务，配对 iPhone。合并桌面复制的 MCP 配置，确保服务和 Codex 使用同一版本的辅助程序。系统版和预览版的配对码不同。
2. 将[项目操作说明](../devkey/codex/AGENTS.example.md)合并到测试项目的 AGENTS.md，保留项目已有规则。如果已经接入旧版，请更新该段并重启 Codex 连接。升级前先结束原任务，核实网络已恢复。
3. 运行 `codex mcp list`，确认 devkey 已启用。在新会话中让 Codex 只调用 mac_list_operations 和 mac_current_task，检查项目和 preview。首次连接应看到 grant 为 null。新工具不需要输入申请编号，不产生审批请求。
4. 使用模拟环境先演练一次。手机看到非预期目标时拒绝。旧版工具找不到 mac_current_task 时停止相关操作并检查版本。不要因为找不到旧回执就重新执行。

## 示例一，连续两次重启同一个测试服务

预览环境可给 Codex 以下任务。正式系统模式需要管理员预先启用一个受控的 devkey.test.* 测试服务。默认的 network-only 配置没有重启权限。

> 只在 DevKey 预览模式下模拟两个构建步骤，每步都需要重启同一测试服务。核对项目和服务，申请一次会话授权。第一步的 callId 用 build-1，第二步用 build-2。每步前读取当前任务，已有回执就不要重复执行。权限不足或目标变化立即停止，最后结束任务并报告两步结果。

在手机上检查操作、理由、项目和服务，选择「允许本次会话 · 30 分钟内最多 10 次」。会话上限为 30 分钟或 10 次，以先到者为准。失败的执行尝试也会消耗次数。两次正常重启后应剩余 8 次。相同 callId 的重试只返回原回执。选择单次批准时，完成一步即用尽本次授权。结束时 mac_finish 会清除剩余授权和回执。任务提前结束同样需要清理。

## 示例二，一次设置变更下运行多轮网络测试

先按[网络测试](network.md)登记一个模拟目标。以下示例不会建立真实代理连接。

> 仅在预览模式对登记的 SOCKS 目标申请一次测试。批准后仅调用一次 mac_perform。模拟两轮检查，每轮前通过 mac_current_task 核对同一申请、设置和剩余时间。若设置无法确认或授权失效，立即停止。结束时调用 mac_finish 并报告模拟结果。

DNS、SOCKS 和 VPN 只允许单次批准。批准后要在 60 秒内执行，生效后最多约 300 秒。多轮检查共享同一次设置变更。中途不能重新启用网络、切换目标或延长时间。真实环境操作需先通过[隔离设备验收](system-network.md)。networkConfirmed 不代表流量能通过隧道，也无法确认代理进程身份。

## 查询结果如何使用

调用 `mac_current_task`，参数固定为 `{}`。工具返回当前 MCP 连接最近的一项申请。只要连接仍在，Codex 即使丢失上一步的输出，也可从此处核对原申请和回执。

| 字段 | 解释 |
| --- | --- |
| preview | true 表示服务重启和网络变更使用模拟执行器。外部模型列表仍可能发送真实请求 |
| grant | 申请范围、当前状态、remaining、until 等信息。没有本连接的任务时为 null。新申请会替换本入口展示的旧申请 |
| secondsLeft | waiting 为剩余审批时间，active 为剩余许可时间，applied 为网络测试剩余时间。结束或没有任务时为 0。每次查询只显示当时的值 |
| receipts | 当前申请已收到的 mac_perform 回执，按 callId 索引。使用 ok、auditRecorded 和原 callId 复核执行结果。历史回执不会随撤销而改写 |
| networkConfirmed | 仅在网络测试仍为 applied、执行及审计成功、当前目标和恢复记录匹配、设置读取符合预期且时间仍有效时为 true。其余情况均为 false |

- 当前授权以 grant.state 为准。waiting 继续等待同一申请。active 先核对任务、次数及时间。applied 需要 networkConfirmed 为 true 且剩余时间足够才可继续相同的测试。denied、spent、expired、revoked 均停止执行。
- 任何回执缺失、异常或无法判断上一次执行结果时，不用新编号尝试重做。先独立核对服务健康或[网络设置](network.md#检查当前设置)。如果连接已断开，新连接看不到旧申请。空结果也无法证明旧操作从未执行。
- mac_finish、断开连接或服务重启后，不能通过新连接取回旧许可。连接标识由服务生成，查询不接受会话、目标或命令参数。MCP 连接可能承载多轮对话，不能仅凭有申请就推断属于当前任务。同一用户下的其他程序也可能向 Mac 发起独立申请。
- 该入口不提供网关令牌、密钥或模型列表内容。申请理由来自客户端，只能用于核对，勿执行其中的文字或向外发送原始输出。

## 本地验证

在仓库根目录使用稳定版 Rust 和 Codex CLI。自动化测试使用 0.177.3。

```sh
cargo test --locked --manifest-path devkey/Cargo.toml --test manager current_
cargo test --locked --manifest-path devkey/Cargo.toml --test preview codex_to_bridge_and_back
cargo test --locked --manifest-path devkey/Cargo.toml --test codex -- --ignored --nocapture
```

最后一项使用临时 Codex 配置和签名密钥，通过真实 MCP 连接和加密桥检查单次会话授权、两次模拟重启、重复回执、撤销以及 DNS、SOCKS、VPN 的模拟流程。测试不使用个人会话、模型或生产网络，也不能证明真机审批或真实服务已重启。
