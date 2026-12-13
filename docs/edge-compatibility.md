# ShipKey 与 DevKey 模型列表网关对照

适用于[独立 Rust Worker](../edge/README.md)。这里比较的是请求在服务商边界上是否发出、发到哪里、使用哪种认证，以及允许时返回的模型 ID。仅限以下配置和输入。不能据此推断两个产品的审批策略相同。

## 迁移前先检查

- 现有客户端必须能使用管理员确定的 HTTPS 站点、固定的服务商路径以及不超过五分钟的带签发时间的短期授权。只测试 GET，不支持自动分页。
- OpenAI 使用 Authorization Bearer，Anthropic 可用同样的头或单独使用 x-api-key。若两个头都在，DevKey 会拒绝。不要提供真实服务商密钥。
- 服务端只为整个实例配置一个环境和一个服务商。客户端的 env 必须由签发方写入并与实例中的 ENVIRONMENT 匹配，不接受客户端临时换环境。
- DevKey 只返回 data 数组中的 id。需要服务商的其他元数据、原始错误体、分页、模型生成或流式处理的客户端尚不能迁移。
- 发行方和撤销快照必须独立配置。模型列表请求不会向 iPhone 新发一条 Mac 权限申请。现有 Mac 测试签发器不能作为线上信任源。

## 32 组直接对照

[复测程序](../checks/shipkey-edge.cjs)把[上游网关 5f0f7d6](https://github.com/chekusu/shipkey/tree/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/packages/gateway/src)和 DevKey 的已构建 WebAssembly 分别加载到独立 workerd 实例。原版配置了当前服务商、GET、/v1/models 前缀、相同的受众、授权编号前缀、300 秒签名规则和 120 秒 KV 快照限制。每对实例使用相同的临时公钥、授权令牌、虚构服务商密钥和 KV 数据。令牌由原版 signGatewayToken 签发。

| 测试输入 | 组数 | 验证结果 |
| --- | ---: | --- |
| 两个服务商各用单值和数组受众的 Bearer 授权，另测 Anthropic 的 x-api-key | 5 | 均只发出一次请求，方法、完整 URL、认证头、Anthropic 版本与返回模型 ID 一致 |
| 已撤销编号、错误服务商、错误受众、到期、错误编号前缀、900 秒期限、POST、无授权 | 16 | 双方都拒绝，没有向服务商发出请求。状态码与错误文本可能不同 |
| 环境名不同、没有 iat、450 秒期限、查询参数、路径后还有一段 | 10 | 原版在上述测试配置中转发，DevKey 拒绝 |
| OpenAI 请求只用 x-api-key | 1 | 原版接受，DevKey 要求 Authorization Bearer |

其中 450 秒案例体现上游验签时的时间宽限。DevKey 严格限制 exp 与 iat 的差值并要求时钟同步。路径和查询限制也有意收紧。对照时两边都只会访问本地虚构服务商。测试通过不代表真实的 Cloudflare 路由、全局限流、服务商账号或 KV 多地传播已验收。

## 复测命令

先核实本地 ShipKey 提交和 DevKey-edge.zip 来源，按[独立包校验](../edge/README.md#独立包校验)准备 Node 24 与 NODE_PATH。回到 DevKey 仓库根目录执行。最后一个参数是解压后包含 build 子目录的目录。

```sh
node checks/shipkey-edge.cjs /path/to/trusted/shipkey /path/to/unpacked/edge
```

脚本检查上游七个网关文件及签名文件的 SHA-256，仅移除类型信息，直接运行核验后的模块。无需提供任何真实凭据。Node 可能显示类型移除的实验性提示。原版网关会输出虚构请求的日志。最后一行应为以下结果。

```text
Verified 32 workerd comparisons against ShipKey 5f0f7d6: 5 matching forwards, 16 shared denials, 11 extra DevKey refusals.
```

另可在解包目录执行 `node check.cjs /path/to/trusted/shipkey`，使用原版签名及撤销发布函数对 DevKey 执行 100 次请求。它覆盖期间撤销、到期、上游回显和限流等情形。两套测试的输入和计数口径不同。
