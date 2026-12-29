# 用 Codex 申请一次本机网关校验

通过 `devkey_grants` 验证 Codex 申请、iPhone 核对、Mac 签发、网关验签和即时注销。此入口仅面向普通用户预览服务的测试池，无需服务商密钥。Codex 只接收会话票据和结果。整个校验留在本机授权服务内，不会调用外部模型、改动网络或赋予管理员权限。

## 接入

1. 在预览 Mac 上使用同一版本的 App 和辅助程序，配对已签名的新版 iPhone 应用。先按[测试网关配置](grants.md#本人设备联调)的前两步安装 gateway.json，再启动预览服务和手机桥。系统服务不加载测试网关。旧版手机无法批准本次校验。
2. 合并[可选配置](../devkey/codex/grant.example.toml)到个人 Codex 配置。按实际安装位置填写辅助程序的绝对路径。以下示例按本机 gateway.json 固定环境 demo、服务 openai 和受众主机 gateway.example.com。受众用于验签，校验时不会连接该域名。不要添加密钥、账号令牌或 `--system`。

```toml
[mcp_servers.devkey_grants]
command = "/Applications/DevKey.app/Contents/Helpers/devkey"
args = ["grant-mcp", "demo", "openai", "gateway.example.com"]
startup_timeout_sec = 10
tool_timeout_sec = 60
```

3. 重新连接 Codex，用 `codex mcp list` 核对服务名。只在 devkey_grants 上调用 get_deployment 和 get_status，参数均为空对象。核对 name、env、profile、audience、pool、paused、phoneRevoked 和 stopped。池应为 test，暂停、撤销和停止标记都应为 false。另核对 get_deployment 的 recoveryRequired 为 false、app 为 true、newEnvironments 为 localPairingRequired。app 只说明本地配对尚未撤销，remoteChecked 为 false。此连接没有网页审批或部署审批。若存在 grant，先核查任务归属。
4. 普通 Mac 权限服务 devkey、部署查询服务 devkey_deploy 和此处的 devkey_grants 各自运行。它们的工具和会话独立。同名工具要指定正确的服务，票据不能混用。关闭时先结束当前申请，移除 devkey_grants 配置并断开连接。若不再需要测试签发器，另按[停用步骤](grants.md#本人设备联调)处理 gateway.json。

等待工具同样支持[取消等待与断开连接](codex.md#取消等待与断开连接)。取消等待本身不会撤回已送达手机的申请，也不会触发签发、校验或续期。仍在原连接时用本服务的 get_status 核实。用户停止任务时，用最新票据调用 finish_grant 并再次查询。连接已关闭时请在 Mac 检查，切勿重新发起同一申请来判断之前的结果。

## 防止重复申请

升级前结束旧任务，更新预览服务和辅助程序后重新连接 Codex。原 TOML 可继续使用。单服务和多服务的 `request_grant` 现在都必须带 `requestGuard`。旧调用缺少该字段会失败。本机 Mac 权限和云端网关使用各自的标识，不能混用。

1. 本人要求新校验时，在原连接调用 `get_status({})`。仅当 grant 为空且服务可用时读取 requestGuard。该标识自生成起最多 120 秒有效，截止时间为 requestGuardDeadline（Unix 秒）。重复查询不会延长时间。
2. 在截止前把标识原样填入下文示例的占位符。它只能创建一项申请，不能授权或签发。提交成功后按新申请的 decisionDeadline 等待手机决定。不要转发标识或完整状态。
3. 回复不确定时只查原连接的状态。已有申请期间，相同标识、目标、声明和已提交理由只返回已有结果。结束、断开或休眠后旧标识无法发起另一项申请。即使查到新的标识也不要自动补发，等本人明确要求新的校验。

## 从多个测试服务中选一个

单服务仍可省略 profile。需要按任务选择时，用[多服务示例](../devkey/codex/grant-profiles.example.toml)替换原配置中的 args。请同时更新辅助程序和预览服务，结束原任务并重新连接。不要在同一个 TOML 文件中重复定义 devkey_grants。

```toml
args = ["grant-mcp", "demo", "--profiles", "openai,anthropic", "gateway.example.com"]
```

1. 列出 2 至 16 个不同的服务名，用英文逗号分隔，不加空格。所有服务必须已登记在同一份 gateway.json 中，使用同一个环境和受众。若列表中任一项未登记，服务拒绝整组。修改配置后需要新连接。
2. 调用 `get_deployment({})` 核对环境、受众和完整的 profiles。多服务时 profile 为 null，profileRequired 为 true。此时只允许明确指定一个 profile，不能默认取第一项。单服务时 profile 是固定值，profileRequired 为 false。
3. 用户选择 anthropic 后，调用 `request_grant({"requestGuard":"填入原连接的一次性标识","profile":"anthropic","why":"核验第二项服务的签发和注销"})`。手机只会收到这项校验。在 get_status 的 grant.profile 中核对已选服务。不要向 verify_grant 传服务名，签发和验签只用原批准目标。
4. 当前申请未结束前不能换服务，即使它已被拒或已经校验。本人明确要更换时，先用当前票据 finish_grant，再确认 get_status 的 grant 为 null。下一次申请须重新审批。

以上名字只用于本机测试令牌的范围校验。选择服务不访问服务商 API，也不授权读取真实凭据。

## 核对本机校验的任务与费用

在 Mac 和已配对 iPhone 上同时升级 DevKey，再连接 Codex。仅当本人提供声明时，在第一次 `devkey_grants.request_grant` 中加入 `title` 或 `spend`。例如，本人选择 anthropic 校验本机测试网关，同时申报整个开发任务的预计费用时，可使用以下参数。替换一次性标识，不要照抄示例金额或推测费用。

```json
{
  "requestGuard": "填入原连接的一次性标识",
  "profile": "anthropic",
  "why": "检查测试池签发与注销",
  "title": "开发环境验收",
  "spend": {"limitUsd": 1.25, "estimateUsd": 0.09, "services": ["demo"]}
}
```

1. 对照 Mac 和手机的「申请方声明」，核对标题、申报上限、预计费用和服务列表。单独检查「Codex · 本机测试网关校验」中的服务、环境与受众。本例只校验 anthropic，申报的 demo 不影响签发。校验在本机完成，不访问服务商。金额不代表扣费，DevKey 不执行费用上限。
2. 在申请、改理由、等待和校验结果中检查原有的 title 与 spend。也可在原连接用空参数 get_status 查看 grant。声明和目标都参与签名，更正理由不改变声明。若内容有误，先结束申请，由本人决定是否新建。旧手机可能拒绝带声明的申请，请升级后再核对，勿自动删减重发。
3. 两个字段遵循[单项申请的格式与容量限制](codex.md#在-iphone-上核对任务和费用)。不填时直接省略，不传 null。声明可出现在 Mac、已配对手机和 Codex 记录里，请勿填写敏感信息。手机可选[在最近决定离线回看](bridge.md#回看签署时的任务与费用声明)。
4. 此扩展仅适用于本机一次性校验。直接领取或续期测试令牌、云端 `devkey_cloud.request_grant` 不接受这两个字段。

## 用 iPhone 查找待审批的校验

使用[插件 0.37.0](codex-plugin.md)时，可在含原提交回执的私有对话中输入 `$devkey:approve-link 请在本次私有对话中显示刚才 devkey_grants 本机校验的查找链接，不要重提。`

仅当本人要求在私有会话中查找时，在原 `devkey_grants` 连接调用 `get_status({"reviewId":"完整的 requestId"})`。以原申请编号替换示例文字。返回值只有 review 对象，包含 id、checkCode、deadline 和 url，不含票据、理由、任务标题、费用声明或令牌。请避免将链接放入共享聊天、日志或仓库。普通状态查询仍会返回会话票据，请勿转发完整结果。

复制 review.url，在已配对的 iPhone 上按[粘贴并核对步骤](bridge.md#从-codex-粘贴申请链接)选择原 Mac，点「粘贴申请链接」和「刷新并查找申请」。手机会在加密收件箱里独立匹配。链接本身不能批准、执行、登录或解锁 Mac。更正理由后要重新查找，旧链接无法匹配新内容。已批准、超时、暂停、停止、结束或连接不符时，不能再请求待批链接。查询失败请核对原任务，不要重发申请。

## 一次操作

可以把这段话交给 Codex。只在本人发起的预览测试中使用。

> 只使用 devkey_grants。先确认当前没有申请，检查环境 demo、服务 openai、受众 https://gateway.example.com 和测试池。用空闲状态返回的 requestGuard 申请一次本机网关校验，不自动重发，说明理由，给我看申请编号、核对码、项目与目标。不要输出 ticket。等待我在 iPhone 上核对并批准。只有同一申请仍为 approved 时，调用一次 verify_grant，再读取 get_status 核实结果。报告是否 verifiedAndRetired，最后结束这个申请。被拒、过期、撤销或无法确认状态时停止，不自动重新申请。

在 iPhone 刷新，选择匹配的申请。确认详情为「Codex · 本机测试网关校验」，核对完整申请编号、核对码、Mac、项目、理由、服务、环境和受众。要继续时选择「允许本机校验一次 · 60 秒内」。若看到「签发测试令牌」或「允许续期」，那是另一类申请，请停止并核对。批准后、校验开始前仍可在手机撤销。

| 工具 | 参数 | 返回与约束 |
| --- | --- | --- |
| get_deployment | `{}` | 当前预览服务与绑定目标。profiles 只列启动参数指定的服务 |
| get_status | `{}` | 同一连接的当前 grant。没有申请时为 null，用于找回等待结果及最新票据 |
| request_grant | `{"requestGuard":"填入原连接的一次性标识","why":"验证本机网关签名与注销"}` | why 为不含凭据的一句话，最多 240 个 UTF-8 字节。env 必须与绑定值相同，可以省略。多服务时必须添加 profile，单服务时可省略。首次申请可选 title、spend。审批窗口 120 秒 |
| add_reason | `ticket`、`why` | 等待中最多更正三次，审批期限不变。重新核对 checkCode 并改用新票据。旧签名不再有效 |
| wait_for_approval | `ticket`，可选整数 `seconds` | 0 至 50 秒，默认 25 秒。仅 pending 可继续等待，不触发签发 |
| verify_grant | `ticket` | 仅批准后 60 秒内可首次校验。测试签发器在同一临界区签发、核验、撤销，再用同一校验器确认拒绝。只有 verifiedAndRetired 为 true 才算成功 |
| finish_grant | `ticket` | 取消等待或结束当前申请，删除当前票据及结果。先保存核对结果，切勿保存票据 |

## 处理异常

- `state` 为 pending 表示仍在等待，approved 表示允许本机校验，verified 表示校验通过且测试令牌已注销。rejected 或 lapsed 均应停止。用 taskState 区分 denied、revoked、expired 和 failed。时间字段为 Unix 秒，截止时刻即失效。
- 网络中断或工具回复丢失时，在原连接先调用 get_status。核对 requestId、checkCode 和最新理由。同一张已完成票据重复验证只返回历史结果。校验或审计失败不会给客户端发放令牌。finish_grant 后不能找回历史结果。服务检测到连接关闭后清除本连接的申请。不能因查询不到旧申请就自动重发。
- 手机可[暂停环境](environments.md)。这会同时影响其他连接中该环境下的令牌和模型列表请求。暂停、休眠、紧急停止或撤销手机后，旧批准不可继续使用。需要本人在 Mac 上按说明恢复。
- 这条路径的签名资源为 `verify|环境|服务|受众主机|once`，决定为 `verify-grant`。原有[私有管道](grants.md#客户端接口)的资源以 test 开头，可由用户另行批准领取或续期。两类签名互不通用。票据绑定连接，手机和审计日志不包含该票据。Codex 自身可记录工具结果。此设计无法抵御已控制同一 macOS 用户的其他进程。
- 仅支持机主列出的本机测试目标。未接入 ShipKey 云端环境注册、enroll_code、长期能力、网页审批、跨连接领取或生产服务商代理。

## 自动化与真机验收

在仓库根目录使用稳定版 Rust 和 Codex CLI 0.177.3。测试生成临时密钥，以回环加密桥模拟手机决定。成功时 Codex 日志包含 `Codex request_grant`、`Codex grant guard` 和 `Codex grant profiles`。单服务验证和多服务选择各产生一次签发和一次注销。

```sh
cargo test --locked --manifest-path devkey/Cargo.toml --test manager grant_
cargo test --locked --manifest-path devkey/Cargo.toml --test preview grant_mcp
cargo test --locked --manifest-path phone/Cargo.toml --lib phone_distinguishes_gateway
cargo test --locked --manifest-path devkey/Cargo.toml --test codex -- --ignored --nocapture
```

真机需要单独检查生物识别取消、审批后主动撤销、超时、更正理由后旧签名失效、断开连接清除申请、环境暂停和 Mac 睡眠恢复。检查 Mac 端完成记录与 iPhone「核实上次决定」一致。仅在同一申请 ID 的事件中统计 gateway_issued 和 gateway_verified_retired。日志和工具结果不得包含可用测试令牌。不要把账号凭据、票据或私有审计日志发到公开仓库。
