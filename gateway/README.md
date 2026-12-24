# ShipKey 短期授权校验

这是 Rust 校验库和本地诊断工具，适用于已配置可信签发方的单个网关。它不读取提供商密钥，不接受 Mac 管理员密码，不签发令牌，也不转发请求。

另有[普通用户预览签发器](../docs/grants.md)，在 Mac 端复用手机审批并调用本库的 authorize_live，通过实时记录确认授权。它只开放本机测试密钥池。下文的独立诊断工具支持本地快照、[按方法和路径校验](#按请求方法和路径核对权限)和[实时签名校验](#实时签名校验)。

## 验证

```sh
cargo test --locked --manifest-path gateway/Cargo.toml
cargo build --release --locked --manifest-path gateway/Cargo.toml
```

测试向量 [shipkey.fixture](tests/shipkey.fixture) 由上游 [5f0f7d6 的 signGatewayToken](https://github.com/chekusu/shipkey/blob/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/packages/issuer/src/crypto.ts) 生成，已用同版本 verifyGrantToken 和 Rust 分别验证。文件只有一次性公钥和早已过期的样本，测试固定历史时钟。请勿在部署中信任该公钥。其余测试覆盖签名密钥轮换、篡改、过期、跨环境与跨服务调用、撤销和 CLI 输出。

## 本地快照诊断

用受信任的管理端提供规则与撤销文件。将调用环境和服务从实际路由中确定。令牌通过标准输入管道传递，避免写入命令行、环境变量、磁盘或日志。以下只展示接收端，需由持有令牌的进程向其写入单个令牌并关闭管道。直接在交互式终端启动会拒绝。

```sh
gateway/target/release/devkey-grant-check rules.json revocations.json demo openai
```

成功时退出码为 0，输出 `allowed test` 或 `allowed prod`。其余情况返回非零，输出 `denied`。调用方不得在失败后回退到直接访问提供商。此命令仅用于诊断。接入服务时应在可信网关进程内调用 `Gateway::authorize`，不能信任代理自报的诊断结果或由代理选择策略文件。

规则文件使用 JSON 数组。示例中的公钥占位符会导致拒绝，部署方必须替换为自己核实过的 32 字节 Ed25519 公钥，使用无填充 Base64URL 编码。

```json
[{
  "key": "REPLACE_WITH_VERIFIED_ISSUER_PUBLIC_KEY",
  "gidPrefix": "cg-",
  "audience": "https://gateway.example",
  "providers": ["openai"],
  "environments": ["demo"],
  "maxSeconds": 900,
  "origin": "test"
}]
```

- 每个实例的规则只用于一个签发方及其对应的可信撤销源。最多同时配置 8 把轮换公钥，拒绝重复或弱公钥、未知字段、空授权列表和超过 24 小时的期限。无法读取任一规则时整个策略无效。
- 仅接受 ShipKey 的 `sk1` Ed25519 签名，严格要求 `iat`、`exp` 和 `aud`。签名时间和到期时间按 Unix 秒计算，不提供时钟宽限。部署方需校准时钟。只接受明确列出的环境和服务。以验签成功的公钥决定权限和密钥池，令牌不得指定池。账号会话和 Mac 审批签名无法用作网关授权。
- 撤销文件使用上游 KV 格式，例如 `{"at":1700000050000,"revoked":["cg-fixture000123"],"environments":["retired"]}`。可选的 environments 是 DevKey 扩展，会拒绝整个环境。at 是签发方发布时的 Unix 毫秒。示例已过期。文件须由可信签发方至少每分钟从真实撤销记录重新发布，不能仅更新时间。应保留已撤销 ID 至令牌到期。缺失、格式异常、时间超前或超过 120 秒都会拒绝。无时间戳的 HTTP 响应不适用。
- 撤销快照没有独立签名。部署方必须保证数据来源、文件完整性和发布顺序，避免恢复旧快照。新撤销在刷新前可能尚未生效。每次调用重新校验。文件大小限制为策略 64 KiB、撤销 1 MiB、令牌 8 KiB。

## 按请求方法和路径核对权限

用于判断某个短期授权是否能按指定方法访问**一个确定的目标**。例如开发池默认不能申请生成图片。只有获准签发额外范围的那把密钥在同一份授权里签入了 `openai-media`，才解除这一条限制。能使用普通模型接口或来自别的环境的单独授权都不够。

Mac 工具包中进入已核对的工具目录，从上游进程用管道传入一个测试令牌。以下示例只展示接收端。不要把令牌放进命令、环境变量、聊天或日志。

```sh
./devkey-grant-check --request routes.json revocations.json demo openai POST /v1/images/generations
```

请求策略使用单独的 JSON 对象。以下为示例，公钥占位符必须替换。撤销快照的格式、时效和结果输出与上面的本地快照诊断一致。此处不接受旧版的签发方数组，旧命令也不会接受该对象。

```json
{
  "issuers": [{
    "key": "REPLACE_WITH_VERIFIED_ISSUER_PUBLIC_KEY",
    "gidPrefix": "cg-",
    "audience": "https://gateway.example",
    "providers": ["openai", "openai-media"],
    "environments": ["demo"],
    "maxSeconds": 300,
    "origin": "test"
  }],
  "routes": [{
    "provider": "openai",
    "allow": [
      {"methods":["GET"], "path":"/v1/models"},
      {"methods":["POST"], "path":"/v1/images/generations"}
    ],
    "deny": [
      {"path":"/v1/images", "origins":["test"], "unless":"openai-media"},
      {"path":"/v1/images/generations/private"}
    ]
  }]
}
```

- 服务和例外范围都必须在验签公钥对应的 providers 和令牌的 p 中。origin 只认该公钥对应的 test 或 prod。令牌不能自选来源。额外范围不能作为服务路由，必须由可信签发方在完成相应审批后签入。校验器本身不核实手机是否在场。
- allow 至少一条，deny 必须显式提供，可以为空。先应用所有拒绝规则，拒绝优先。unless 只跳过当前规则，其余拒绝和允许条件仍生效。缺少 origins 或 methods 时该条件不受限。路径采用前缀匹配，允许区分大小写，拒绝忽略 ASCII 大小写。前缀也能匹配更长的同名前缀，需在调用方单独限制精确端点。
- 使用大写 GET、HEAD、POST、PUT、PATCH、DELETE、OPTIONS。路径从服务根开始，不带域名、服务名或查询参数。只接受最多 1024 字节的 ASCII 字母、数字、斜杠及 `-._~:`，拒绝编码路径、重复斜杠及相对路径段。每条策略最多 32 个服务，每个服务最多各 64 条允许和拒绝规则。
- 网关端使用 Rust 的 `RequestGateway::from_policy` 和 `authorize`，或用 `authorize_live` 对接可信的实时记录。只传入实际路由对应的 Request，不允许客户端选择策略、撤销源或重写方法和路径。每个请求重新校验。该类型没有省略路径的接口，命令行的 --online 不能和 --request 合并。

对照 [ShipKey 5d4e805 的路由规则](https://github.com/chekusu/shipkey/blob/5d4e8054c4bb3d16a0e588d61c81d75d4acb7e45/packages/gateway/src/providers.ts)，本实现强制显式允许列表和已知来源，未提供通用 HTTP 转发、媒体生成或自动签发付费范围。该工具不会修改现有 Cloudflare Worker 的固定路由。对照测试使用上游的临时签发、验签和规则代码，无需上游密钥。

## 实时签名校验

独立的原生 Rust 网关可以在每次调用前，向已配置的 DevKey 测试签发方查询令牌当前状态。仅允许 `origin: test`。这是 DevKey 的可选协议扩展，上游 ShipKey KV 快照接口不能直接回答此查询。本库的 WebAssembly 构建不包含原生 HTTP 客户端。

1. 在隔离的测试账户按[Mac 说明](../docs/grants.md)显式启用测试签发器，再运行 `devkey grant-status`。它只监听 127.0.0.1:8793。可先在 Mac 上用 `devkey grant-test openai '核对签发与失效' 8793` 做一次联调，不需要复制令牌。
2. 使用独立测试网关时，管理员通过 Mac 上受信任的本地 grants 连接核实 list 中的公钥、环境、服务和受众。按上面的规则模板配置最小范围，使用 cg-、test 和 maxSeconds 300。只为本次隔离测试信任该公钥。Mac 预览服务重启后公钥变化，旧公钥必须移除。不要从状态查询地址自动发现或更新公钥。
3. 保持领取令牌的 grants 连接打开。由受信任客户端把 token 字符串通过私有管道传给校验工具并关闭该管道的写端。以下仍只展示接收端。状态源参数使用部署者选定的回环地址或小写 HTTPS 主机名。环境及服务由网关根据实际路由决定。

```sh
gateway/target/release/devkey-grant-check --online rules.json 127.0.0.1:8793 demo openai
gateway/target/release/devkey-grant-check --online rules.json status.example.com demo openai
```

只有退出码 0 且输出 `allowed test` 表示本次测试通过。其余情况均拒绝。集成时请在受信任的网关进程中调用 `Gateway::authorize_online`。令牌、请求头或代理不得选择状态源、策略文件、调用环境或校验模式。禁止在实时查询失败后降级到快照或沿用上次结果。

### 校验过程与限制

- 本地先核验原令牌签名、受众、时间、环境、服务和测试池。每次查询生成 32 字节随机数。只向固定路径 `POST /devkey/grants/v1/status` 提交一个 JSON 对象，tokenHash 是完整令牌原文的 SHA-256，nonce 是本次随机数，两者都是 32 个字节的整数数组。不会发送原令牌或提供商凭据。同一摘要可以关联多次查询，应禁止记录请求体。
- 签发方在授权锁内检查当前令牌摘要、有效期与会话状态。响应只有 active 和 signature。签名输入按顺序连接 ASCII 字符串 `devkey.grant.status.v1`、一个零字节、32 字节摘要、32 字节随机数和一个状态字节（有效为 1，失效为 0）。使用原令牌签发密钥生成 Ed25519 签名，编码为无填充 Base64URL。未知摘要返回已签名的失效结果。
- 验签只用匹配原令牌的可信公钥，接受前再次检查时间。签名的失效结果返回 Inactive，无法确认返回 RevocationsUnavailable，校验失败或超期返回 Denied。等待达到 5 秒、时钟回拨、非 200、重定向、压缩响应、非 JSON、超过 512 字节或签名无效均不放行。仅接受固定路由，不使用环境代理。
- 远端地址只接受主机名，固定使用 HTTPS 和默认端口。仅支持 `127.0.0.1:端口` 形式的本机 HTTP。跨机需自行配置受控私有通道、来源限制、频率限制和禁止缓存。服务本身不认证查询方，不要直接开放公网。状态服务不提供签发、续期、审批、撤销或命令执行。
- 结果是签发方处理该次查询时的状态。撤销可能在查询后、实际调用前发生。每次操作都要重新检查，不可据此维持长连接。跨机 HTTPS 实测、生产签发方密钥管理、实时环境撤销、提供商请求转发与凭据隔离尚未完成。
