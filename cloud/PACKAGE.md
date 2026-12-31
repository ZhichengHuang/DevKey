# DevKey 账号服务预编译包

这是为独立部署者准备的 Cloudflare Worker 和四份 D1 迁移。只需要 Node.js 24、npm 与 Wrangler。Worker 已从 Rust 编译为 WebAssembly，模板已去掉构建步骤。此包不含 Mac 服务、手机应用、Cloudflare 凭据或用户数据。账号登录不授予 Mac 权限。

## 验证与预演

1. 从可信的 GitHub Actions 运行获取 ZIP 与外部 SHA256SUMS。核对运行对应的提交和 ZIP 摘要。解压到新的空目录。
2. 在解压目录执行以下命令。macOS 可用 `shasum -a 256 -c SHA256SUMS`，Linux 可用 `sha256sum --check SHA256SUMS`。REVISION 对应 [GitHub 仓库](https://github.com/ZhichengHuang/DevKey) 的提交。
3. 复制配置，保持注册关闭。以下命令不发布 Worker，也不连接生产 D1。

```sh
shasum -a 256 -c SHA256SUMS
cat REVISION
cp -n wrangler.example.toml wrangler.toml
npx wrangler@4.173.1 deploy --dry-run --config wrangler.toml
```

## 核对限流绑定

预编译包需要模板中的 `[[ratelimits]]` 表。升级旧实例时，先把整个表复制进实际的 wrangler.toml，确认绑定名为 AUTH_LIMIT。请为同一个 Cloudflare 账户下的独立环境选用不同的数字 namespace_id。命名环境需要单独配置绑定。执行 dry-run，检查 DB 和 AUTH_LIMIT 都出现后再发布。缺少绑定时注册与登录会返回 503。

默认在同一边缘节点，注册和登录按站点和 IPv4 地址或 IPv6 /64 前缀共用每分钟 30 次的额度。超限时返回 429，建议等待 60 秒。查询会话与退出账号不消耗该额度。多用户共用出口时请按实际流量调整。边缘计数是近似值，仍需部署 WAF、防滥用措施和其他接口限流。

## 首次上线

以下操作会使用你自己的 Cloudflare 账户并修改云资源。请先确认账号、域名和数据库归属，在预发布域名演练。每个实例使用独立的数据库。不要将账号域名指向 Mac 的桥接服务。

1. 用 `npx wrangler@4.173.1 login` 登录，执行 `npx wrangler@4.173.1 whoami` 核对账号。在控制台创建空 D1 数据库 devkey-accounts，记录数据库 ID。
2. 在 wrangler.toml 填写 database_id，按需修改 Worker 名称和数据库名称。将 AUDIENCE 设为专用 HTTPS 来源，例如 `https://accounts.example.com`，不带路径、端口或尾部斜杠。在文件顶部第一个表之前添加 `routes = [{ pattern = "accounts.example.com", custom_domain = true }]`，替换为你自己的同一域名。保留 REGISTRATION 为 closed，保持 workers_dev 和 preview_urls 关闭。
3. 重新运行 dry-run，核对绑定。先迁移远程数据库，再部署 Worker。如果更改了数据库名称，下面的命令需同步替换名称。

```sh
npx wrangler@4.173.1 d1 migrations apply devkey-accounts --remote --config wrangler.toml
npx wrangler@4.173.1 deploy --config wrangler.toml
```

4. 核对 HTTPS 和自定义域名。向 `/v1/session` 发送空 JSON 对象的 POST 请求，预期为 400 并带 Cache-Control: no-store。默认活动路径只有 `/v1/register`、`/v1/session`、`/v1/me`、`/v1/sessions`、`/v1/revoke-session`、`/v1/logout-others`、`/v1/logout`、`/v1/logout-all`。为这些路径禁用重定向和缓存，限制请求频率，不记录请求体、Authorization 头或完整转储。
5. 小范围试用建议按下文设置 REGISTRATION 为 approved 并重新部署。用不同 iPhone 注册测试账号，核实独立会话、退出、停用。改回 closed 并重新部署后检查新账号无法注册、旧账号仍可登录。会话最长 15 分钟。尚未提供账号找回和跨设备同步，真机验收和生产限流演练尚未完成。

## 验证会话管理

先应用新增的 0004_catalog_grants.sql 迁移。先升级 Worker，确保上述八条路径均可访问，再升级手机。旧版本 Worker 会对新增路径返回 404。

在 15 分钟内彻底关闭应用后重新登录同一账号，点「查看其他会话」。一次登录对应一个短码，同一台手机可能有多次登录。手机显示当前会话、最新六个其他会话及总数。点「查看更早的会话」每次再看至多六个，点「查看其他会话」回到最新列表。翻页要求先升级账号 Worker，无需为分页新增迁移。单独退出前核对短码并再次确认。「退出其他会话」也需确认，会包含执行时所有未显示或刚新增的会话。两种操作均保留当前登录，「退出所有会话」会同时退出当前登录。验证第二个账号不受影响。若列表已变化或请求超时，请重新查询，客户端不会自动重试。账号退出不会撤销 Mac 配对。

## 按账号批准注册

在 wrangler.toml 的 `[vars]` 中设置 `REGISTRATION = "approved"` 后重新部署。默认 `closed` 和未知值都拒绝新注册，`open` 允许任何持有合规密钥的人注册。三种设置都允许已启用账号登录。切回 closed 会暂停使用待注册批准，若要取消请同时删除相应记录。

1. 新用户在 iPhone 打开「独立部署账号设置」，核对管理员给出的账号域名，选择「复制本站账号 ID」。手机会在本地创建或读取本站密钥，只复制公开 ID，不发出网络请求。通过已确认身份的私密渠道交给管理员，核对域名和完整 ID。切勿发送登录证明、会话凭据或手机密码。
2. 管理员检查 ID 恰好为 43 个 ASCII 字符且完全匹配 `^[A-Za-z0-9_-]{43}$`。在该站点私有 D1 控制台，确认数据库名称，**只用已验证的 ID 替换以下两处 ACCOUNT_ID**。不要执行申请人提供的 SQL。以下示例只允许尚未注册的账号在 15 分钟内加入。

```sql
INSERT INTO registration_approvals(account_id, expires)
SELECT 'ACCOUNT_ID', unixepoch()+900
WHERE NOT EXISTS (SELECT 1 FROM accounts WHERE id='ACCOUNT_ID');
```

3. 核对写入一行。若写入零行，先确认该账号是否已存在或停用。若主键冲突，先核实原批准，过期后可按下文清理。不要为重新注册而删除已有账号。
4. 用户在同一手机同一域名选择「注册并登录」，完成生物识别后核对显示的账号 ID。只有验证了本站签名才能使用批准，普通登录不会消耗批准。账号首次写入时数据库触发器会同时删除批准。若连接中断，先尝试「登录已有账号」。被停用的账号无法通过批准重新启用。
5. 可用 `DELETE FROM registration_approvals WHERE account_id='ACCOUNT_ID'` 取消尚未使用的批准，替换前同样核对完整 ID。有效期由数据库时钟判断，最长 24 小时。可定期执行 `DELETE FROM registration_approvals WHERE expires<=unixepoch()` 清理过期记录。删除批准不会停用已注册的账号。

换机将产生独立的新账号，无法恢复原账号数据。遗失手机时，先停用原账号、取消该手机的待用批准，并在每台 Mac 上另行撤销旧配对。新手机须单独配对。

## 升级、回滚与停用

- 保留当前发布包、独立保存的 wrangler.toml、原站点 AUDIENCE、迁移历史和数据库。新旧包都含四份迁移时，可先用同版本工具包 REVIEW.md 中的 `devkey-review compare-accounts` 离线对比原始 ZIP。非零退出时先停止并查明原因。对比不检查线上数据库。
- 将新版解压到新目录并校验。升级前备份 D1 并验证恢复。在预发布环境按顺序应用尚未执行的迁移，确认已到 `0004_catalog_grants.sql`。用 devkey-accounts check-site 核对实际库的表和触发器。再更新 Worker、核对入口路径，最后升级手机。已迁移到 0004 的站点无需重放旧 SQL。
- 部署失败时暂停流量、吊销会话并清空待注册批准，以 closed 回滚到已验证的旧 Worker，保留向后兼容的表。若曾开启设备邀请，回滚前应先关闭邀请入口。旧 Worker 可能不支持新版手机在签发前核对有效设备清单，保持邀请关闭，直到重新验证这一流程。不要通过切回旧手机绕过核对。
- 在 D1 控制台将指定 accounts 行的 disabled 设为 1，会自动撤销该用户的现有会话。恢复备份时先隔离流量，核对停用记录并按下文撤销会话、清空待注册批准，再恢复访问。账号退出和停用不会撤销 Mac 端手机配对。丢失手机时还需在各台 Mac 撤销配对。
- 下线时先禁用访问并撤销所有会话，确认备份和保留期限，再从该部署移除自定义域名和 Worker。D1 单独保留，删除数据库会导致数据丢失。不要把 wrangler.toml 或个人凭据加入分发包。

## 备份恢复演练

团队库恢复还需关闭团队签发和网关。双人模式先在隔离恢复副本移除 catalog_cosigns 及其触发器，再移除 devkey_cosign_session 索引。两种模式都应在隔离恢复副本移除 catalog_team 及其触发器，禁止带着旧分配恢复服务。即使没有旧设备，旧 owner 角色仍可能适用于新设备。执行同版 devkey-accounts check-restore，轮换签发密钥，再按 deploy/grant/TEAM.md 的「恢复团队站点」重新分配和核对。

先用不含真实用户数据的隔离实例演练。仓库的账号工作流使用本地 D1 导出和导入，检查两个账号、三个会话、一条待注册批准、四份迁移、三个触发器和外键。真实 D1 备份、权限、恢复时长和流量切换还需在部署账户独立验证。

1. 限制备份访问，记录备份时刻和摘要，将备份后的账号停用及撤销记录单独妥善保存。不要把导出 SQL 或校验日志放入发布包。
2. 恢复前停止对外访问，包括注册、登录和已有会话请求，确认没有继续写入的客户端。恢复到隔离的空数据库。保持原数据库可回退。核对站点来源、迁移历史、账号与公钥，对旧备份补齐至 0004，确认 disable_sessions、prune_expired_sessions 和 consume_registration_approval 三个触发器存在，运行 `PRAGMA foreign_key_check` 应返回零行。
3. 重放备份后新增的停用记录，无法确定状态的账户先隔离。在恢复库上执行 `UPDATE sessions SET revoked=1`。核对 `SELECT COUNT(*) FROM sessions WHERE revoked=0` 结果为 0。保留会话摘要，勿用删除行代替撤销。执行 `DELETE FROM registration_approvals` 并确认该表为空，避免旧批准重新生效。
4. 若快照丢失了近期使用过的登录证明，单靠撤销库内会话无法阻止其在有效期内再次提交。签名时间允许正负 90 秒偏差，从最后一次接受外部写入起等待超过 180 秒并确认系统时间可靠，再恢复流量。该时间按允许的最长未来偏差和过去偏差相加计算。
5. 在关闭注册状态下，用测试账号确认旧会话全部拒绝，停用账号无法登录，未停用账号能以新签名登录且 ID 不变。验证通过后再切换流量。失败时保持隔离，并检查恢复库及原库的停用状态和会话。

可在 REVISION 对应的仓库版本中查阅 cloud/README.md、docs/devices.md 和 docs/acceptance.md。

## 可选的云端模型列表签发

若要在独立测试环境按团队分配权限，先读同一提交的 deploy/grant/TEAM.md。团队模式使用 catalog-team-test、GRANT_TEAM 完整资源编号和额外的 D1 表及触发器。必须配套实时状态检查。双人模式使用独立站点、catalog-team-dual-test、同样的资源编号校验和额外的 team-cosign-schema，要求所有者联签和成员本人批准。下方普通模式 catalog-test 不检查团队权限。

默认关闭。未配置 GRANT_STATE 时，可选的签发和客户端管理路径均返回 404。只为一个独立的测试密钥池配置，不能用于 Mac 管理、文本生成、流式访问或付费池。账号登录本身不能签发。每个部署都要使用单独的 Ed25519 签发密钥、账号数据库、客户端身份、限流编号、撤销源和网关。服务商仍可能按请求收费。

1. 先备份 D1，应用 0004_catalog_grants.sql。启用前检查 devices 表，撤销所有未明确批准的旧记录。每个客户端用独立的 P-256 私钥，管理员离线核对本站账号、设备指纹和公钥，确认后才能登记。按同一提交的 deploy/grant/README.md 生成并核对登记语句。禁止执行客户端直接提供的 SQL。审批入口为 iPhone 的「独立部署账号设置 → 查看云端模型申请」，只显示此账号最早一条有效申请。
2. 配置单独的网关，按网关包 POOL.md 或 REGISTRY.md 设置 POOL_ORIGIN 为 test、POOL_ALLOW_PAID 为 false，固定环境与服务商。把 GRANT_PUBLIC_KEY 作为唯一 POOL_ISSUER_ED25519，确保池签发公钥另行管理。准备独立的 REVOCATIONS 发布服务。超过 120 秒未更新的快照会导致读取失败。禁止把这把签发公钥配置到任何其他用途。
3. 私下生成 32 字节随机 Ed25519 种子与对应公钥，两者均为无填充 Base64URL。只把种子通过 Wrangler Secret 的交互输入设置为 GRANT_SEED，禁止写入配置、项目、终端参数或日志。请先验证独立域名、限流、WAF 和密钥归属。将下面的变量合并进私有 wrangler.toml 的现有 vars 表，新增限流表放在 vars 表外。替换占位符并在测试环境预检，最后才把 GRANT_STATE 切换为 catalog-test。账号预览包不会自行启用签发。

```toml
GRANT_STATE = "disabled"
GRANT_GATEWAY = "catalog.example.com"
GRANT_PROVIDER = "openai"
GRANT_ENVIRONMENT = "demo"
GRANT_PUBLIC_KEY = "REPLACE_WITH_VERIFIED_PUBLIC_KEY"

[[ratelimits]]
name = "GRANT_LIMIT"
namespace_id = "10780"
simple = { limit = 60, period = 60 }
```

4. 额外放行 HTTPS POST 到 /v1/grants/request、/v1/grants/next、/v1/grants/decide、/v1/grants/collect、/v1/grants/status。只接受带确切长度的 application/json，不接受浏览器 Origin、Cookie 或查询参数。请求体及回复都可能包含敏感信息，禁止缓存、重定向和记录内容。请求按来源地址独立限流。手机查询 next 时，空对象返回队首，单独提供 ticket 字段可[查找一笔待批申请](../deploy/grant/README.md#按编号查找待批申请)。ticket 使用原始 43 个字符，不能带展示前缀。保持请求体和响应脱敏。每台客户端一次只允许一份申请，核对期 180 秒，终态也占用该窗口。客户端时间必须与服务端同步。手机上的批准或拒绝都需要本站生物识别签名。
   可独立启用设备端只读查询。在 vars 中额外设置 `GRANT_WATCH = "catalog-test"`，仅放行 HTTPS POST /v1/grants/watch。默认关闭，无需改表。只有登记的原客户端可凭独立的短时签名检查当前模型列表申请。必须同步时钟，时间偏差不得超过 15 秒。查询受 GRANT_LIMIT 限流，签名在有效期内可重复查询同一笔，不可用于提交、领取或批准。响应只含申请编号、查询随机数和状态。关闭时先移除客户端 --allow-watch，再移除该变量和入口规则。

   升级已启用签发的站点时，先更新账号 Worker 和入口的精确路径，再升级手机。已有 0004 表结构可直接复用。新增的 /v1/grants/status 只允许做出决定的有效会话查询或撤回，不能签发令牌。未开放该路径时，旧版领取仍能完成，手机无法确认撤回。请勿放行整个前缀。
5. 每次批准只能领取一次 sk1，但在批准后最长 60 秒内可重复访问对应服务商的模型列表。令牌绑定完整读取地址、环境和服务商。发起端不得自动重试不确定的领取。领取前撤销设备、停用账号或退出批准会话可阻止签发。领取后退出登录或关闭签发不会使已签发令牌立即失效。需在网关撤销列表发布 cg- 加完整 ticket，紧急情况下先关闭网关。KV 存在传播延迟。
6. 暂停服务时先关闭签发和网关，撤销客户端，清理 catalog_grants。恢复备份时先保持隔离，清空申请表，撤销恢复出的客户端和会话，核对账号停用记录并更换签发密钥。至少等待 180 秒再重新登记授权客户端。不要把历史申请或旧签发权限直接恢复上线。

此流程仍需真实 iPhone、Cloudflare、多租户隔离、跨地区撤销与服务商验收。账号服务不托管服务商密钥，也不向 Mac 提供系统权限。

## iPhone 只读队列计数和申请列表

已启用对应功能的站点升级账号 Worker 后，可通过已单独放行的模型列表或计费生成 next 接口查询相应队列数量。无需新路由、新数据库迁移或新增密钥。继续使用各自的登录会话校验、限流和禁用开关。无需为了汇总开通计费服务。

计数时只发送一个 `count_nonce` 字段，值为 32 字节新随机数的无填充 Base64url 编码。不能同时传入 `ticket` 或指定账号。服务核对有效会话、账号和设备，返回账号 ID、会话标识、队列、原随机数和最多 100 条的待处理计数。各字段和请求头均按敏感数据处理，禁止缓存与记录。旧版本拒绝这种请求，手机显示「未核实」，不会降级读取原文。

用户点按列出申请后，同一接口接收新的随机数 `list_nonce` 和翻页位置 `position`。旧版手机只发送随机数，服务仍按原格式返回第一页。新版手机需要先升级账号 Worker。已有对应功能的站点无需新增路径或数据库迁移。不能混用计数、列表和按编号查询。

- 首次查询的方向是 `first`。向后翻页用 `after` 及当前页最后一笔的发起时间和客户端 ID，向前翻页用 `before` 及第一笔的相同字段。位置只决定读取范围，身份始终由本次有效登录确定。
- 响应按发起时间和客户端 ID 升序列出最多 8 笔的编号、客户端 ID 和发起时间。手机核对账号、会话标识、队列、随机数、方向、位置和排序。服务额外检查一行以确定查询方向是否还有数据。无可列记录或发现歧义时可能拒绝列表请求。
- 不要记录请求头、翻页位置和返回值。手机选中一笔后再按完整编号查询，列出申请和翻页不会批准、领取或发起模型调用。

模型列表按当前签发目标统计。计费生成只统计当前账号仍有计费访问权的设备所提交的未过期排队记录，不解密正文，无法据此判定目标或内容有效。审批时仍需重新查询详情并核对签名。停用某个队列后该队列无法查询，其他队列可继续使用。

## 可选的审批历史和过期清理

默认不记录审批历史。需要跨登录核对时，先告知用户，从 REVISION 对应的可信源码取得 cloud/history/README.md 和安装脚本。该目录不在独立 Worker 包中。每类仅可读取近 7 天内最近 48 笔决定。建议在测试实例验证定时清理和管理工具的 check-history，再按队列启用。未配置清理时闲置账号的过期行可能长期保留。

## 找回未领取的模型列表授权

已启用模型列表签发和回执查询的站点先更新账号 Worker，再更新 iPhone。沿用 POST /v1/grants/next 和 POST /v1/grants/status，无需新增路由、数据库迁移或密钥。若反向代理限制 JSON 字段，请为 next 放行 unclaimed_nonce 与 position 组合。禁用缓存，不记录认证头、请求体和回复。

手机为每页生成 32 字节随机数，按无填充 base64url 编码。position 首次使用 first，后续使用 after 及上一页末尾的 issued 和 device。每页最多 6 笔，按发起时间和客户端 ID 升序返回。仅原会话可查询当前目标仍可领取的授权。登录无效或站点不支持时应显示无法核实。回滚 Worker 会停用此查询，不会撤销已批准的申请。

验收时在隔离环境批准一笔模型列表申请，暂缓客户端领取。立即在原登录点「查看未领取授权」，另一登录不应看到该笔。逐笔撤回后验证领取失败。批准后最多 60 秒可领取，状态以服务端结果为准。

## 找回未领取的计费批准

仅适用于已启用单次计费生成的站点。先更新账号 Worker，再更新手机。无需新表、密钥或路由。POST /v1/streams/next 使用与模型列表相同的 unclaimed_nonce、position 和每页 6 笔上限。响应明确标记 queue 为 paid，不含 target。仅显示原登录已批准、尚在领取期限内且设备与计费权限有效的记录。查询不解密正文、不提交生成，不向网关发请求。禁止缓存或记录请求、响应。

在「查看未领取计费批准」核对发起端完整申请编号和客户端 ID。点开记录不会联网。查询单笔状态和确认撤回沿用 POST /v1/streams/status。客户端可能已先领取。不要通过再次生成来检查撤回结果。回滚账号 Worker 后无法使用列表，原批准仍可能有效。

## 可选的 iPhone 客户端管理

只在已配置模型列表签发的隔离测试站点使用。保留 GRANT_STATE = "catalog-test" 和 GRANT_LIMIT，另设 GRANT_CLIENT_MANAGERS 为最多 32 个完整账号 ID，以英文逗号分隔，无空格。任一无效项会拒绝整份名单。重新部署后额外精确允许 HTTPS POST /v1/grants/clients，禁用缓存、重定向和请求体日志。默认关闭。无需启用邀请、兑换或新增表。

名单内用户凭有效会话可以分页核对自己账号的全部客户端，包括手工登记和邀请已归档的设备。撤销要另签 30 秒内的账号指令，会停用该设备在本账号的全部路由。撤销后保留记录，重新登记须用新密钥。不会退出登录、取消未使用的邀请、撤回已开始的请求或立即停用快照网关上的旧令牌。删除名单并重新部署可关闭此功能。操作步骤见配套 deploy/grant/README.md。

## 可选的 iPhone 计费许可管理

仅供已启用独立计费审批的测试站点。账号 Worker 默认关闭此入口。按配套 deploy/grant/REVIEWED.md 安装可选表并核对计费配置后，在私有配置内把 REVIEW_CLIENT_MANAGERS 设为最多 32 个本站完整账号 ID，用英文逗号分隔，无空格。仅精确允许 HTTPS POST /v1/streams/clients，沿用 REVIEW_LIMIT。禁用缓存、重定向和请求体日志。无需开启目录签发或邀请。

名单内用户只能查看本人登记和计费许可，另签一次指令才可单独停用一台未撤销设备的计费文本生成。不会开通或恢复许可。已经发给供应商的操作仍可能产生费用。移除该名单并重新部署可关闭入口。已关闭计费的站点请用管理员工具清理许可。

## 可选的客户端邀请

默认不启用。仅限已开启 catalog-test 的独立测试站点。先用同版 devkey-grant invite-schema 生成并核对可选表定义，在目标 D1 单独创建 catalog_invites。保留 0004 和原有签发设置。在 vars 增加 GRANT_ENROLLMENT = "invite-test"，额外放行 HTTPS POST /v1/grants/enroll。使用与其余登记接口相同的请求和限流限制。勿放行整个前缀。若没有准备邀请表，请保持关闭。

管理员使用 invite 创建十分钟一次性登记码，审核并执行 activate.sql，确认后只传递受保护的 invite.code。客户端使用 join 和 device-status。完整步骤、核对与撤销见同版独立工具包 GRANT.md。签名只登记设备，未授予模型读取或 Mac 权限。邀请限定兑换站点、账号和模型目标，设备登记按账号持久保留。替换目标池前先撤销旧设备。

如需让指定账号从手机管理自己的邀请，在以上条件都满足后，另设 GRANT_INVITERS 为逗号分隔的完整账号 ID，最多 32 项，不加空格。额外精确允许 HTTPS POST /v1/grants/invite。默认不设置此变量。不支持通配符，任一无效项会拒绝整份名单。此权限覆盖该账号在当前目标上的管理员邀请和手机邀请，包括取消有效码和停用通过邀请登记的设备。手机写入需有效会话和 30 秒内的账号签名。删除名单并重新部署可关闭手机管理，现有登记和有效码不会自动失效。

新版 iPhone 在创建邀请前使用同一入口核对有效设备数量。只统计当前账号和目标下仍保留已兑换邀请且未撤销的设备，按设备去重。手机签名绑定数量、随机数和设备清单校验值。Worker 在写入时比对排序后的设备编号，即使数量相同也会拒绝不同清单。超过 1024 台时停止本次创建。手工登记或邀请已归档的设备不在核对范围内。先更新 Worker 再更新手机，无需新建表或放宽路由。旧版手机和管理员发码仍按原有规则处理。详见[创建前核对已有设备](../deploy/grant/README.md#创建前核对已有设备)。

同一入口支持查看当前目标上已兑换的邀请和设备状态，每页最多四台，包含已撤销设备。只有仍保留邀请及登记两项记录的设备可见。手工登记可用上文独立的客户端管理入口，或由管理员核对和撤销。先更新账号 Worker 再更新手机，无需额外迁移。归档邀请前确认设备仍可由管理员撤销。

可选的五分钟环境授权还需单独建表、配置 GRANT_WINDOWS 账号名单并精确放行 HTTPS POST /v1/grants/window-request。只用于实时校验的独立模型列表测试池。先按同版 GRANT.md 中「五分钟环境授权」完成准备，普通申请仍需逐次批准。恢复备份时保持关闭并先移除 catalog_windows。

可选的设备时段查询要求已启用上述时段授权、邀请和对应账号名单，且保留已用邀请记录。在 vars 中额外设置 `GRANT_WINDOW_STATUS = "catalog-test"`，仅增加 HTTPS POST /v1/grants/window-status。默认关闭，关闭时移除变量和对应入口。沿用 GRANT_LIMIT，禁止缓存、重定向和记录请求体。客户端以独立的设备签名查询，时间偏差最多 15 秒。查询仅返回和本次随机数绑定的快照，不消耗次数、不打开授权、不访问网关。签名在有效期内可重复查询同一设备。无需新表。时段的停止与撤销仍请使用手机。

若需要同机 Codex 在时段内读取一次，先更新 Worker，再按同版 GRANT.md 的「由 Codex 使用一次手机时段授权」开启。沿用上述两条时段路径。新的设备签名同时绑定时段开始时间和已用次数，服务器按快照时间限制为 15 秒内。旧版客户端的 read-window 仍可用，旧版 Worker 会拒绝新格式。关闭查询不撤回已签发的授权，也不会停用旧版 read-window。

备份恢复时关闭此入口，在隔离副本移除可选表 catalog_invites，撤销所有设备并废弃旧的登记码与激活文件。check-restore 在该表存在时会拒绝通过。重新启用前等待旧码过期并重新建空表。

## 云端模型列表的目标

每套签发配置只选一家。GRANT_PROVIDER、网关和状态服务的 PROVIDER、池文档及客户端的 provider 应完全相同。可选 openai、anthropic、deepseek、xai、openrouter、gemini、elevenlabs、ark 和 fish。审批与票据固定完整 HTTPS 地址，路径为 `/<provider>/v1/models`，Gemini 使用 `/gemini/v1beta/models`，火山方舟 Ark 使用 `/ark/api/v3/models`，固定北京区域。Fish Audio 使用 `/fish/model`，只返回公开语音模型编号。配置更换时先停签并停用旧入口，等待旧授权失效，重新核验网关、签发公钥和池的专属绑定。客户端和手机均需使用支持该服务商的版本。只支持读取第一页。配置详情见同版本网关包 README.md 和 LIVE.md。

## 可选的单次计费文本审批

预编译 Worker 支持独立关闭的 /v1/streams/ 路径。常规四份迁移、账号注册和只读设备登记都不会启用它。只允许在隔离测试环境中与专用私有网关联调。启用前须核对整套预览包中的 source/cloud/review-schema.sql、source/deploy/grant/REVIEWED.md 及账号组件来源。可选表不在本独立压缩包内，常规恢复演练也不负责恢复计费权限。

可选的 paid-once-budget 模式限定一次性计费文本的单笔和每日申报额。所有账号共享专用 D1 额度，按 UTC 日在领取时累计。无法限制供应商实际扣费。先保持两端关闭，按同版源码 deploy/grant/REVIEWED.md 的「每日申报额度」安装并核实专用表及触发器，再配对 scoped 私有网关。安装后禁止切回普通模式继续领取。恢复时保留累计值，等待最后一次可能计费的 UTC 日结束。

双人计费模式 paid-once-dual 还需要独立登记的 REVIEW_OWNER 和 finance-schema。成员先核对全文并签名，指定所有者只能凭完整编号复核该笔费用摘要。成员确认后原申请行会暂存明文费用摘要，随过期申请一并清理。使用 finance-status 核对额度。请按同版源码 deploy/grant/REVIEWED.md 的「双人计费审批」在独立站点验收。

待审正文由账号 Worker 使用独立的 REVIEW_STORE_KEY 加密后写入 D1。账号 Worker 能看到原文，旧备份可能留有明文。决定后清除密文，过期记录由独立配置的每分钟 Cron 清理。两端需在各自的专用模板中配置 REVIEW_CLEANUP 为 expired-only 并核实实际定时触发。普通模板没有清理任务。升级前先停用两端并等待旧请求过期，清理旧表，部署索引、密钥与触发器。不会回退读取明文。仅原审批会话可查询或撤回这笔未领取的批准。不要提交任何敏感信息。恢复前关闭 REVIEW_STATE 和对应网关，清空 review_requests，禁用 review_access，撤销会话及设备，轮换存储密钥、签发密钥和服务商密钥。禁止直接恢复计费能力。

## 仅在独立测试站点要求平台工作负载断言

可选的 catalog-wag-test 模式要求平台短期签名、已登记设备签名和手机逐次批准。它只用于一个固定设备的测试模型列表申请。使用独立 D1、专用设备和实时撤销网关。先按同版 devkey-grant 工具包 GRANT.md 的「平台工作负载断言」核对所有前提及格式，审阅 workload-schema 生成的额外表结构。配置 GRANT_WAG 前先关闭新申请，核对防重放表和登记，再一次性切换。普通模式不应设置此变量。此模式关闭时段、邀请和计费生成，不提供平台 JWT 的自动获取、续期或通用 OAuth 令牌兑换。请求体含敏感凭证，禁止记录。不要把测试站点开放给不受信任的作业。

## 可选的专用 OAuth 令牌端点

仅在独立的模型列表测试站点使用。按同版 devkey-grant 的 GRANT.md「一次性 OAuth 兑换」配置 catalog-oauth-test。使用上节相同的 GRANT_WAG 和防重放表。仅额外开放 POST /oauth/token、GET /.well-known/oauth-authorization-server 和 GET /.well-known/oauth-protected-resource/v1/grants/request。令牌只能配合登记设备的签名提交一笔手机待批申请。平台断言必须指向该站点的 /oauth/token，不能复用直接提交的断言。不支持原版 skwa1、自动刷新或远程 MCP。勿记录请求正文、响应正文或认证头。切换前须先处理未结束的授权记录，勿清空防重放表。
