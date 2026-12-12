# 自托管账号服务

这个 Rust Worker 在 D1 登记公钥并管理短期登录会话。每个部署使用独立数据库和 HTTPS 域名。iPhone 首次复制本站账号 ID 或注册时在 Secure Enclave 中为该域名单独生成账号密钥，以生物识别确认签名。账号密钥与 Mac 读取、审批密钥分开。用户无需注册也可使用[手机与 Mac 直连](../docs/bridge.md)。

## 直接使用预编译包

打开[账号服务工作流](https://github.com/ZhichengHuang/DevKey/actions/workflows/accounts.yml)，选择所需提交对应的成功运行，下载 DevKey-accounts 构件，解开外层压缩包。用 SHA256SUMS 核对内部的 DevKey-accounts.zip，解压后按照[预编译部署说明](PACKAGE.md)操作。安装端只需 Node.js 24、npm 和 Wrangler，无需 Rust。包内模板默认关闭注册，不含部署凭据。每次运行的构件保留 7 天，过期后维护者可重新运行工作流。

## 自动化验证

[账号服务工作流](https://github.com/ZhichengHuang/DevKey/actions/workflows/accounts.yml)在隔离的 Linux 运行器上先构建 Rust Worker，在空目录解压预编译包，验证每个文件摘要、默认设置和 Wrangler 部署预检，再用解压后的 Worker、本地 HTTPS 和临时 D1 执行迁移与注册测试。它验证两个不同密钥对应不同账号、重复注册的幂等性、禁用账号无法重新激活、关闭注册后现有账号仍可验证，以及错误签名、格式与请求大小限制。它还验证单次登录证明、防止跨账号查询、退出单个或所有会话、过期、账号停用和重新启用后的旧会话失效。工作流还会导出包含两个账号和三个有效会话的本地快照，导入全新的隔离数据库，核对迁移和触发器、模拟追加停用、清除待注册批准、撤销旧会话并重新验证账号状态。可以从 GitHub Actions 手动运行，无需 Cloudflare 凭据。测试不会部署到公网，不覆盖真实 DNS、WAF 或生产 D1。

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
6. 使用已签名的 iPhone 测试包，在「独立部署账号设置」中输入账号域名。首次按下文取得批准后选择「注册并登录」，已有本站密钥的用户选择「登录已有账号」。手机按本地公钥和部署来源计算账号 ID，拒绝不匹配的回复。真机登录仍需验证。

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
| `/v1/logout` | 同上 | 仅撤销当前会话 |
| `/v1/logout-all` | 同上 | 撤销该账号所有现存会话，手机端要求再次确认 |

- 请求须有 Content-Length，正文限 1 至 2048 字节，不接受压缩正文或查询参数。账号读写接口从当前会话确定所有者，不接受其他账号 ID。服务端返回 `Cache-Control: no-store`。客户端禁止跳转和缓存，始终向认证时确定的站点发送会话请求。
- iPhone 为每次登录生成独立的 32 字节随机值，以无填充 Base64URL 表示。登录证明只包含该值的站点专用 SHA-256 摘要、标准 Base64 未压缩 P-256 公钥、Unix 秒、是否注册及 Base64 DER 签名。签名输入以 [Rust 实现](src/lib.rs)为准。签名时钟容差为 90 秒。已有账号在关闭注册后仍可登录，单纯登录不会创建新账号。
- 每份有效登录证明仅能建立一次会话。通过 HTTPS 访问会话接口时，原始随机值作为 Bearer 凭据发送。凭据持有者可读取该账号的会话状态及注销会话。D1 只保存凭据摘要。账号 ID、摘要或登录签名均不能当作 Bearer 凭据。
- 会话 15 分钟后失效。手机仅在内存保留凭据，彻底退出应用需要重新登录，单纯收起面板不会退出。退出请求失败时本机仍清除凭据，服务端可能保持会话直至到期。可重新登录，选择「退出所有会话」。如果原会话已失效，退出所有会话也需重新登录后再确认。
- 关闭注册只禁止新用户加入。要停用单个账号，将对应 accounts 行的 disabled 更新为 1。数据库触发器会撤销该账号现存会话，重新启用时不会恢复旧会话。每次成功创建会话会清理最多 100 个过期记录，未清理的过期会话仍会被拒绝。

## 升级与恢复

保留原有 AUDIENCE、数据库和迁移历史。先备份 D1，在预发布实例验证 0001 至 0003 迁移后，按顺序为线上数据库补齐[会话迁移](migrations/0002_sessions.sql)和[注册批准迁移](migrations/0003_registration_approvals.sql)，再发布新 Worker，最后升级手机端。旧客户端仍可使用原注册接口。回滚 Worker 前先暂停流量、清空注册批准并撤销全部会话，保留向后兼容的表及触发器。恢复 D1 备份时不要恢复会话访问权。按[恢复演练](PACKAGE.md#备份恢复演练)核对停用清单、清空注册批准、撤销会话并等待旧签名失效。

该版本不提供账号找回、跨设备同步或云端 Mac 审批。生物识别变更、丢失设备或更换 Bundle ID 可能导致账号密钥不可用。正式开放注册前需完成恢复方案、限流、密钥轮换和独立域名实测。
