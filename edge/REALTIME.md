# 独立的 OpenAI Realtime 文本网关

开发预览，默认停用。连接服务商会产生外部请求，生成会发送用户文本并可能计费。只允许受控测试来源、测试文本和限制用量的专用项目。一次连接只接受一次生成，有效令牌仍可多次连接。不要把已有的手机审批、只读或文本流实例改成这个模式。

## 本地验证

按 README.md 校验独立包并安装 Node 24、Miniflare 和 Wrangler。在包根目录执行以下命令，不用登录或提供密钥。

```sh
node check-realtime.cjs
wrangler deploy --dry-run --config wrangler.realtime.example.toml
```

测试通过两个 WebSocket 对模拟客户端和服务商。48 次握手覆盖正常双向通信、受众、期限、撤销、回退、断开、异常消息和密钥回显等。可选运行 `node check-realtime.cjs /path/to/trusted/shipkey`，校验 5f0f7d6 的 crypto.ts 摘要后使用原版签名函数和临时私钥。尚未验证真实服务商的事件顺序、模型名、计费、Cloudflare 延迟或断线行为。

## 客户端约定

用能设置 Authorization 请求头的受控原生客户端连接 `wss://realtime.example.com/openai/v1/realtime?model=example-realtime`，发送 Bearer 加专用 sk1。使用与配置完全一致的模型标识，禁止其他 URL 参数、Cookie、Origin、子协议和其他认证头。不要把令牌写入 URL、命令行、日志或工程文件，禁止重定向、自动重试和回退直连。浏览器 WebSocket API 不满足此约定。

收到 session.created 且 session.model 匹配后，发一条如下的 UTF-8 JSON 文本消息。

```json
{"type":"response.create","response":{"output_modalities":["text"],"max_output_tokens":32,"input":[{"type":"message","role":"user","content":[{"type":"input_text","text":"仅回复 OK"}]}]}}
```

- 消息最多 8192 字节，只有一条用户文本，正文不超过 4096 字节，输出上限为 1 至 64 个 token。Worker 重建请求，指定独立响应、禁用工具。拒绝额外字段、第二条请求、会话修改、音频和二进制消息。上游仅为 api.openai.com 的 /v1/realtime 和固定模型，禁止跳转。
- 收到 response.created 后只拼接 response.output_text.delta 的 delta 字段。以 response.done 且 response.status 为 completed 和正常关闭 1000 为完成条件。其他情况丢弃部分输出。4003 表示授权结束或复核失败，4008 表示消息不合规或队列溢出，4011 表示连接或上游异常。失败仍可能产生费用。输出不可信，禁止自动执行。
- 响应只含上述事件子集，省略 ID、附加字段、用量、上游头和关闭原因。依赖完整协议的 SDK 需要适配。只接受精确模型名和相同响应 ID 的文本事件，未知事件或上游返回不同模型快照会中止。上游最多 128 条、每条 16 KiB、合计 256 KiB，文本合计 8192 字节。跨消息过滤原样回显的服务商密钥、sk- 和 sk1. 前缀，可能误拦正常文本，不能阻止主动编码泄漏。
- 从首次通过授权起最多 25 秒，同时受令牌期限限制。上游握手至多等待 6 秒。转发前逐条复核，空闲时约每 2 秒发起复核，每次最多等待 2.5 秒。撤销源缺失、回退或过期会断开。KV 最终一致，无法保证立即撤销或收回已发内容。逐条验签和读取 KV 有延迟和成本。

## 独立部署、升级与卸载

1. 在受控来源后使用新 Worker、独立域名、独立签发密钥对、撤销 KV、服务商测试项目和两组独立限流编号。禁用入口缓存和敏感日志。服务商侧另设用量限制，分位置限流无法限制全局账单。
2. 私下复制 wrangler.realtime.example.toml，替换 name、GATEWAY_HOST、ENVIRONMENT、REALTIME_MODEL、REALTIME_ISSUER_ED25519、REVOCATIONS 和两个限流编号。签发公钥为独立核实的 32 字节 Ed25519 公钥，以无填充 Base64URL 编码。保持 disabled，先 dry-run 核对绑定，再按 README.md 发布关闭状态实例。用控制台 Secret 设置 REALTIME_OPENAI_API_KEY。禁止复用其他服务的密钥。
3. 沿用 README.md 的 sk1 和撤销快照格式。签发方必须显式允许付费生成，aud 为完整 HTTPS 地址，示例为 `https://realtime.example.com/openai/v1/realtime?model=example-realtime`，包含路径和查询。最长 120 秒，p 包含 openai，env 与实例一致。只读令牌、手机配对、账号登录均不授予此权限。禁止使用本地预览签发密钥。
4. 绑定专属域名，确认仍处关闭状态。核实撤销快照更新、额度和访问控制后才可选择将 CATALOG_STATE 设置为 realtime-text 并发布。先确认错误令牌无法升级连接，再用获准测试内容核对实际用量、断开与撤销。
5. 升级或停用前阻断入口、停止签发、撤销授权并持续更新快照，确认旧连接已结束。停用时撤销服务商密钥、发布 disabled 并核查用量。升级后重新执行校验和拒绝测试。卸载时移除专用路由、Worker 和 Secret，按保留要求处理 KV。不要回滚到旧公钥、过期快照或含有效凭据的旧部署。
