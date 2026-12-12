# ShipKey 短期授权校验

这是 Rust 校验库和本地诊断工具，适用于已配置可信签发方的单个网关。它不读取提供商密钥，不接受 Mac 管理员密码，不签发令牌，也不转发请求。

另有[普通用户预览签发器](../docs/grants.md)，在 Mac 端复用手机审批并调用本库的 authorize_live，通过实时记录确认授权。它只开放本机测试密钥池。下文的独立诊断工具使用外部提供的规则与快照。

## 验证

```sh
cargo test --locked --manifest-path gateway/Cargo.toml
cargo build --release --locked --manifest-path gateway/Cargo.toml
```

测试向量 [shipkey.fixture](tests/shipkey.fixture) 由上游 [5f0f7d6 的 signGatewayToken](https://github.com/chekusu/shipkey/blob/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/packages/issuer/src/crypto.ts) 生成，已用同版本 verifyGrantToken 和 Rust 分别验证。文件只有一次性公钥和早已过期的样本，测试固定历史时钟。请勿在部署中信任该公钥。其余测试覆盖签名密钥轮换、篡改、过期、跨环境与跨服务调用、撤销和 CLI 输出。

## 本地诊断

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

跨机器部署还需接入可信的实时撤销源、签发方密钥管理、提供商请求过滤与转发。当前测试没有向外部服务发送令牌。
