# 独立的文本流网关

开发预览，默认停用。此功能会把用户文本发送到服务商，可能产生费用。请只用单独的测试实例、受控测试内容、额度有限的专用凭据。服务商已收到的请求可能继续计费。切勿把已有的只读网关、手机审批密钥或账号服务切换到这个模式。

## 离线验收

按 README.md 校验独立包并配置 Node 24、Miniflare 和 Wrangler。以下命令只在本地执行。模拟上游收到请求，所有返回的文本均为测试样本。

```sh
node check-stream.cjs
node check-stream.cjs --providers
wrangler deploy --dry-run --config wrangler.stream.example.toml
```

42 个请求覆盖目标、期限、签发凭据、环境、提示结构、输出上限、限流、关闭与缺少专用密钥、跳转、异常响应、流式首段到达、拆分回显、丢失结束标记、撤销记录丢失和回退、授权中途到期、等待超时。可选执行 `node check-stream.cjs /path/to/trusted/shipkey`，先检查 5f0f7d6 的 crypto.ts 摘要，再用上游 signGatewayToken 和临时私钥签发同一组测试数据。只验证签名格式，没有接入真实签发方。

## 选择一个服务商

每套实例只能选一行。保持配置模板中的 disabled，完成部署核对后才允许切换到所选模式。火山方舟的入口固定为 `/ark/api/v3/chat/completions`。其他服务商的入口为 `/<服务商>/v1/chat/completions`，服务商名称使用下表小写值。授权的 p 必须包含该名称，aud 必须包含当前 HTTPS 网关主机与完整请求路径。不要用账号审批的模型读取密钥签发文本流授权。

| 服务商 | CATALOG_STATE | 专用 Secret | 上游地址 | 请求字段 |
| --- | --- | --- | --- | --- |
| openai | chat-stream | STREAM_OPENAI_API_KEY | https://api.openai.com/v1/chat/completions | max_completion_tokens |
| xai | chat-xai | STREAM_XAI_API_KEY | https://api.x.ai/v1/chat/completions | max_tokens |
| deepseek | chat-deepseek | STREAM_DEEPSEEK_API_KEY | https://api.deepseek.com/v1/chat/completions | max_tokens |
| openrouter | chat-openrouter | STREAM_OPENROUTER_API_KEY | https://openrouter.ai/api/v1/chat/completions | max_tokens |
| ark | chat-ark | STREAM_ARK_API_KEY | https://ark.cn-beijing.volces.com/api/v3/chat/completions | max_tokens |

除 OpenAI 的 42 次请求外，另四家在本地执行 210 次请求，包括跨服务商令牌和错误密钥槽、错误上限字段、备用路由、重复用量事件和中途撤销。可将已核实的上游源码目录作为 --providers 之后的参数。没有使用真实模型或验证服务商当前可用性。

火山方舟仅支持北京区域的 Chat Completions 文本流。请把 CHAT_MODEL 设为已核对的模型或推理接入点 ID，并核实支持 max_tokens 和下述事件格式。只读 ARK_API_KEY 和手机审批的 REVIEW_STREAM_ARK_API_KEY 均不能替代本模式的专用密钥。示例数据仅用于本地模拟，尚未在真实接入点验收。

OpenRouter 需要明确的 `组织/模型`，例如测试占位符 `org/example-text`。不支持 openrouter/auto、冒号后缀及用户传入的备用路由。模型名各段使用小写字母开头，后续可含小写字母、数字、点、下划线和连字符。单段最多 80 个字符，合计最多 128 个字符。即使只发出一个上游请求，聚合服务仍可能自行选择、切换实际推理提供方。请先核实服务商的数据处理、区域、模型及计费规则。输出上限不能约束全部推理费或其他账单项。

## 受限接口

以 OpenAI 为例，入口为 `POST https://stream.example.com/openai/v1/chat/completions`。只接收带明确 Content-Length 的 application/json，正文最多 8192 字节。以 Authorization Bearer 传递专用 sk1。示例中的模型仅为占位符，需要与管理员固定的 CHAT_MODEL 相同。客户端必须禁用自动重试和重定向。

```json
{"model":"example-text","stream":true,"max_completion_tokens":32,"messages":[{"role":"user","content":"仅回复 OK"}]}
```

- 只允许一条用户文本，正文内容最多 4096 UTF-8 字节，表中指定的上限字段为 1 至 64 的整数。拒绝其他字段、多轮、系统指令、上传和工具调用。用检查过的字段重新构造请求，访问表中固定上游，不转发用户请求头。不会自动选择替代路线或密钥。
- 返回 text/event-stream，每条数据包含一个 JSON 对象，客户端按 choices[0].delta.content 拼接文本。只返回固定模型名、对象类型、索引 0、助手角色、文本和结束原因。服务商附加字段、推理细节字段、ID、用量和响应头不透传。除 OpenAI 外的四家允许结束原因之后、[DONE] 之前存在一条 choices 为空数组且 usage 为对象的事件，直接丢弃。仅兼容上述事件子集，依赖完整响应字段的 SDK 仍需适配。模型输出不可信，禁止自动执行。
- 逐批放行前复查签名、授权期限及 KV 撤销状态。仅在出现 stop 或 length 且收到 [DONE] 才会给出完整结束标记。length 表示达到上限。若收到 gateway_error、缺少 [DONE]、超时或异常断开，丢弃未完成的结果。HTTP 200 只表示开始响应。已返回的片段不能收回。KV 最终一致，无法保证撤销立即传播。
- 从初次通过授权起至多 30 秒，同时受令牌过期时间限制。读入请求最多 4 秒，等上游响应头最多 10 秒，每次拉取下一批可交付文本和复核授权最多 6 秒。仅接收未压缩的单行 data 事件，单行最多 16 KiB，全部最多 256 KiB、128 个事件和 90 批输出。客户端主动取消时由流回收逻辑发起上游取消，未验证线上断连能立即停止生成。
- 过滤跨事件原样回显的服务商密钥、sk- 和 sk1. 字符串，可能误拦正常文本。无法保证阻止服务商主动编码、改写或通过其他渠道泄漏。每批验签和读取 KV 有延迟及成本，尚无实测线上性能数据。

## 隔离配置、升级和停用

1. 确认专属新域名和受控测试来源。使用新的 Worker、签发密钥对、撤销 KV、服务商项目和两组限流编号。禁止记录提示词、模型返回、请求头和查询参数，禁用入口缓存。不要将日志或密钥提交到仓库。
2. 从 wrangler.stream.example.toml 复制私有配置。替换 name、GATEWAY_HOST、ENVIRONMENT、CHAT_MODEL、两个限流编号、REVOCATIONS 命名空间和 STREAM_ISSUER_ED25519。公钥为独立核实的 32 字节 Ed25519 公钥，无填充 Base64URL。限流按位置生效，不是全局账单上限。另在服务商设置预算和调用限制。
3. 专用签发方必须显式允许计费。沿用 README.md 中的 sk1 和撤销快照格式，但 aud 必须包含**带完整路径的 HTTPS 地址**，最长 120 秒，p 包含所选服务商名，env 与部署一致。只含站点地址的只读令牌无效。不要把只读和计费目标放入同一令牌。会话内可重复请求。Mac 预览测试签发器、手机模型列表签名、账号登录均不授予此权限。
4. 保持 disabled，先运行私有配置的 dry-run，核对账号和绑定后再按 README.md 中独立部署步骤发布关闭状态实例。通过控制台 Secret 设置表中对应的专用密钥，不会回退到其他服务商或只读绑定。绑定新的独立域名，确认尚未启用。核实撤销快照和额度后才可选择将 CATALOG_STATE 改为表中选定的模式并发布。先验收只读令牌被拒，再用获准测试文本核对服务商实际用量和撤销行为。
5. 升级前阻断新请求，等待旧流结束并停用旧实例，保持撤销记录最新，重复校验与拒绝测试。停用时阻断入口，撤销服务商密钥并停止签发，部署 disabled，核查用量。卸载时移除专用路由、Worker 和 Secret，按保留要求处理独立 KV。不要回滚到旧签发公钥、历史撤销快照或含有效凭据的旧部署。

## 手机审批的一次性私有实例

另建一套无公网路由的 Worker，仅由账号服务的 REVIEW_GATEWAY_SERVICE 绑定访问。不要复用现有流式实例。保留 workers_dev 与 preview_urls 关闭。账号端为 paid-once-scoped、paid-once-budget 或 paid-once-dual 时在所选模式前加 scoped-review-，如 scoped-review-chat-stream。私有网关只接受按顺序签入服务商和 devkey-reviewed-text-v1 的专用票据。原 paid-once 模式继续使用 review- 前缀，如 review-chat-stream。两端混用会拒绝转发。改用 REVIEW_ISSUER_ED25519 和上表 Secret 名加 REVIEW_ 前缀，分别使用新的密钥。保留两个限流绑定，另建 D1 绑定 REVIEW_SPENT 并执行 review-spent.sql。先以 disabled 校验，最后才开启。

撤销来源二选一。新实例可在 vars 配置 REVIEW_REVOCATION 为 d1-live，移除 REVOCATIONS 绑定。先按整包 source/deploy/grant/REVIEWED.md 初始化并核验 review_control。每个库只允许一个签发公钥、环境、完整服务商地址和模型。缺少控制行、暂停、票据封禁、未知模式或同时绑定 KV 时拒绝。每次准入、核销、转发和流式交付都查询专用 D1。每分钟最多清理 500 条到期封禁，清理迟延会继续阻止对应票据。旧实例未设置该变量时仍要求独立 REVOCATIONS 和有效快照。直接流式模式不适用 d1-live。

只接受有效期不超过 60 秒的 rg- 授权，内含票据和规范请求体摘要。网关在转发前将票据原子写入专用 D1，同票据无法再次提交。断线、返回错误或撤销不会退还票据，也不能撤销服务商已收取的费用。使用配套模板的 REVIEW_CLEANUP=expired-only 及每分钟 Cron，检查 D1 过期索引。每次最多清理 500 条过期票据，关闭计费后仍执行。网关时钟以专用 D1 查询时为准。旧部署升级前请按配套指南关闭两端并补齐索引，勿提前删除有效票据。恢复前关闭双方实例，轮换签发密钥和服务商凭据，核查已用记录。完整配置和验收见配套整包 source/deploy/grant/REVIEWED.md。
