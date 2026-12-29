# 自托管账号服务

这个 Rust Worker 在 D1 登记公钥并管理短期登录会话。每个部署使用独立数据库和 HTTPS 域名。iPhone 首次复制本站账号 ID 或注册时在 Secure Enclave 中为该域名单独生成账号密钥，以生物识别确认签名。账号密钥与 Mac 读取、审批密钥分开。用户无需注册也可使用[手机与 Mac 直连](../docs/bridge.md)。

## 直接使用预编译包

打开[账号服务工作流](https://github.com/ZhichengHuang/DevKey/actions/workflows/accounts.yml)，选择所需提交对应的成功运行，下载 DevKey-accounts 构件，解开外层压缩包。用 SHA256SUMS 核对内部的 DevKey-accounts.zip，解压后按照[预编译部署说明](PACKAGE.md)操作。安装端只需 Node.js 24、npm 和 Wrangler，无需 Rust。包内模板默认关闭注册，不含部署凭据。每次运行的构件保留 7 天，过期后维护者可重新运行工作流。

## 自动化验证

[账号服务工作流](https://github.com/ZhichengHuang/DevKey/actions/workflows/accounts.yml)在隔离的 Linux 运行器上先构建 Rust Worker，在空目录解压预编译包，验证每个文件摘要、默认设置和 Wrangler 部署预检，再用解压后的 Worker、本地 HTTPS 和临时 D1 执行迁移与注册测试。它验证两个不同密钥对应不同账号、重复注册的幂等性、禁用账号无法重新激活、关闭注册后现有账号仍可验证，以及错误签名、格式与请求大小限制。它还验证单次登录证明、防止跨账号查询、退出单个或所有会话、过期、账号停用和重新启用后的旧会话失效。工作流还会导出包含两个账号和三个有效会话的本地快照，导入全新的隔离数据库，核对迁移和触发器、模拟追加停用、清除待注册批准、撤销旧会话并重新验证账号状态。可以从 GitHub Actions 手动运行，无需 Cloudflare 凭据。测试不会部署到公网，不覆盖真实 DNS、WAF 或生产 D1。

## 从源码复核账号包

以下操作在可信 Linux x86_64 上运行，只需公开源码和构建工具。先核对提交与工作流来源。若下载的是完整开发验证包，按包内 START-HERE.md 的「从整包源码重编账号服务」执行。

单独下载账号服务时，先用外层 SHA256SUMS 校验内部 DevKey-accounts.zip，再从 GitHub 核对对应的完整提交号。在一份干净、可信且与该组件同一提交的源码根目录执行。依赖 Rust 1.100.1、worker-build 0.9.0、Bash、GNU coreutils 和 Info-ZIP。首次安装需要联网。

```bash
rustup toolchain install 1.100.1 --profile minimal --target wasm32-unknown-unknown
export RUSTUP_TOOLCHAIN=1.100.1
cargo install --locked worker-build --version 0.9.0
work=$(mktemp -d)
revision=$(git rev-parse HEAD)
bash cloud/rebuild.sh "$work/fresh" "$revision" "$(git show -s --format=%ct HEAD)"
cmp /path/to/DevKey-accounts.zip "$work/fresh/out/DevKey-accounts.zip"
```

构建脚本在新目录中复制编译所需文件，以锁文件核对依赖，将 Cargo 注册表路径统一为 /cargo。第三个参数指定 Git 提交时间，用于复现归档时间。它不验证调用方传入的提交号和本地源码是否一致。脚本不会加载本地开发配置、登录 Cloudflare 或运行包内的代码。若有差异，请停止发布，核对源码、工具版本和构建路径。旧版归档没有统一 Cargo 路径，请使用同版构建说明。

## 本地验证

安装 Rust、worker-build 0.9.0 和 Wrangler 4。在 cloud 目录下执行以下命令。wrangler.local.toml 只用于本机回环地址，使用测试库和虚构的 D1 ID，不要部署它。

```sh
rustup target add wasm32-unknown-unknown
cargo install --locked worker-build --version 0.9.0
cargo test --locked
wrangler d1 migrations apply devkey-accounts-local --config wrangler.local.toml --local
wrangler dev --config wrangler.local.toml --local --local-protocol https --ip 127.0.0.1 --port 8989
```

另开终端进入 cloud 目录，生成只对这台本机开发服务有效的临时签名。下面的证书例外仅用于当前自签名的回环测试服务。

```sh
proof="$(cargo run --locked --quiet --example local-proof)"
curl --noproxy '*' --insecure --json "$proof" https://127.0.0.1:8989/v1/register
```

90 秒内重复提交同一份 proof，应得到同一个 account_id，数据库中只有一行。重新运行示例会生成新密钥。将本地配置的 REGISTRATION 改成 closed 后，已有账号仍可验证，新公钥返回 403。将测试库中相应账号的 disabled 改为 1 后，重复请求也不能重新启用它。测试完请还原本地配置。

## 独立部署

1. 选择账号专用域名，例如 accounts.example.com。不要与 Mac 的桥接域名混用。用自己的 Cloudflare 账户创建新的 D1 数据库。已有实例升级前先备份数据库。
2. 复制 wrangler.example.toml 为 wrangler.toml。填写 database_id，将 AUDIENCE 设置成精确 HTTPS 来源，例如 `https://accounts.example.com`，不带路径或尾部斜杠。按需修改 Worker 和数据库名称。保留 REGISTRATION 为 closed。
3. 在 wrangler.toml 顶部的第一个表之前设置独立自定义域名，例如 `routes = [{ pattern = "accounts.example.com", custom_domain = true }]`。确认域名归属、可用性和 DNS 变化。
4. 执行 `wrangler deploy --dry-run` 检查构建和绑定。上线时对选定的远程数据库运行 `wrangler d1 migrations apply devkey-accounts --remote` 后再执行 `wrangler deploy`。这些命令会修改你的云端资源。
5. 仅放行下表列出的 HTTPS POST 路径。配置速率限制和异常请求告警，禁止记录请求体、Authorization 头和完整请求转储，禁用缓存和重定向。准备好停用账号、处理滥用和恢复数据的流程后，如需逐个接纳用户，将 REGISTRATION 改为 approved 并重新部署。
6. 使用已签名的 iPhone 测试包，在「独立部署账号设置」中输入账号域名，或用管理员[离线生成的站点链接或二维码](../deploy/admin/README.md#离线分享站点地址)，通过可信渠道核对完整域名和核对码后再填入。首次按下文取得批准后选择「注册并登录」，已有本站密钥的用户选择「登录已有账号」。手机按本地公钥和部署来源计算账号 ID，拒绝不匹配的回复。真机登录仍需验证。

## 注册策略

默认 `closed` 和未识别的设置都拒绝新账号。`approved` 允许管理员在私有 D1 中为指定站点的账号 ID 限时批准注册，`open` 向公众开放。已有账号的登录与停用规则不变。切回 closed 时，尚未使用的批准仍保存在数据库中，恢复 approved 前请清理。

在手机上点「复制本站账号 ID」即可离线获取公开 ID。管理员核对身份、域名和 43 位 ID 后，按[控制台操作步骤](PACKAGE.md#按账号批准注册)放行。服务端只用验签得到的 ID 查询批准，两个注册入口共用一条带时间条件的写入语句。新账号创建与批准删除由同一个数据库事务完成。工作流验证了未批准、过期、停用、重复提交、关闭注册、未知模式和普通登录等情形。换机后需要新账号和单独的 Mac 配对。

## 注册和登录限流

新版本需要 Cloudflare Workers 的 `AUTH_LIMIT` 绑定。首次部署请保留模板中的 `[[ratelimits]]` 表。已有实例升级时，将该表复制到实际部署配置，为同一账户下的每个独立环境选择未占用的数字 namespace_id。在使用 Wrangler 命名环境时，请为每个环境显式配置相应绑定。缺少绑定、限流服务不可用或没有可解析的 Cloudflare 来源地址时，注册与登录返回 503。已存在会话的查询和退出仍可使用。

- `/v1/register` 和 `/v1/session` 共用额度，在解析正文、签名验证和访问 D1 前检查。模板按每个 Cloudflare 节点、每个站点和来源网络设置每 60 秒 30 次，含格式错误和失败的登录尝试。计数为边缘近似值，无法保证全网严格上限。
- 使用 Cloudflare 提供的 CF-Connecting-IP。IPv4 按单一地址，IPv6 按 /64 网络前缀，IPv4 映射地址与原始 IPv4 共用计数。限流键是站点和地址范围的 SHA-256 摘要，D1 不保存来源地址。摘要不提供匿名性。共用 NAT 或移动网络的用户可能互相影响。按预发布流量调整阈值，另行配置 WAF、告警及其他接口的流量保护。
- 超限响应为 429，包含 Retry-After 60 与 Cache-Control no-store。iPhone 会提示等待 60 秒，期间同一站点再次尝试登录会先显示剩余时间，不自动重发签名。等待状态只保留在本次应用运行中。退出及退出全部会话不使用登录额度，Mac 审批也不依赖账号限流器。
- 工作流额外在独立本地数据库使用每分钟 2 次的测试配置，验证两条路径共用计数、超限后原会话仍能退出，以及绑定缺失时拒绝新登录。请在预发布域名单独验证边缘行为与实际网络下的误限情况。

## 登录与退出

授权服务与账号服务互相独立。退出账号不会撤销 Mac 的手机配对，也不会结束 Codex 任务。丢失手机时请同时按[设备撤销说明](../docs/devices.md)处理，并让该部署的管理员停用账号。

| HTTPS POST 路径 | 输入 | 结果 |
| --- | --- | --- |
| `/v1/register` | 兼容原注册签名 | 注册或核对账号 ID，不发放会话 |
| `/v1/session` | 包含站点、意图与会话摘要的登录签名 | 返回账号 ID、绝对到期时间和当前账号的有效会话数 |
| `/v1/me` | Bearer 凭据与请求体 `{}` | 重新检查当前账号状态，不续期 |
| `/v1/sessions` | Bearer 凭据与 `{}` 或下文的分页参数 | 返回当前会话、有效总数和每页至多 6 个其他会话 |
| `/v1/revoke-session` | Bearer 凭据与 `{"session_id":"完整的目标编号"}`，较早页另附 `cursor` | 撤销所选页的一个其他会话，返回最新首页。较早页另有退出回执 |
| `/v1/logout-others` | Bearer 凭据与请求体 `{}` | 保留当前会话，撤销全部其他会话，返回更新后的列表 |
| `/v1/logout` | 同上 | 仅撤销当前会话 |
| `/v1/logout-all` | 同上 | 撤销该账号所有现存会话，手机端要求再次确认 |

- 请求须有 Content-Length，正文限 1 至 2048 字节，不接受压缩正文或查询参数。账号读写接口从当前会话确定所有者，不接受其他账号 ID。服务端返回 `Cache-Control: no-store`。客户端禁止跳转和缓存，始终向认证时确定的站点发送会话请求。
- iPhone 为每次登录生成独立的 32 字节随机值，以无填充 Base64URL 表示。登录证明只包含该值的站点专用 SHA-256 摘要、标准 Base64 未压缩 P-256 公钥、Unix 秒、是否注册及 Base64 DER 签名。签名输入以 [Rust 实现](src/lib.rs)为准。签名时钟容差为 90 秒。已有账号在关闭注册后仍可登录，单纯登录不会创建新账号。
- 每份有效登录证明仅能建立一次会话。通过 HTTPS 访问会话接口时，原始随机值作为 Bearer 凭据发送。凭据持有者可读取该账号的会话状态及注销会话。D1 只保存凭据摘要。账号 ID、摘要或登录签名均不能当作 Bearer 凭据。
- 会话 15 分钟后失效。手机仅在内存保留凭据，彻底退出应用需要重新登录，单纯收起面板不会退出。「退出登录」和「退出所有会话」请求失败时本机仍清除凭据，服务端可能保持会话直至到期。可重新登录，选择「退出所有会话」。如果原会话已失效，退出所有会话也需重新登录后再确认。
- 关闭注册只禁止新用户加入。要停用单个账号，将对应 accounts 行的 disabled 更新为 1。数据库触发器会撤销该账号现存会话，重新启用时不会恢复旧会话。每次成功创建会话会清理最多 100 个过期记录，未清理的过期会话仍会被拒绝。

## 管理其他会话

在 iPhone 上登录后点「查看其他会话」。列表按登录时间从新到旧展示，每页显示当前会话和最多六个其他会话的短码、查询时剩余时间及数量。一次登录对应一个短码，同一部手机可能有多个。列表不提供 IP、设备名称、凭据或凭据摘要。短码取自站点专用的 128 位会话编号的前八位，不能用来登录。若短码在本次翻页中重复或当前身份、有效期不符，客户端会拒绝显示该页。

- 点「查看更早的会话」逐页查看，点「查看其他会话」回到最新首页。翻页或刷新会取消待确认的选择。切到后台会隐藏列表，回来后需要重新查询。

- 点「退出」及对应短码，核对后再点「确认退出」。切换目标需重新确认。客户端发送完整的 22 位编号，Worker 在更新时检查账号仍然启用、双方会话均有效且属于同一账号，排除当前会话。目标已经退出、超出当前列表或属于其他账号时返回 409，不披露目标状态。
- 点「退出其他会话」并确认，会撤销执行时该账号的所有其他有效会话，包括未显示的会话和查看后新增的会话。若只想退出自己，请用「退出登录」。要连当前会话一起撤销，请选「退出所有会话」并确认。
- 查看或退出其他会话时若返回 403，客户端清除本机登录。发生超时、409 或响应无法核实时，旧列表会清空，当前凭据保留至失效。重新点「查看其他会话」确认结果，客户端不会自动重试。上述操作均不续期。
- 请先应用 0004_catalog_grants.sql 迁移。先部署新版 Worker 并放行新增的三个 POST 路径，再更新手机。旧 Worker 对新增路径返回 404，可继续用原有刷新和退出操作。

### 较早的登录会话

已有上述接口的站点先升级账号 Worker，再更新手机。分页复用现有路径和数据表。旧客户端仍能读取首页。旧 Worker 不支持翻页，新手机会提示核对版本，不会退回批量退出。

1. 用 `{}` 查询首页。还有未显示的条目时，用以下对象作为下一次 `POST /v1/sessions` 的完整正文。用本次查询的实际值替换示例，`current` 为当前登录的完整编号，`after` 为上一页最后一条其他登录的完整编号。`offset` 是已查看的其他登录数，必须为 6 的正整数倍。`total` 是包含当前登录的有效总数。

   ```json
   {"current":"AAAAAAAAAAAAAAAAAAAAAA","after":"AQEBAQEBAQEBAQEBAQEBAQ","offset":6,"total":14}
   ```

2. 续页响应包含原样的 `cursor` 和与首页相同结构的 `inventory`。要单独退出该页中的登录，向 `/v1/revoke-session` 发送目标的 `session_id` 和该页的 `cursor` 对象。成功响应的 `removed` 必须与请求完整一致，`inventory` 为新的首页。手机不会仅凭首页没有目标短码就判定退出成功。
3. 每次查询和选择都核对当前登录、总数和上一页末条的位置。参数不合法返回 400，登录失效返回 403，页面边界或选择失效返回 409。各次查询读取当时仍有效的会话，不能保证跨页数据完全不变。发生并发登录或过期时，请从首页重新核对。

## 管理云端客户端

模型列表测试站点可单独启用 [iPhone 管理本站全部云端客户端](../deploy/grant/README.md#在-iphone-管理本站全部云端客户端)。`GRANT_CLIENT_MANAGERS` 与邀请名单相互独立。只允许本人核对自己的登记，撤销另需账号签名。登录会话和 Mac 配对保持不变。

## 升级与恢复

保留原有 AUDIENCE、数据库和迁移历史。先备份 D1，在预发布实例验证 0001 至 0004 迁移后，按顺序为线上数据库补齐[会话迁移](migrations/0002_sessions.sql)、[注册批准迁移](migrations/0003_registration_approvals.sql)和[模型申请迁移](migrations/0004_catalog_grants.sql)，再发布新 Worker，最后升级手机端。旧客户端仍可使用原注册接口。回滚 Worker 前先暂停流量、清空注册批准并撤销全部会话，保留向后兼容的表及触发器。恢复 D1 备份时不要恢复会话访问权。按[恢复演练](PACKAGE.md#备份恢复演练)核对停用清单、清空注册批准、撤销会话并等待旧签名失效。

该版本不提供账号找回、跨设备同步或云端 Mac 审批。生物识别变更、丢失设备或更换 Bundle ID 可能导致账号密钥不可用。正式开放注册前需完成恢复方案、限流、密钥轮换和独立域名实测。

## 云端签发测试池模型列表授权

[独立配置与恢复边界](PACKAGE.md#可选的云端模型列表签发)。功能关闭时无需签发密钥，默认模板保持关闭。启用后，客户端使用独立登记的 P-256 公钥发起申请。账号会话只能查看自己的待办。iPhone 使用本站账号密钥签署申请、会话短标识和决定。领取时按口令承诺、站点、客户端、账号、资源、有效会话和截止时间原子消费。每个账号和客户端组合最多保留一行，数据库只保存公开标识、承诺摘要及决策状态，不存原始领取口令或签发令牌。

在源码根目录按 edge/README.md 准备 Node 24、Miniflare 和 NODE_PATH。先核验两个独立解包目录，然后运行以下命令。省略最后一个目录时仅检查账号服务。

```sh
node cloud/check-grants.cjs /path/to/unpacked/accounts /path/to/unpacked/edge
```

本地测试使用临时 P-256 和 Ed25519 密钥。123 次请求覆盖[多台客户端按编号查找与歧义拒绝](../deploy/grant/README.md#按编号查找待批申请)、撤回与领取竞争、回执隔离、跨账号访问、会话替换、决定篡改、并发领取、重复申请、拒绝、设备撤销、退出、停用和到期。另核对默认关闭，并可接入打包的 Rust 网关和模拟服务商，验证一次实际 sk1 读取和后续撤销。未自动维护网关撤销数据。

可选[一次性登记码](../deploy/grant/README.md#一次性登记码)允许管理员为指定账号和路由临时开放一台设备登记。默认关闭，需单独建表。设备登记与每次模型读取审批分开执行。

## 核对尚未领取的批准

[找回未领取的模型列表授权](../deploy/grant/README.md#找回未领取的模型列表授权)沿用 POST /v1/grants/next。请求带本次登录、独立随机数 unclaimed_nonce 和翻页位置。每页最多 6 笔，限同一审批会话、当前签发目标和仍有效的客户端。原登录失效时拒绝查询。列表不含令牌，撤回仍通过单笔 status 接口确认。

check-grants.cjs 另发 19 次请求，验证不同账号和同账号不同登录之间的隔离、翻页边界、领取与撤回后的可见性及非法请求拒绝。

已启用单次计费生成的站点还可[找回未领取的计费批准](../deploy/grant/REVIEWED.md#找回未领取的计费批准)。通过 POST /v1/streams/next 单独查询，原登录可查看计费权限仍有效、已批准且尚未领取的申请。服务端仅选取元数据，不会返回正文、原模型、资源摘要或签发目标。撤回沿用 POST /v1/streams/status。

## 云端模型列表的目标

每套签发配置只选一家。GRANT_PROVIDER、网关和状态服务的 PROVIDER、池文档及客户端的 provider 应完全相同。可选 openai、anthropic、deepseek、xai、openrouter、gemini、elevenlabs、ark 和 fish。审批与票据固定完整 HTTPS 地址，路径为 `/<provider>/v1/models`，Gemini 使用 `/gemini/v1beta/models`，火山方舟 Ark 使用 `/ark/api/v3/models`，固定北京区域。Fish Audio 使用 `/fish/model`，只返回公开语音模型编号。配置更换时先停签并停用旧入口，等待旧授权失效，重新核验网关、签发公钥和池的专属绑定。客户端和手机均需使用支持该服务商的版本。只支持读取第一页。配置详情见同版本网关包 README.md 和 LIVE.md。

## iPhone 单次计费生成

私有网关及 [独立授权流程](../deploy/grant/REVIEWED.md) 默认停用。普通迁移不创建 [计费审批表](review-schema.sql)。开发预览仅允许受控测试文字，账号 Worker 能看到待审正文，用独立的 REVIEW_STORE_KEY 加密后写入 D1。原审批会话可以撤回未领取的批准。仅专用模板带过期清理任务，须核查触发记录及备份留存。签名覆盖原文、模型、输出上限和站点。客户端只接收核验后的完整结果。不得重试未收到结果的申请，服务商可能已计费。

专用测试站点可按[平台工作负载断言](../deploy/grant/README.md#平台工作负载断言)将申请限制为单一设备和单一平台主体。默认关闭，需单独配置公钥及防重放表。

## 可选的专用 OAuth 令牌端点

仅在独立的模型列表测试站点使用。按同版 devkey-grant 的 GRANT.md「一次性 OAuth 兑换」配置 catalog-oauth-test。使用上节相同的 GRANT_WAG 和防重放表。仅额外开放 POST /oauth/token、GET /.well-known/oauth-authorization-server 和 GET /.well-known/oauth-protected-resource/v1/grants/request。令牌只能配合登记设备的签名提交一笔手机待批申请。平台断言必须指向该站点的 /oauth/token，不能复用直接提交的断言。不支持原版 skwa1、自动刷新或远程 MCP。勿记录请求正文、响应正文或认证头。切换前须先处理未结束的授权记录，勿清空防重放表。
