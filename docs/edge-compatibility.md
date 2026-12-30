# ShipKey 与 DevKey 网关对照

适用于[独立 Rust Worker](../edge/README.md)。这里比较的是请求在服务商边界上是否发出、发到哪里、使用哪种认证，以及允许时返回的模型 ID 和文本片段。仅限以下配置和输入。不能据此推断两个产品的审批策略相同。

## 迁移前先检查

- 现有客户端必须能使用管理员确定的 HTTPS 站点、固定的服务商路径以及不超过五分钟的带签发时间的短期授权。模型列表只测试 GET，不支持自动分页。
- OpenAI 使用 Authorization Bearer，Anthropic 可用同样的头或单独使用 x-api-key。ElevenLabs 也可单独使用 xi-api-key。混用多个凭据头时 DevKey 会拒绝。不要提供真实服务商密钥。
- 服务端只为整个实例配置一个环境和一个服务商。客户端的 env 必须由签发方写入并与实例中的 ENVIRONMENT 匹配，不接受客户端临时换环境。
- DevKey 只返回 data 数组中的 id。需要服务商的其他元数据、原始错误体或分页的客户端尚不能迁移。另有独立的受限文本流和实时文本模式。
- [账号站点签发](../deploy/grant/README.md)可用于单独部署的测试模型池。客户端以 P-256 申请，iPhone 另行签署决定，账号站点以 Ed25519 签发完整路径的 sk1。领取只有一次，授权最长 60 秒。请勿把此签发公钥用于其他模式。
- 使用上游兼容 KV 快照时，发行方和撤销快照必须独立配置。模型列表请求不会向 iPhone 新发一条 Mac 权限申请。现有 Mac 测试签发器不能作为线上信任源。

## 单次计费审批的 90 次请求

仅测原版签名格式和 DevKey 私有网关的接收行为。固定 [ShipKey 5d4e805](https://github.com/chekusu/shipkey/commit/5d4e8054c4bb3d16a0e588d61c81d75d4acb7e45)，校验 token.ts 摘要并在内存中加载 signGrantToken。用临时密钥签署符合 [DevKey 单次审批约定](../deploy/grant/REVIEWED.md#按审批范围限制私有网关) 的票据。原版签发服务不会因此自动支持 DevKey 的审批协议。

准备 Node 24 和 Miniflare 5.20261208.1，从同版本 DevKey 源码根目录运行。ROUTE_REFERENCE 是该 ShipKey 提交的检出目录，EDGE_DIR 是已验证的网关包解压目录。无需 Cloudflare 或服务商凭据。

```sh
node checks/shipkey-reviewed.cjs "$ROUTE_REFERENCE" "$EDGE_DIR"
```

五家服务商分别核验 D1 实时撤销和 KV 快照。每组使用同一张未核销票据，先拒绝缺范围、多范围、数组受众、仅主机受众、错误环境、错误前缀和超过 60 秒有效期，再核对一笔有效请求和一次重放。每组仅核销一次，只有模拟上游收到一次正确的 POST。此检查不经过手机或账号服务，完整审批另跑[双 Worker 联调](../deploy/grant/REVIEWED.md#先在本地验收)。

## 联合凭据

[上游 fd684ea](https://github.com/chekusu/shipkey/commit/fd684eaa9b794d3bbb7e4123eeae60d37c3d989d) 增加了 Cloudflare 联合凭据。DevKey 要求显式选择 [federated-catalog](../edge/README.md#cloudflare-联合凭据)。该模式仅允许单一 OpenAI 或 Anthropic 目标的模型列表请求。缺少绑定时，上游可以使用静态凭据，DevKey 会拒绝请求。已有静态模式和密钥池不会自动切换。服务商的令牌交换由平台负责，Worker 不读取交换所得的令牌。Anthropic 的服务账号权限仍可包含推理。

在解包的网关目录运行 `node check.cjs --federated /path/to/trusted/shipkey`，脚本先核对 crypto.ts 与 revoked-store.ts 的 SHA-256。这两个文件在 5f0f7d6 和 fd684ea 中内容相同，输出沿用固定的 5f0f7d6 基线。110 次请求使用上游签名与撤销函数、本地 KV 和模拟绑定，核对主机与路径、凭据隔离、限流、错误、过期和中途撤销。测试不运行新版 ShipKey 网关，不计入下述双网关对照数。线上须另验 OIDC 信任、服务商权限和撤销时延。

## 火山方舟 Ark 模型列表

使用 [ShipKey 的默认北京区域](https://github.com/chekusu/shipkey/blob/5f0f7d6/packages/gateway/src/providers.ts) 和其[网关测试中的模型列表路径](https://github.com/chekusu/shipkey/blob/5f0f7d6/packages/gateway/test/gateway.test.ts)。对此路径的上游授权策略限定 GET。从 DevKey 源码目录运行以下命令，使用下文相同版本的 Node 和 Miniflare。

```sh
node checks/shipkey-edge.cjs /path/to/trusted/shipkey /path/to/unpacked/edge --ark
```

16 组对照中，2 组向同一模拟服务发出相同的请求，8 组双方拒绝，6 组 DevKey 额外拒绝。另测 DevKey 拒绝错误版本、模型详情、聊天、向量和两种混合认证头，确认这些请求均未访问上游。未连接真实火山方舟。模型 ID 须符合网关长度和字符限制，响应须包含 data 数组。真实区域可用性、响应兼容性与计费另行验收。

## Fish Audio 公开语音模型

沿用 [ShipKey 的 fish 服务商定义](https://github.com/chekusu/shipkey/blob/5f0f7d6/packages/gateway/src/providers.ts)和 Fish Audio 官方 Python SDK 的[列表路径](https://github.com/fishaudio/fish-audio-python/blob/659bc0322a82bc0c3e6569eef084b2eaacfd3689/src/fishaudio/resources/voices.py)与[语音模型字段](https://github.com/fishaudio/fish-audio-python/blob/659bc0322a82bc0c3e6569eef084b2eaacfd3689/src/fishaudio/types/voices.py)。使用同一原版签名器、独立的两个本地 Worker 和模拟响应复测。

```sh
node checks/shipkey-edge.cjs /path/to/shipkey /path/to/unpacked/edge --fish
```

16 组对照中，2 组向 `https://api.fish.audio/model` 发送相同的 GET 请求和 Bearer 认证，8 组共同拒绝，6 组 DevKey 额外拒绝。原版透传样例，DevKey 只返回公开编号。模拟响应含 private 和 unlist 条目，另含作者和音频链接，均未返回。真实 Fish Audio 账户、权限、费用与上游响应尚未验收。需要 SDK 原始分页对象的客户端不能直接切换。

另对 DevKey 单独检查 8 组错误请求，覆盖个人筛选、详情、上传、删除、语音生成、转写和两种混用凭据。确认没有向模拟服务商发出请求。

## ElevenLabs 模型列表

在同一固定的 ShipKey 5f0f7d6 检出目录和已核验的 DevKey 网关包上执行以下对照。所有上游请求都由本地模拟服务接收。

```sh
node checks/shipkey-edge.cjs /path/to/trusted/shipkey /path/to/unpacked/edge --elevenlabs
```

17 组对照中，有 3 组向同一模型列表地址发送相同的 GET 和 xi-api-key，覆盖 Bearer、多个受众和 xi-api-key 单独携带授权。两端共同拒绝 8 组。另有 6 组只被 DevKey 拒绝，涉及 x-api-key、环境不符、缺少签发时间、授权过长、查询参数和多余路径。DevKey 将顶层数组中的 model_id 转成 data 中的 id，原始响应结构和元数据有差异。

脚本还单独核实两种混用凭据、非授权格式的密钥、声音列表、语音生成及会话升级均无法转发。以上 6 组只测试 DevKey，不计入双网关对照。尚未接入真实 ElevenLabs 账户。

## 四家新增服务商的 64 组对照

先按下方复测要求准备固定提交的 ShipKey 源码及验证过的 DevKey 网关解压目录。使用同一原版签名函数和两份独立 workerd 实例执行以下命令。

```bash
node checks/shipkey-edge.cjs /path/to/trusted/shipkey /path/to/unpacked/edge --providers
```

xAI、DeepSeek、OpenRouter、Gemini 各 16 组。8 组转发的方法、完整 URL 和上游认证头一致，32 组共同拒绝。额外拒绝的 24 组为每家各 6 组，覆盖 x-api-key、错误环境、缺失签发时间、超过本地时限、查询参数和额外子路径。模拟上游返回合成样本，Gemini 的原始 models 数组按 name 提取，客户端收到统一的 data 数组及 id。OpenRouter 保留组织前缀与冒号后缀。只比较测试样本中列明的行为。

仅允许[固定接口](../edge/README.md#接口)。新增的四家服务商在入口都使用 Bearer。Gemini 的上游头由网关注入，入口不接受 x-goog-api-key 或 URL 中的令牌。账号模式在受众中绑定完整路径，旧单密钥模式只绑定站点。两者须分开配置独立签发方。手机直接签名的单次读取、Mac 钥匙串直连和 OpenAI 文本流仍有各自的服务商限制。

## 32 组直接对照

[复测程序](../checks/shipkey-edge.cjs)把[上游网关 5f0f7d6](https://github.com/chekusu/shipkey/tree/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/packages/gateway/src)和 DevKey 的已构建 WebAssembly 分别加载到独立 workerd 实例。原版配置了当前服务商、GET、/v1/models 前缀、相同的受众、授权编号前缀、300 秒签名规则和 120 秒 KV 快照限制。每对实例使用相同的临时公钥、授权令牌、虚构服务商密钥和 KV 数据。令牌由原版 signGatewayToken 签发。

| 测试输入 | 组数 | 验证结果 |
| --- | ---: | --- |
| 两个服务商各用单值和数组受众的 Bearer 授权，另测 Anthropic 的 x-api-key | 5 | 均只发出一次请求，方法、完整 URL、认证头、Anthropic 版本与返回模型 ID 一致 |
| 已撤销编号、错误服务商、错误受众、到期、错误编号前缀、900 秒期限、POST、无授权 | 16 | 双方都拒绝，没有向服务商发出请求。状态码与错误文本可能不同 |
| 环境名不同、没有 iat、450 秒期限、查询参数、路径后还有一段 | 10 | 原版在上述测试配置中转发，DevKey 拒绝 |
| OpenAI 请求只用 x-api-key | 1 | 原版接受，DevKey 要求 Authorization Bearer |

其中 450 秒案例体现上游验签时的时间宽限。DevKey 严格限制 exp 与 iat 的差值并要求时钟同步。路径和查询限制也有意收紧。对照时两边都只会访问本地虚构服务商。测试通过不代表真实的 Cloudflare 路由、全局限流、服务商账号或 KV 多地传播已验收。

## 75 组文本流对照

OpenAI、xAI、DeepSeek、OpenRouter 和火山方舟（北京）各运行下表的 15 组。OpenAI 发送 max_completion_tokens，其余四家发送 max_tokens。OpenRouter 使用组织和模型组合名称，上游路径包含 /api 前缀。每个实例分别固定一种模式、专用密钥、模型和完整受众。五家合计 10 组转发一致、25 组共同拒绝、35 组 DevKey 额外拒绝、5 组中途撤销行为不同。[Rust 客户端](../deploy/stream/README.md)另有 40 组测试，限定单值受众且输出前等待完整结束标记。

用 [独立流式模式](../edge/STREAM.md) 和相同版本的上游 Worker，分别在隔离的 workerd 中运行。两者都只连接本地模拟服务商，使用上游签发的临时 sk1。为原版配置只允许 POST 到相应前缀，火山方舟使用 /api/v3/chat/completions，其他服务商使用 /v1/chat/completions，受众为整个网关 HTTPS 接口地址，签名上限 120 秒。两者均接收同一组请求和凭据，测试中的 KV 使用独立副本。

| 测试 | 组数 | 结果 |
| --- | ---: | --- |
| 单值、数组受众，32 和 64 token 上限 | 2 | 两者均发出一次相同方法、目标、认证和 JSON 正文的请求，收到中文首段、尾段及 [DONE] |
| 仅站点受众、已撤销编号、错误编号前缀、错误服务商、已过期 | 5 | 双方拒绝，没有上游调用 |
| 更换模型、65 token、工具字段、关闭流式、系统消息、其他环境、附加查询 | 7 | 原版按这套测试配置转发，DevKey 在上游调用前拒绝 |
| 首段到达后写入撤销，再放行第二段 | 1 | 此配置下原版继续转发 HTTP 后续内容。DevKey 读取到更新后仅发送中断提示，没有后续文本或 [DONE] |

响应只比较可见文本、结束语义和 Cookie 隔离。DevKey 会重新构造事件，不保留完整上游字段。结果不适用于 WebSocket，也不代表线上撤销传播速度。模型生成与 Mac、手机的模型列表读取分开授权。

按下节准备环境，额外运行以下命令。两个参数依次为固定版本的可信上游目录和解压后的网关目录。

```sh
node checks/shipkey-edge.cjs /path/to/trusted/shipkey /path/to/unpacked/edge --stream
node checks/shipkey-edge.cjs /path/to/trusted/shipkey /path/to/unpacked/edge --stream-providers
```

## 11 组实时连接对照

[实时文本模式](../edge/REALTIME.md)与同版本上游接收相同的临时 sk1，受众包含完整 HTTPS 路径和固定模型查询。原版使用 GET 和 /v1/realtime 前缀，签名上限 120 秒。各实例均通过本地模拟服务商完成 WebSocket 握手，不接入真实账号。

| 测试 | 组数 | 结果 |
| --- | ---: | --- |
| 单值与数组受众，双向中文文本 | 2 | 双方目标、认证、用户输入和文本片段一致。DevKey 固定无会话、禁用工具，过滤元数据，完成后主动关闭 |
| 仅站点受众、已撤销编号、错误编号前缀、错误服务商、过期 | 5 | 双方拒绝，均未连接上游 |
| 其他环境或额外查询参数 | 2 | 上游在此配置下接受，DevKey 在握手前拒绝 |
| 请求更新会话 | 1 | 上游透传，DevKey 拒绝并关闭两端 |
| 空闲期间将授权编号加入撤销列表 | 1 | 双方都关闭两端。原版使用 1008，DevKey 使用 4003 |

为缩短测试时间，原版设置 WS_RECHECK_SECONDS 为 1、REVOCATION_MAX_STALE_SECONDS 为 2。前者控制连接复查，后者会缩短撤销列表缓存时间。DevKey 在空闲时每隔约 2 秒复核。内存 KV 不模拟多地区传播，这些结果不能当作线上撤销时延承诺。

```sh
node checks/shipkey-edge.cjs /path/to/trusted/shipkey /path/to/unpacked/edge --realtime
```

要保留原版撤销列表的默认缓存时间，把命令末尾改成 `--realtime-default-cache`。此时仍将原版连接复查间隔设置为 1 秒，以便单独观察缓存的影响。一次本地复测中，写入撤销记录后，原版约 61 秒才关闭连接。不能仅用连接复查间隔估算撤销传播速度。脚本会分别打印从写入开始至两端关闭的毫秒数。

## 签名密钥池的选取规则

[只读密钥池](../edge/POOL.md)使用 ShipKey v1 的签名信封和独立的 sk1 签发方。测试中的上游函数来自同一个固定版本。Worker 只使用固定环境、服务商、来源和独立的池配置签发公钥，且整份信封必须与管理员审查过的摘要相同。现有的单密钥模型列表实例没有自动切换到池模式。

| 检查范围 | 本地结果 |
| --- | --- |
| 原版 signPoolDocument、signGatewayToken 和 rankMembers 与 DevKey Worker | 140 次请求中 84 次各转发一次，模拟服务商收到的认证身份与预期一致，其余 56 次在上游调用前拒绝 |
| 配置变更、撤销中断和错误回复 | 转发后删除或替换信封、撤销授权、撤销快照回退、令牌到期或服务商密钥回显均不释放模型 ID。遇重定向、401 和 429 不重试 |
| 原版排序、Rust 预演和 Worker 实际请求头 | 用管理工具 pin 输出的十八份摘要配置九个服务商的生产及测试实例，72 次调用选择一致。此前的 96 组离线排序另计 |

按[管理工具说明](../deploy/pools/README.md#对照与限制)准备 CLI。以下命令仅连接本地模拟服务商。第一条从已核验的网关解压目录运行，第二条从 DevKey 源码根目录运行。

```sh
node check-pool.cjs /path/to/trusted/shipkey
node checks/shipkey-pools.cjs /path/to/trusted/shipkey /path/to/devkey-pools /path/to/unpacked/edge
```

只比较相同条件下的首选成员。当前 Worker 默认不选 paid，配置变更需要重新核实部署摘要，静态模式更新摘要需要重新部署。两种模式均不在同一次请求内换成员重试。两侧签发策略、可用额度、实际账户、KV 跨地区一致性与服务商费用均未通过该测试验证。

## D1 轮换

[独立热更新模式](../edge/REGISTRY.md)用 Rust 管理工具核对受信部署和签名摘要，生成只追加的 D1 SQL。在解压网关目录执行以下命令。脚本用原版签发函数生成 v1 与 sk1，再由 Rust CLI 生成发布和停用语句，交给本地 D1 和打包的 Worker。52 次请求中有 24 次向模拟服务商各转发一次。并发发布只接受一个后继，轮换、撤销和停用后会阻止释放在途响应。此项是 DevKey 管理流程的验证。原版的发布控制面和 Cloudflare 实际跨地区行为未参与。

```sh
node check-registry.cjs /path/to/trusted/shipkey /path/to/devkey-pools
```

## 后续请求跳过冷却成员

静态和 D1 模式均可按 [POOL.md](../edge/POOL.md#可选的成员冷却) 开启单实例冷却。在已核验的网关解包目录运行下列命令。使用 Node 24 和本地 Miniflare。

```sh
node check-cooldown.cjs /path/to/trusted/shipkey
```

原版 readVerdict、coolDown 和 rankMembers 负责预测排序。只允许与 DevKey 相同的非付费成员，按测试场景在 D1 版本变化时清空对照状态。共 66 次请求，56 次各转发一次，没有自动重放。另核对其中 56 次的原版选择与预期，包括没有可用成员时的拒绝。两个 56 的统计口径不同，原版对照跳过冷却开关关闭、无效和已撤销请求。并发场景里，较晚的密钥拒绝会使前一个未返回的成功响应也无法释放。

要逐项核对冷却时长，在 DevKey 源码根目录先运行 `cargo test --locked --manifest-path edge/Cargo.toml` 准备依赖，再运行下列命令。脚本会校验原版文件摘要，使用原版 readVerdict 生成模拟数据，在临时目录复制 Rust 网关及依赖源码，使用锁文件离线编译单项集成测试。运行结束清理临时目录。无需服务商凭据。

```sh
node checks/shipkey-verdicts.cjs /path/to/trusted/shipkey
```

240 个样本的冷却时长或无冷却判定一致。包含三个固定时间点上 8 个状态码与 8 种错误正文的组合，以及 48 组 Retry-After 和重置时间用例。这里核对的是冷却判定，不包含 HTTP 实际请求。

DevKey 限制错误正文前缀和等待时间，日期解析只接受规定格式，且冷却按部署、整份签名配置与槽位隔离。原版按池名和成员名保存状态。配置轮换、限时读取或边界输入可能产生不同结果，未实现跨实例共享。没有接入真实服务商或测试计费行为。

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

## 独立重编检查

先按照[独立包校验](../edge/README.md#独立包校验)核对可信仓库、工作流、完整提交号及 ZIP 和内层文件的摘要。再按[源码构建](../edge/README.md#源码构建与上游对照)准备工具。以下示例使用 Linux x86_64、Rust 1.100.1、worker-build 0.9.0、Python 3.10 或更高版本。比较工具只读取文件，不执行任一方的 Worker。它不验证签名，也不能代替来源和归档摘要核验。

从 [32236ef](https://github.com/ZhichengHuang/DevKey/commit/32236eff9a86af5d2f1783e0e360202fccbd4b83) 起，网关打包和第二次独立构建都使用 [rebuild.sh](../edge/rebuild.sh)。脚本新建一个 Cargo 工作区，确保三个本地包的路径位于工作区内，统一依赖缓存的路径前缀，核实 Rust 版本和锁文件。使用新的编译目标目录，保留所有标准段和名称段。原版独立网关 ZIP 可按包内 README.md 的命令用 cmp 逐字节核对。

### 从整包复核

在可信的 Linux x86_64 环境中安装 Bash、GNU coreutils、Python 3.11 或更高版本，按上述源码构建步骤准备 Rust、wasm32-unknown-unknown 和 worker-build。只复编不需要安装 Wrangler 和 Miniflare。初次运行可能下载依赖。请先从可信来源核实仓库、提交、工作流和归档摘要。进入包含 BUILDS 的 DevKey 目录后运行以下命令。

```sh
(
  set -eu
  sha256sum --check --quiet SHA256SUMS
  work=$(mktemp -d)
  bash source/checks/rebuild-edge-kit.sh "$work/rebuilt"
)
```

[整包检查](../checks/rebuild-edge-kit.sh)先读取 BUILDS 的网关提交，核对 ZIP 文件名清单、配置、源码、迁移和各项摘要，再从 source 目录全新构建。它将 index.js、index_bg.wasm 和 package.json 直接和 ZIP 中的对应字节比较，任何一个字节变化都会失败。不会执行 ZIP 内的 JavaScript。检查还在内存中分别改动这三个文件并重算清单，要求三次替换都能被拒绝。GitHub 整包任务执行相同的检查。出现差异时保留构建日志、工具版本和两份产物，不要手改摘要或发布。

这个检查不能证明源码或工具链可信。请独立验证来源，特别是不要从未核验的压缩包里运行脚本。Mac、iPhone 模拟器和账号服务各有自己的构建流程，不在此字节对照范围。

### 新构建的复测

[32236ef 的 GitHub 任务](https://github.com/ZhichengHuang/DevKey/actions/runs/49083003953)中两次独立构建和另一台 Linux 主机的独立重编结果逐字节一致。Wasm SHA-256 为 `8aae0e6394233d858be1c51f178050e6a557106767b7b343972cca80467d0779`。本机使用相同的 Git 提交执行 package.sh，得到的 DevKey-edge.zip 与 GitHub 构件内的网关 ZIP 逐字节一致，SHA-256 为 `18a22da4265634141c2c367f6ff8ee8904918d10b42c5eaab8bf888a4b9e21b4`。其他提交或工具链应重新核对。

### 旧构件的诊断

在仓库根目录运行。示例指向首个通过云端验证的网关提交。换用其他构件时，请独立核实对应的完整提交和工具版本。将 unpacked 改为已核验的解包目录。

```sh
(
  set -eu -o pipefail
  rev=a5f2f0cc5ae1f76d3f67002d01146beb4d0c3d6c
  unpacked=/path/to/unpacked/edge
  test "$(cat "$unpacked/REVISION")" = "$rev"
  work=$(mktemp -d)
  git archive "$rev" edge gateway protocol LICENSE | tar -xf - -C "$work"
  (
    cd "$work/edge"
    export CARGO_TARGET_DIR="$work/target"
    export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS="--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/home/runner/.cargo"
    cargo metadata --format-version 1 --locked >/dev/null
    worker-build --release --no-opt
  )
  python3 -I checks/edge-rebuild.py --self-test
  python3 -I checks/edge-rebuild.py "$unpacked" "$work/edge"
)
```

编译器会将 Cargo 注册表路径写入模块。上面的路径映射使本机注册表路径与 GitHub 运行器一致，不修改源文件或已生成的二进制。比较脚本要求 index.js 和 package.json 逐字节一致，逐段检查整个 Wasm 文件。只有 name 自定义段中 devkey_edge 和 devkey_gateway 的同位置、同名且一一对应的 16 位十六进制构建标识允许不同。代码、数据、其他段或其余名称变化均失败。请同时查看脚本输出的两份 Wasm 摘要，核对属于完全一致还是仅有标识差异。后者不能表述为二进制完全相同。

### 比较未通过时

构建目录和工具链会影响 Rust 的标识与链接顺序。对 a5f2f0c 使用两份全新目录，第一次重编与 GitHub 构件只在 name 段的 95 处标识不同。第二次重编有四个格式化函数的排列顺序发生变化，标准段 3、9、10 也不同，比较器拒绝通过。相同目录重复构建的结果不能保证跨目录重编时得到同一摘要。

如果脚本报告标准段差异，请保留两份文件和摘要，独立复查工具链、锁文件、构建参数和来源。不要通过删除段、修改二进制或更改校验值强制通过。隔离功能测试和字节比较分别记录，需要完全一致的场合应暂停发布。

### 手机签名版本的复测

[3b819ea 的 GitHub 构件](https://github.com/ZhichengHuang/DevKey/actions/runs/49076857580)与独立临时目录重编结果未通过逐字节对照。GitHub 的 index_bg.wasm 摘要为 `405727d22919dfa41e843a406a4347ed22aa0240337464d7acf38e1b68c01824`，本次重编结果为 `9a86aac58b1d1ff22872bc0fd245e0ae5f3283d1206304382e336afe79ed29b2`。两者的 index.js 和 package.json 相同，Wasm 标准段 3、7、9、10、11 以及一个自定义段有差异。尚未证实模块等价。

两个构件各自通过了 58 次本地 D1 手机模式请求、100 次上游签发与撤销请求和 32 组双网关对照。另外分别运行了[双用户登记演练](../deploy/catalog/README.md#离线复测)，另一台手机无法代签，退役一个绑定不影响另一个。测试使用临时身份和模拟服务商。验证包保留经过工作流检查的原始 ZIP，未用本地重编结果替换。

### 文本流版本的复测

[5972048 的 GitHub 构件](https://github.com/ZhichengHuang/DevKey/actions/runs/49079700837)与独立临时目录重编结果的 index.js 和 package.json 相同。GitHub 的 index_bg.wasm SHA-256 为 `41c50ef92763f63a78c29a974b7796af0cc6762d037d66ad030b61c601f8c8f2`，临时目录的为 `d74be3a9cbc88529609189396e4361b7d41ae0b6e0245d206721eb8cd6dc3245`。Wasm 标准段 3、9、10、11 和一个自定义段有差异，逐字节检查未通过。验证包使用 GitHub 构件。两份模块各自执行了 42 次使用上游签发令牌的流式请求和 15 组双网关流式对照。功能样本一致不等于模块已证明等价。

### 从 DevKey 账号服务签发，到 ShipKey 验签

[公开的 ShipKey 对照工作流](https://github.com/ZhichengHuang/DevKey/actions/workflows/shipkey-compatibility.yml)从固定的上游提交取出网关和签发器源码，在 Ubuntu 上构建两个 Rust Worker 和密钥池工具。工作流仅使用本地运行时、临时密钥和模拟服务商，逐项检查验签、模型目录、流式文本、实时文本、密钥池与冷却时间。成功表示测试结果符合已记录的差异，不能推断所有请求行为相同。

验签对照会核实上游 token.ts 和本地 cloud/check-grants.cjs 的 SHA-256。后者包含手机按编号查找、撤回和领取竞争。更新测试文件时，请先审阅改动，确认签发及验证逻辑符合预期，再在同一提交更新 checks/shipkey-issuer.py 中对应的摘要和请求数。每个服务商必须分别完成七项验签对照与 123 次本地账号及模型授权请求。另用独立 D1 检查 closed、approved、open 三种注册策略，确认查询不消费批准、不创建会话。摘要变化、重复输出或缺少完成记录都会导致复测失败。

在受信的源码根目录用 Node 24、Python 3 和 miniflare@5.20261208.1 复测。先按[签发客户端](../deploy/grant/README.md#在本地复测)安装运行时并导出 NODE_PATH，核实两个 Worker 目录来源。测试会执行两份编译产物及 SHA-256 固定的上游 token.ts。使用临时密钥、回环 D1、KV 和模拟服务商。

```bash
python3 -I checks/shipkey-issuer.py /path/to/trusted/shipkey "$ACCOUNTS_DIR" "$EDGE_DIR"
```

原版 5f0f7d6 的 verifyGrantToken 对九家服务商各执行 7 项核对，共 63 项。正常令牌可验证，来源由密钥规则指定。只给域名的受众、错误编号前缀、另一把公钥、到期和签名后更改环境均被拒绝。服务商规则不相交时原版返回空权限列表。在 DevKey 网关中，八种配置都只访问一次对应的模拟服务商，写入撤销快照后再次请求返回 403。对照只涵盖原版验签函数，完整路径需配置为受众，仍须在网关单独限制方法和 URL。

### 账号会话与撤销

[上游发布器](https://github.com/chekusu/shipkey/blob/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/packages/issuer/src/revoked-store.ts)会在撤销和定时任务中更新共享存储，并再次读取数据库处理并发变化。原版 sk1 和 KV 协议仍适用于配置了快照的网关。DevKey 的[账号实时检查](../edge/LIVE.md)为本站测试池提供另一条部署路径，使用 Cloudflare 的私有服务绑定。在准入、转发前、交付前分别核实签发记录和批准会话。私有服务也会按本站注册规则用两把登记公钥复算账号及客户端 ID，发现错配时拒绝读取。无需向状态服务提交可用令牌，也不会在查询失败时切换信任源。

OpenAI、Anthropic 和两种池组合共运行 156 次隔离请求，产生 216 次私有状态检查和 44 次模拟服务商请求。这些数字包含转发中途撤销或替换登记公钥的情况。服务商已经收到请求，客户端只收到拒绝结果。额外七家执行 `node check-live.cjs --providers`，两种池合计 630 次请求、812 次私有检查、182 次模拟转发，另核查错误受众、混合凭据、回显密钥和无效页面。另按[签发客户端指南](../deploy/grant/README.md#在本地复测)执行 --live，使用同一隔离 workerd 中三个独立的 Worker、四份账号迁移和新增索引。测试核实其他账号退出不影响持有人，撤销同一用户的另一个会话也不会撤销批准会话，定向退出批准会话后仍在有效期内的 sk1 无法继续读取。

上述私有账号状态服务只支持直接绑定本站测试授权的模型读取。没有验证第三方网关对这类私有查询的支持，原版快照模式的传播和刷新仍需独立管理。

### 单笔计费与实例暂停

[私有计费网关](../deploy/grant/REVIEWED.md#私有网关实时撤销)另提供 d1-live。上游通过签发方刷新 KV 发布撤销集合，这个模式由专用 D1 在核销票据的同一条 SQL 中核实实例状态、版本和票据。它保留最长 60 秒的 sk1，并在流式交付期间重新查询。使用单独的签发密钥、私有服务绑定和模型范围。没有导入上游的 KV，也不改变普通只读、直连或实时 WebSocket 网关的撤销来源。

运行配套指南的 --reviewed。17 组实时控制与配置测试覆盖五家模拟服务商、空表、缺表、错误目标、状态异常、误绑 KV、无效设置、暂停、单笔封禁和中途变更。live-midstream 由测试签发方直接连接隔离网关，在收到首段后写入封禁，再释放第二段。只允许中断错误，不得返回后续正文和完成标记。真实账号服务仍会缓冲并核验完整结果。

### 平台凭证的 OAuth 兑换对照

上述 checks/shipkey-issuer.py 还会执行 [30 组兑换测试](../checks/shipkey-oauth.cjs)。用同版本 Node 24 与 Miniflare 依赖，单独运行可执行 `node checks/shipkey-oauth.cjs /path/to/trusted/shipkey "$ACCOUNTS_DIR"`。脚本核对固定版 wag.ts 和 crypto.ts 的 SHA-256。以本地临时密钥分别生成 ES256、EdDSA 断言，通过原版 WagServer.token 和新账号 Worker 的 HTTP 路径在隔离 D1 上核实。JWKS 均来自测试内存。默认使用各自支持的资源，另交叉测试站点根地址和模型申请地址。

每行 Exchange 的两位结果依次代表 ShipKey、DevKey，1 为接受。双方均接受 4 组、均拒绝 16 组、仅原版接受 8 组、仅 DevKey 接受 2 组。原版还接受根受众、较长期限、额外昵称以及根资源。DevKey 只接受明确的模型列表申请资源。两种实现的令牌不互通。此项不验证真实平台或手机。手机审批、兑换后撤销与一次性消费另由 deploy/grant/check.cjs 的 --recovery 在隔离环境验证。
