# 在 iPhone 批准一次计费文本生成

开发预览，默认关闭。一个实例只绑定一家服务商和一个模型。申请人需要本站账号、独立登记的 Mac 客户端和单独的计费许可。申请人手机签名覆盖本次显示的原文、模型、输出上限、站点、客户端、目标和可选的任务与费用声明。无法用来批准 Mac 系统权限、任意命令、其他请求或自动重试。

**适用范围**　只使用隔离账号和无敏感信息的测试短句。批准后可能产生费用，输出上限不等于金额上限。客户端关闭、断线、撤销、返回错误、没收到结果都可能发生在服务商收到请求之后。请在服务商侧配置预算和告警。

**数据流**　客户端通过 HTTPS 将原文交给账号站点。账号 Worker 可见原文，运营方仍须可信。待审正文填充到固定长度，再用随机 24 字节 nonce 和 XChaCha20-Poly1305 加密，绑定站点、用户、设备、票据、申请时间和目标。账号 D1 仅保存密文、按票据计算的 HMAC 校验值及处理所需的元数据。相同提示不会共享一个可离线枚举的摘要。批准或拒绝后清空 details。元数据仍包含设备、账号、申请时间和状态。旧备份可能留有明文。批准后领取时，账号服务以私有服务绑定向指定网关发送已签名的规范正文，网关使用自己的专用密钥请求服务商。账号服务和服务商能看到生成结果。客户端只收到完整、通过检查的结果，不会拿到 sk1 或服务商密钥。不要记录请求、响应、会话、密钥、原文或审批回执。

## 先在本地验收

使用同一预览包中已验证的源码。把 DevKey-accounts.zip 和 DevKey-edge.zip 分别校验后解压到两个新目录，将绝对路径存入 ACCOUNTS_DIR 和 EDGE_DIR。按 [基础步骤](README.md#在本地复测)安装 Rust、Python 3.11+、Node 24、Miniflare，设置 NODE_PATH 和 CARGO_TARGET_DIR。在源码根目录运行。先执行不带 --offline 的构建准备本地 Cargo 缓存。

```bash
cargo test --locked --manifest-path phone/Cargo.toml --lib paid_review
cargo test --locked --manifest-path deploy/grant/Cargo.toml
cargo build --locked --manifest-path deploy/grant/Cargo.toml
python3 -I .github/kit/check-grant-client.py
node deploy/grant/check.cjs "$ACCOUNTS_DIR" "$EDGE_DIR" --reviewed
```

预期 57 条 Verified one-shot review，其中 25 条使用网关 D1 实时撤销或检验错误配置。使用本地 workerd、D1、KV、真实服务绑定和 Rust 客户端的测试回环通道，服务商、用户身份、手机网络与生物识别均为模拟。Native Shell 在无窗口环境中操作审批页面，测试签名交给实际账号 Worker 验证。看到 `Verified signed paid declaration and provider payload isolation.` 表示已核对签名、被篡改或删除的声明会被拒绝，且模拟服务商仅收到原定请求。测试含五个目标、并发领取、篡改正文或预算、重复提交、异账号、审批期间及处理期间撤销、错误签发密钥、断流、原审批会话单笔撤回、并发领取和撤回、密钥缺失或复用、篡改存储、定时清理与恢复检查。不得把测试夹具中的密钥用于部署。

## 为隔离测试站点准备两套 Worker

1. 备份并核对 [独立账号服务](../../cloud/PACKAGE.md)。准备两个独立 D1 数据库，先在本地副本演练。账号库应用普通 0001 至 0004 迁移后，另行执行 [review-schema.sql](../../cloud/review-schema.sql)。网关专用库只执行 [review-spent.sql](../../edge/review-spent.sql)。额外表不能通过普通账号升级自动安装。网关不能绑定账号库。
2. 将 [账号模板](wrangler.review-account.example.toml) 和 [网关模板](wrangler.review-gateway.example.toml) 分别复制到相应构建目录作为新配置，勿覆盖现有站点。使用独立 Worker 名、D1 和限流编号。已有账号站点应保留原有身份及迁移记录，只合并新增配置。设定 REVIEW_GATEWAY_SERVICE 的 service 为私有网关名。网关关闭 workers.dev、预览和所有公网路由。GATEWAY_HOST 用于匹配签名，无需开公网 DNS。账号域名可规划为 accounts.datamatrix.cc，签名主机可规划为 review.datamatrix.cc，示例未实际部署。
3. 参照[管理员准备](README.md#站点管理员准备)，在可信终端用 `devkey-grant issuer-key "$HOME/devkey-review-issuer"` 新建独立签发密钥。仅将 issuer.seed 经 Wrangler Secret 输入账号 Worker 的 REVIEW_SEED。公钥写入 REVIEW_PUBLIC_KEY 和 REVIEW_ISSUER_ED25519。禁止复用读权限、池、直接流式模式或任何其他站点的签发密钥。模型、环境、签名主机在两份配置中逐项相同。仅向网关提供对应的服务商 Secret。另用 `devkey-grant storage-key "$HOME/devkey-review-storage"` 生成独立的 256 位存储密钥。新建目录权限 0700，review.key 文件权限 0600，文件内容为未加密的 Base64URL。请存放在管理员专用加密卷上，避开仓库、同步目录和共享终端。只通过 Wrangler Secret 的标准输入将其提供给账号 Worker 的 REVIEW_STORE_KEY。切勿将此密钥复制给客户端、网关或数据库。严禁复用签发密钥。
4. 新模板在私有网关使用 REVIEW_REVOCATION 为 d1-live。按下节核实控制记录，无需 KV 或定时发布空快照。只要网关未初始化、处于暂停、控制表不可用、版本变化或目标不符，当前请求均不能继续。请勿在这个模式绑定 REVOCATIONS。旧模式兼容与切换见下节。
5. 先保持 disabled，在两份构建目录分别运行 `wrangler deploy --dry-run --config wrangler.toml`。下面的数据库命令只影响 Wrangler 的本地副本。变量指向已核对的配置、数据库名和完整源码目录。实际部署必须在目标环境重新执行并验证迁移，先上线关闭状态的私有网关，再配置账号服务和私有绑定。只给账号站点开放正常登录和 POST `/v1/streams/request`、`/v1/streams/next`、`/v1/streams/decide`、`/v1/streams/collect`、`/v1/streams/status` 五个路径。关闭重定向、缓存和内容日志。使用受控注册和 HTTPS。
6. 两个专用模板均须保留 REVIEW_CLEANUP 为 expired-only 及每分钟一次的 Cron。先完成附加表安装。通过 Cloudflare 触发记录确认两端分别有成功执行，并核对下方状态检查。即使计费关闭也应保留清理，直至确认旧申请和票据已过期且清空。核对登记及限额后才将私有网关 CATALOG_STATE 改为下表模式，最后将账号 REVIEW_STATE 改为同一列对应的模式。启用前先演练停用与恢复。

```bash
wrangler d1 migrations apply "$db" --local --config "$config"
wrangler d1 execute "$db" --local --config "$config" --file "$source/cloud/review-schema.sql"
wrangler d1 execute "$spent" --local --config "$private" --file "$source/edge/review-spent.sql"
```

## 按审批范围限制私有网关

先确定账号端的 REVIEW_STATE，再用同一列选择私有网关的 CATALOG_STATE。两端的模板默认均为 disabled。新建实例建议使用 paid-once-scoped。需要限制申报金额时，先部署[每日申报额度](#每日申报额度)，账号端使用 paid-once-budget，网关仍选表中 scoped 一列。成员确认后还需要所有者签名时，另按[双人计费审批](#双人计费审批)设置账号端，使用相同的 scoped 网关。

| REVIEW_PROVIDER | paid-once-scoped 对应的网关模式 | paid-once 对应的网关模式 | 网关 Secret |
| --- | --- | --- | --- |
| openai | scoped-review-chat-stream | review-chat-stream | REVIEW_STREAM_OPENAI_API_KEY |
| xai | scoped-review-chat-xai | review-chat-xai | REVIEW_STREAM_XAI_API_KEY |
| deepseek | scoped-review-chat-deepseek | review-chat-deepseek | REVIEW_STREAM_DEEPSEEK_API_KEY |
| openrouter | scoped-review-chat-openrouter | review-chat-openrouter | REVIEW_STREAM_OPENROUTER_API_KEY |
| ark | scoped-review-chat-ark | review-chat-ark | REVIEW_STREAM_ARK_API_KEY |

**火山方舟**　私有网关受众路径固定为 `/ark/api/v3/chat/completions`。手机另行显示北京区域。请在升级前停用旧配置里预留的 ark 计费模式，更新账号、网关、客户端和手机后再按需启用。账号 REVIEW_MODEL 与网关 CHAT_MODEL 须使用同一已核对的模型或推理接入点 ID，且支持 max_tokens 和文本 SSE。为此实例单独创建密钥，勿复用模型列表或独立流式实例的密钥。向北京区域发送原文前，请确认数据处理要求和费用。当前仅完成模拟上游验证。

手机仍逐笔确认原文、模型和预算。领取成功后，账号 Worker 在原有的单次 rg- 票据上签入精确的 `p`，例如 `["openai","devkey-reviewed-text-v1"]`。客户端不能选择范围，私有票据也不会交给客户端。旧模式仅接受单个服务商。范围名不能单独使用，也不授予其他服务、桌面访问或管理员权限。

私有网关按 [ShipKey 请求规则](../../gateway/README.md#按请求方法和路径核对权限)限制为已配置的 prod 签发公钥和固定 POST 路径。下表仅列出网关访问服务商的出站地址，不要加入账号服务的入站规则。私有网关的受众地址仍包含服务商前缀。

| 服务商 | 固定出站地址 |
| --- | --- |
| OpenAI | `https://api.openai.com/v1/chat/completions` |
| xAI | `https://api.x.ai/v1/chat/completions` |
| DeepSeek | `https://api.deepseek.com/v1/chat/completions` |
| OpenRouter | `https://openrouter.ai/api/v1/chat/completions` |
| 火山方舟（北京） | `https://ark.cn-beijing.volces.com/api/v3/chat/completions` |

新模式通过 unless 要求专用范围，另外核对唯一受众、精确的权限列表、原始正文摘要、时限和撤销状态。D1 和 KV 均执行相同的范围检查。信任边界是账号 Worker 和专用签发密钥，网关不会独立验证手机生物识别。

**切换与回退**　先停止接收新申请，关闭账号计费，等待在途请求结束及原申请失效（至少 180 秒），核查两端的清理和控制状态。保持原有核销记录，先切网关，再启用对应的账号模式。模式不配套会拒绝转发，账号端可能已将申请标为已领取。不要重试原票据或自动改用旧模式。重新核对状态与上游用量后，再发起新的审批。回退时也要关闭并排空两端。无需为切换格式修改 D1 表或重装手机。

本地验收的 16 个 scoped 用例覆盖五家服务商的两种撤销方式、两种混用方向、KV 封禁和首段输出后的 D1 撤销。成功场景会先向私有网关提交已签名但范围缺失、错误、重排、重复、超额或受众为数组的票据，确认服务商调用和票据核销都为零，再核对有效票据最多转发一次。

环境为小写字母、数字或连字符，首尾不得为连字符，最多 48 字符。模型格式、上游地址、OpenRouter 限制见 [STREAM.md](../../edge/STREAM.md)。所有占位域名、密钥及 example-text 均需替换。模板保留关闭注册，新账号需要先按站点注册流程获准。

## 私有网关实时撤销

适用于上表两列中的私有网关模式。每个网关数据库只绑定一个完整 POST 地址、环境、签发公钥和模型。账号站点必须独占该签发密钥。管理动作作用于同一实例的**所有账号**，与 profile.json 的 owner 无关。日常禁用单个设备或某个账号请操作账号库。管理工具不会连接 Cloudflare，仅根据已验证的公开配置生成单条 SQL。拥有网关库写权限即能改变控制状态，须限制管理员和 API 令牌权限。

### 初始化与恢复

管理员按下节格式独立核实 profile.json，先执行 inspect-text。保持两端计费开关关闭，用同一公开配置生成下列文件，逐条检查。以下命令使用本地 D1，私有配置 private、工具 grant 和模型名须替换为实际值。正式操作请独立核对 Cloudflare 账号与目标数据库，切勿把本地结果当作远端状态。

```bash
umask 077
model=example-text
"$grant" inspect-text "$model" 32 < profile.json
"$grant" control-text "$model" init < profile.json > init.sql
"$grant" control-text "$model" status < profile.json > status.sql
wrangler d1 execute REVIEW_SPENT --local --config "$private" --file init.sql
wrangler d1 execute REVIEW_SPENT --local --config "$private" --file status.sql
```

init 只用于空控制表，已初始化时拒绝覆盖。status 应只返回一行。首次 enabled 为 0，resume_after 为 0。blocks 是保留的封禁条数，overdue 是到期超过 120 秒仍未清除的条数。overdue 应为 0。复制刚核实的 32 位小写十六进制 version 到变量 version。在预算、目标、限流、审批与恢复检查全部通过后，才单独批准恢复操作。

```bash
"$grant" control-text "$model" resume "$version" < profile.json > resume.sql
wrangler d1 execute REVIEW_SPENT --local --config "$private" --file resume.sql
wrangler d1 execute REVIEW_SPENT --local --config "$private" --file status.sql
```

两次输出都必须为一行，enabled 为 1，版本已变化，since 为生效时间。旧版本、时钟回退、恢复过早和范围不符不会更新。不要自动重试或用手工改表的方式跳过等待。最后再打开已核实的两个 Worker 计费开关。核对新审批能完成一次，重放和拒绝不会触发第二次上游访问。

### 封禁一笔或暂停整个实例

以下为两项独立操作，只执行需要的一项。把 Mac 显示的 43 字符申请编号填入 ticket。不要输入获取凭据、签名令牌或核对码。

```bash
"$grant" control-text "$model" block "$ticket" < profile.json > block.sql
wrangler d1 execute REVIEW_SPENT --local --config "$private" --file block.sql
```

block 按完整编号封禁，覆盖其剩余审批期。核实返回的 ticket 和 expires，重复执行只会延长或保留封禁。即使还没核销也可提前封禁。该回执只能证明网关写入了封禁记录，不能证明账号库存在该申请或服务商未计费。账号库使用 retire-text 单独撤回。每分钟清理至多 500 条到期封禁，清理延迟将继续阻止相应编号。

```bash
"$grant" control-text "$model" pause < profile.json > pause.sql
wrangler d1 execute REVIEW_SPENT --local --config "$private" --file pause.sql
wrangler d1 execute REVIEW_SPENT --local --config "$private" --file status.sql
```

pause 更换版本并冻结整个实例，确认 enabled 为 0。核销与权限判断使用同一条数据库语句。转发前、获得响应后和每批文本交付前会再次检查。已发出的调用与已交付的数据无法追回。每次检查都有 D1 读取成本，请测试跨区延迟。不要配置只读副本或缓存这些查询。

暂停网关不会阻止账号服务接收申请。立即停止两端入口并关闭相关开关。最后一笔申请后至少隔离 180 秒，核对没有待领取申请，且数据库 now 已到达 resume_after。暂停期间收到的申请也必须到期。按上节用最新版本恢复，重复暂停会重新计时。灾难恢复时保持服务断开，先暂停恢复的库，检查备份是否回退，轮换凭据并使用新的隔离库和签发公钥重新初始化。不能沿用恢复前的版本号。

### 从旧 KV 部署切换

未设置 REVIEW_REVOCATION 的旧网关继续要求独立 REVOCATIONS。按[快照格式](../../edge/README.md)从可信撤销记录每分钟刷新 revoked，撤销时立即重发。缺失、无效或超过 120 秒拒绝，禁止用定时空快照代替。仅在独立私有网关使用 d1-live。未知值或同时绑定两种来源都会拒绝。

切换前关闭两端和所有流量，继续维护旧快照，等待全部申请和票据过期，验证清理。备份后使用下列命令在旧网关库的隔离副本演练升级。control-upgrade 生成一条检查已用票据表结构的空查询，以及 review-spent.sql 中从 CREATE TABLE review_control 到文件末尾的新增语句。该补丁仅供旧库执行一次，保留原票据。执行前后核对 review_spent 的记录数与过期情况，若出现错误保持停用并排查已有表和索引。

```bash
"$grant" control-upgrade > control-upgrade.sql
wrangler d1 execute REVIEW_SPENT --local --config "$private" --file control-upgrade.sql
```

将撤销的环境保持暂停，重新核对长期禁用账号、设备和密钥。只有旧权限都已失效才切换，不能将旧 KV 当成已自动迁移。按上节初始化，移除网关 KV 绑定并设置新变量，先以 disabled 发布。若需回退同样先隔离并等到新旧票据均过期，重建可信撤销源，禁止直接复用旧快照。

## 登记和申请

Mac 普通用户在仓库及同步目录以外准备一份只含公开参数的 profile.json，并通过可信渠道核实。grant 指向已验真的 devkey-grant 绝对路径。客户端私钥为未加密的 0600 文件，同用户进程可能读取，请使用独立测试账号。不要向管理员发送私钥。

```json
{"site":"https://accounts.example.org","owner":"ACCOUNT_ID","target":{"gateway":"review.example.org","provider":"openai","environment":"demo","issuer":"ISSUER_PUBLIC_KEY"}}
```

```bash
umask 077
dir="$HOME/devkey-reviewed-client"
"$grant" inspect-text example-text 32 < profile.json
"$grant" init "$dir" < profile.json > enrollment.json
"$grant" inspect-text example-text 32 < "$dir/client.json"
```

两次离线计划都应显示相同的完整 POST 路径、签发公钥、模型、maxUses 为 1，以及 mayBill 与 promptStoredForReview 为 true。普通 inspect 只核对模型列表。

管理员通过独立渠道核实站点、账号、设备标识与登记公钥。在自己的可信终端生成 SQL，逐条复核后在选定的账号库操作。不得执行申请人直接提供的 SQL。每条登记必须返回且只返回该设备。已有只读设备不能自动取得计费权，建议新建设备密钥。

```bash
"$grant" enroll "$site" "$owner" "$device" < enrollment.json > enroll.sql
"$grant" enable-text "$site" "$owner" "$device" < enrollment.json > enable.sql
wrangler d1 execute "$db" --local --config "$config" --file enroll.sql
wrangler d1 execute "$db" --local --config "$config" --file enable.sql
```

获准测试后，在已完成实际登记的站点使用以下命令。正文从标准输入读取，单行最多 240 个 UTF-8 字节，限可见 ASCII、基本汉字和部分中文标点。可带一个末尾换行。输出上限 1 至 64。真实申请会将原文发送给账号站点，即使最终拒绝。

```bash
"$grant" request-text "$dir" example-text 32 < prompt.txt
```

手机登录对应站点，在「独立部署账号设置」点「查看计费生成申请」。多台客户端同时等待时，可[按编号查找待批申请](README.md#按编号查找待批申请)，只粘贴本次原始 43 位申请编号，选择计费生成。核对完整正文、环境、模型、输出上限、站点、设备、签发公钥及两端核对码。未知或不符直接拒绝。确认批准后再次确认并签名。保持 Mac 命令运行，每 5 秒查询。每个设备在 180 秒内只允许一笔，包含已结束的申请。批准后最多 60 秒可提交，受会话与申请到期时间限制。成功输出仅含 model、text、finishReason 的 JSON，视为不可信数据，禁止直接执行。

### 申报任务和费用

如需随申请附上任务或费用，将申请内容放在本地私有文件 `request.json`。不要把内容放入命令行、代码仓库或日志。先升级账号 Worker、手机应用和 grant 客户端。已有计费站点无需新增表或更改私有网关协议。旧手机可能无法打开带声明的申请。等待在途申请结束再回退版本。

```json
{
  "text": "只回复 OK",
  "details": {
    "title": "回归测试",
    "spend": {"limitUsd": 1.50, "estimateUsd": 0.11, "services": ["openai"]}
  }
}
```

先离线校验文件和模型参数。示例使用 openai，应替换为 `inspect-text` 核对过的实际目标。只返回检查结果，不读取设备密钥，不校验线上权限或余额。

```bash
"$grant" check-text-json openai example-text 32 < request.json
```

**下面命令会发起一笔申请，批准后可能计费。** 这一笔只选一个提交入口。已用 `request-text` 申请的任务请在手机上按原编号处理。不要把 JSON 文件作为纯文本提示提交。需要在私有终端显示二维码时，将 `--review-qr` 加在 32 后面。

```bash
"$grant" request-text-json "$dir" example-text 32 < request.json
```

- `details` 至少提供一项。标题为单行，最多 80 个字符。金额以美元计，精确到美分，最高 1,000,000。预计费用可省略，不能超过申报最高费用。可列出最多 20 个互不重复的服务名，使用 1 至 41 位小写英文字母、数字或连字符，首位不能是连字符。输入文件最大 4096 字节。正文、模型、输出上限及声明规范化后的 JSON 合计最多 1022 字节。过长会在提交前失败。
- 在 iPhone「申请方声明」中核对标题、金额与服务名，再核对实际目标、原文、输出上限和核对码。服务名仅用于说明，不会改变实际目标。**金额由申请方填写，DevKey 不估价，无法限制供应商实际扣款。** 普通模式允许申报为零，服务商仍有可能收费。可选的[每日申报额度](#每日申报额度)会拒绝零金额。
- 声明和正文由账号 Worker 一起加密存入待审队列。账号站点可见明文，二维码只带定位与比对信息。声明不进入模型请求、队列摘要或服务器返回的状态回执。请勿填写密码、密钥和敏感项目名。未附声明的申请保留原签名格式。此功能不改变 Codex 云端只读工具的权限。

### 每日申报额度

只用于独立部署的计费文本生成。一个账号 D1 内所有用户和设备共享额度。手机仍须逐笔签名。数据库按申请的 `limitUsd` 记账，忽略 `estimateUsd`。低报可能让实际费用超过额度，高报可能提前耗尽额度。**上线前仍须在供应商侧配置独立的用量和消费限制。** 手机的“不强制限额”和离线检查的 `spendEnforced: false` 仍适用于实际账单。

1. 选择全新的专用账号库和私有网关。保持两端计费关闭，完成上面的迁移、附加表、密钥和清理设置。请勿对正在计费的站点直接加表。
2. 在可信终端运行下列示例。三个参数依次为单笔最低、单笔最高和全站每日最高申报金额，单位均为**美分**，按非递减顺序填写 1 至 100000000 的整数。示例允许每笔 1.00 至 1.50 美元，每天最多 3.00 美元。将最低值和最高值设成相同即可按固定金额占用。先复核生成的 SQL，再应用到选定的账号库。以下操作只针对本地数据库。

```bash
"$grant" budget-schema 100 150 300 > budget.sql
"$grant" budget-status > balance.sql
wrangler d1 execute "$db" --local --config "$config" --file budget.sql
wrangler d1 execute "$db" --local --config "$config" --file balance.sql --json
```

3. 安装只做一次。查询必须恰好返回一行，核对 `min_cents`、`max_cents`、`daily_cents`，首次的 `reserved_cents` 和 `reservations` 都为 0，`remaining_cents` 为 300。空结果、报错或数值不符均须保持停用。远端要独立核对 Cloudflare 账号和数据库，再在远端安装和查询。不要用本地读数验收远端。
4. 核对私有网关使用上表对应的 `scoped-review-chat-*` 模式。先启用私有网关，最后将账号端 `REVIEW_STATE` 设为 `paid-once-budget`。只接受带有费用的 `request-text-json`，`services` 必须恰好包含当前 `REVIEW_PROVIDER` 一个名称。上面的 OpenAI 示例在对应站点可用。只有实际领取才消耗额度，单纯批准、拒绝、未领取前成功撤回均不占用。
5. 用 `balance.sql` 复查。以 D1 领取时间划分 UTC 日，`utc_day` 从 1970-01-01 起算，跨日后显示新日可用量。没有分账号明细。一次领取同时更新计数和票据，网关拒绝、断流、超时或客户端未收到结果都不会退回。额度用完时，已有批准可能仍显示为已批准，直到成功撤回或过期。请勿自动重试。跨日尚未过期的批准可使用新日额度。

演练时先用本地 `--reviewed` 的模拟供应商。示例限额下，先领取一笔 150 美分，再用两台客户端各签一笔 150 美分并同时领取。只能多一次转发，累计两笔共 300 美分，重复领取均失败。额度表仅保存最近领取日的汇总，外部备份、D1 日志与原审批表另行管理。不能用此表结算供应商账单。

停用时先关账号和私有网关，等待至少 180 秒并核对清理状态。保留原计数，不能改用旧模式继续领取。恢复备份或替换数据库可能丢失当天记录，请保持关闭直到跨过最后一次可能计费的 UTC 日，并完成下文的密钥轮换与恢复检查。恢复后重新核实额度、模式和访问许可。

### 双人计费审批

使用场景是同一个独立站点内，成员从登记的 Mac 发起计费文本申请，本人在 iPhone 核对全文，另一位指定所有者在自己的 iPhone 核对费用。两人都必须签名。一个站点只设一名所有者，成员资格沿用逐设备的计费许可。没有团队目录、代批或自动通知。现有计费站点保持原样。

**管理员准备**

1. 另建隔离站点和专用账号库。先按照上文保持两端计费关闭，完成基础迁移、附加表、每日申报额度和清理设置。使用同一版本的账号 Worker、手机和 Rust 工具。请勿把团队只读站点或正在计费的库改作双人站点。
2. 在该站点独立登记两个账号，验证公钥和完整账号编号。仅为成员的 Mac 设备开通计费。成员、客户端和所有者使用不同的密钥。把所有者的 43 位账号编号填入账号 Worker 的 `REVIEW_OWNER`。这个变量只在双人模式中设置。所有者本人不能在这个站点发起计费。
3. 复核下面的 SQL，先在本地演练一次。安装须在 `budget-schema` 之后，只执行一次。新命令沿用上节的三个美分限额和共享日额度。远端操作前须独立核实 Cloudflare 账号、D1 编号、备份和恢复方案。

```bash
"$grant" finance-schema > finance.sql
"$grant" finance-status > finance-status.sql
wrangler d1 execute "$db" --local --config "$config" --file finance.sql
wrangler d1 execute "$db" --local --config "$config" --file finance-status.sql --json
jq '{site,target}' profile.json | "$grant" cloud-pin "$member" "$device"
```

4. 查询须恰好返回一行，确认上下限、次数和余额与安装前一致。双人库只用 `finance-status`，普通的 `budget-status` 应返回零行。任一步失败都保持停用。将经独立核对的成员账号、设备编号、目标和 `dc1-` 指纹私下交给所有者保存，不能只信申请人临时提供的指纹。
5. 保持同一组 HTTPS 路径、两个独立 Cron 和私有服务绑定。先按目标服务启用 scoped 私有网关，最后设置账号 Worker 的 `REVIEW_STATE = "paid-once-dual"`。更换所有者、升级或恢复前先停用两端、等待至少 180 秒并核对旧票据、会话和额度。保留原计数，不能通过退回单人模式恢复服务。

**两人操作**

1. 所有者先登录正确站点，准备好登记时保存的成员客户端指纹。成员在 Mac 使用上面的 `request-text-json` 发起申请。不要转发领取密钥、原生成申请链接、二维码、正文或私有文件。
2. 成员在 iPhone 核对全文、核对码、目标、申报金额和指定所有者账号。点「同意共享摘要并申请计费」后再点「确认签名并交所有者复核」。如果只出现单人批准按钮，请停止并核实站点配置。拒绝不会生成可查看的摘要。
3. 成员收到确认回执后，点「复制费用复核链接」和「确认复制到本机」，通过已核实的私密渠道只交给指定所有者。也可以单独告诉对方 Mac 上的完整 43 位申请编号。关闭页面、切到后台或暂存回执后无法从该回执重新复制链接。
4. 所有者在同一站点已登录的空闲账号页打开链接。若系统没能转交链接，在「所有者复核成员费用」中手动粘贴链接或填写从成员处独立取得的完整编号。仅打开或粘贴不会联网查询或签名。另行输入登记时保存的客户端指纹，点「核对指纹并查找费用」。指纹只在本机比对。核对成员、客户端、编号、目标、模型、输出上限及申报最高费用。点「已核对费用，允许计费一次」和「确认所有者计费签名」，或拒绝。所有者看不到正文、标题和预计费用，无法替成员领取结果。
5. 原申请最多有效 180 秒，成员确认后最多剩 60 秒，受原截止时间和成员会话限制。所有者签名不会延长时限。成员点「查询领取状态」可区分等待复核、已复核未领取和已领取。成员领取前可撤回。所有者退出签名会话，或任一账号被停用后，未领取的许可无法使用。客户端会轮询，签名后可能立即领取。超时或结果不明时核对实际账单，不要自动重试。

**复核链接的边界**

- 链接含随机申请编号、签发和截止时间、客户端与所有者校验值。它不携带正文、金额、指纹原文或登录凭据。校验值是公开算法算出的，不能证明发件人身份。任何人都能制作链接，务必独立确认来源、成员和实际费用。指纹不匹配或链接异常时停止操作。
- 本机从成员提交决定前开始计时，最多 60 秒，受原申请和成员会话截止时间限制。iOS 请求仅复制到本机剪贴板并设置剩余时间。外部应用或收件人已保存的副本不会随之删除。链接不延长服务器期限，复制不代表仍可审批。页面只发送申请编号查找，以服务器实时返回的摘要和时限为准。到期后应回到发起端核对状态。

**数据与费用**　成员确认后，账号库在原申请行暂存明文费用摘要和按票据计算的 HMAC 校验值。摘要包含成员、设备、申请编号、时间、目标、所有者账号、模型、输出上限及申报最高费用。正文密文在成员决定时清除。所有者签名绑定此摘要、会话及截止时间。复核通过后原申请仍由过期清理任务删除，备份按运营方政策保留。供应商可能已收到请求，即使中途退出导致结果被丢弃，也不会退回已占用的申报额度。双人审批仍然无法限制供应商实际账单。

### 扫码或粘贴计费生成查找链接

使用同版 devkey-grant 和 iPhone 应用，账号 Worker 需支持按编号查询计费申请。无需新增公网路由和数据库表。先完成上面的计费登记，在 iPhone 打开「独立部署账号设置」，登录正确站点。保留账号页，结束其他正在核对的操作。**下方命令会发起一笔实际申请**，只在需要生成时运行一次。如果已发过申请，请用上面的完整编号查找，勿为补打二维码重复申请。

```bash
"$grant" request-text "$dir" example-text 32 --review-qr < prompt.txt
```

需要粘贴时，在发起申请前把 `--review-qr` 换成 `--review-link`。两个选项都省略时沿用原流程。标准输入读取短句，标准输出只用于最终结果。可选提示要求标准输出和错误输出连接同一前台终端，检测到 SSH、Codex、CI 标记或终端尺寸不足以显示二维码时会在提交前退出。请在自己的私有终端使用，关闭会话记录、录屏和自动截图。

1. 客户端核对待批回执后在错误输出显示二维码或链接。保持进程运行，仍按原时限等待和领取。若提交以后终端条件改变导致提示无法显示，使用当前屏幕上的原始申请编号。关闭终端不会撤销申请。
2. 用系统相机扫描，或点「粘贴计费生成查找链接」，输入完整的 `devkey-pair://generation/v1/` 链接。扫码只会在空闲、已登录对应账号的前台页面暂存链接。不会切换账号、发起查询或覆盖审核中的内容。相机唤起失败时可按原编号查找。
3. 核对站点、账号和计费申请编号。点「核对链接并查找计费申请」后，手机仅向当前登录站点查询这一笔。只读模型列表链接不能在这里使用。核对失败时不会显示收到的正文或改查其他申请。切到后台会清除查找和未完成的确认。
4. 确认是本人发起的请求，逐项核对原文、模型、输出上限、环境、客户端、签发公钥与原终端核对码。只有点「已核对，批准一次计费生成」再点「确认签名并允许计费」才会签名批准。拒绝同样需要单独确认。

链接包含时间、一次性申请编号和核对摘要。它不含站点地址、正文原文、登录凭据或领取密钥。任何人都能构造链接，不能凭链接确认发起人。摘要可能让掌握其他字段的人核对猜测的短句，请勿使用敏感正文。提示会留在终端滚动记录中，链接也可能进入剪贴板或被其他应用截获。不要转发或上传。查找期限沿用原申请的 180 秒，不能延长或重发。

## 在 iPhone 查看或撤回

批准后留在当前界面，手机默认仅保留查询和核对所需的回执信息。点「查询领取状态」查看当前状态。若决定回执丢失，也可核对这笔申请。要取消时，点「撤回本次批准」，核对编号后再次确认。只有原审批会话可以执行。此操作只会减少权限，使用当前登录会话，不能批准任何新请求。要先处理其他模型申请，可点「暂存回执并返回」，按[多笔云端回执说明](README.md#暂存多笔云端回执)逐笔核对。暂存不包含计费正文。切换申请会关闭未暂存的回执。折叠页面、进入后台或会话到期会清空列表，单笔到期只移除该笔。清除本机回执不会撤销云端授权。

领取和撤回只能有一方成功。查询结果只反映查询时的状态，Mac 每 5 秒轮询，实际可撤回的时间可能很短。已领取表示账号服务已经消耗批准，即使网关未完成或未发生费用也无法撤回。未收到成功回执时不要假定撤回成功，请核对发起端和服务商。不要用撤回代替预算控制。

### 随计费回执回看声明

两笔申请相似时，可以在手机上对照签署时的任务标题、申报费用和服务名。**每笔默认关闭。** 只适用于带有[申请方声明](#申报任务和费用)的计费生成。此选择只影响手机临时显示，服务端和模型提供方收不到这个偏好。

1. 签名前核对完整申请、来源和核对码。需要回看时点「随本次回执保留任务与费用声明」。再次点击可取消。改变选择会取消正在等待的签名确认。单独点击这个选项不会签名。
2. 本人签名批准后，在当前回执点「查看签署时的任务与费用」。拒绝不保留声明。即使批准回复丢失，手机仍可显示当时签署的内容。**本地显示不能证明批准已送达、已领取或实际发生了费用。** 如需马上撤回，请先核对编号，用回执上方的撤回按钮连续确认两次。
3. 点「暂存回执并返回」可切换申请。列表不显示声明。重新打开对应回执，核对完整编号、客户端和核对码，再展开声明。查看和清除均不联网，会取消尚未提交的撤回确认。点「仅清除此声明」仍可查询领取状态或撤回批准。
4. 声明只随这笔回执保留在当前账号页内存中，期限从申请发出起算，最长 180 秒。系统暂时中断操作会收起声明。移除回执、确认终态、收起账号页、切到后台或登录失效会清除对应记录。没有暂存的回执在切换申请时清除。找回未领取批准不能从服务器恢复声明、正文或模型。

### 找回未领取的计费批准

批准后切到后台、移除了本机回执或没有收到批准回复时，保持原账号登录，在「独立部署账号」中点「查看未领取计费批准」。**客户端可能每 5 秒就尝试领取一次。** 若有误，请尽快核对，勿再次发起生成。

1. 比对站点、账号、Mac 发起端显示的完整 43 位申请编号和客户端 ID。每页最多 6 笔。点「下一页未领取计费批准」在线翻页。重新点「查看未领取计费批准」从头查询。
2. 点「核对未领取计费批准 1」在本地打开第一笔回执。审批时账号服务已经删除正文，无法从回执还原提示词、原模型、签发目标或核对码。仅当本页还暂存着完全对应的回执时才会显示原核对码。
3. 点「查询领取状态」只查这一笔。要取消，点「撤回本次批准」再点「确认撤回这笔批准」。已领取、过期、拒绝、撤回、失去计费访问权的申请和其他登录的记录均不会出现在新查询中。**空列表不能证明撤回成功或没有计费。**
4. 「关闭未领取授权列表」或切到后台会清空当前页。每页最长显示 60 秒，受最早到期的批准和登录有效期限制。翻页不会锁定队列、延长领取时间或发起生成。退出后重新登录无法找回原登录的批准。

先更新账号 Worker，再更新手机。已启用单次计费生成的站点沿用原接口和表结构。旧服务或无法核实会话时手机会提示查询失败。模型列表请单独使用[查看未领取授权](README.md#找回未领取的模型列表授权)。

本地验收用本页的 --reviewed 命令。测试程序暂停模拟客户端的领取，用新的手机页面和原审批会话向本地 D1 找回并撤回，核对原客户端无法领取、模拟服务商收到零次请求。另检查翻页时客户端被停用、上一页最后一笔被领取以及撤回和领取同时发生的结果。无需为此验收打开真实付费服务。

## 在 iPhone 只停用一台设备的计费许可

适合设备仍需普通目录访问、但希望停止该设备继续提交或领取计费文本生成的情形。按账号和设备生效。同一账号下的其他设备、同一设备在其他账号的许可、登录会话和 Mac 配对都保留。

**停用后不能用原设备密钥重新开通。** 重新开通需要新设备密钥和重新登记。设备遗失时还需评估[撤销全部路由](README.md#在-iphone-管理本站全部云端客户端)。已交给供应商的请求仍可能计费。

### 站点配置

只在已经独立验收的隔离计费站点启用。沿用 `review-schema.sql`、有效的 `REVIEW_STATE` 和 `REVIEW_LIMIT`。如果计费本来就关闭，请直接用[管理员工具](../admin/README.md#只停用单台设备的计费文本生成)清理许可，无需为管理功能打开计费。

1. 在账号 Worker 私有配置的现有 `[vars]` 内设置 `REVIEW_CLIENT_MANAGERS`。值为经独立核实的本站账号 ID，最多 32 个，每个 43 个字符，多个用英文逗号分隔，不加空格。任何无效项均导致整份名单不可用。不要提交真实名单。
2. 重新部署账号 Worker，额外精确放行 HTTPS `POST /v1/streams/clients`，禁用重定向、缓存和请求体日志。该功能无需配置 `GRANT_CLIENT_MANAGERS`、邀请或目录签发。两份名单各自生效。未配置新名单时入口返回 404。移除名单并重新部署可关闭管理入口，历史停用仍有效。
3. 登录名单内账号，点「管理设备计费许可」。每页最多四台，含手工登记和已撤销的设备。区分「未开通计费」「计费许可开启」「计费许可已停用」和设备登记状态。已撤销设备上的残留许可可用管理员工具清理。界面没有开通权限的操作。
4. 点开设备，核对站点、账号、完整设备编号和当前路由指纹。可从可信登记副本取得编号，在本机用下方命令计算对照指纹。先将 `owner` 和 `device` 设为已核实的完整公开编号。`profile.json` 使用上文的公开配置。

```sh
jq '{site,target}' profile.json | "$grant" cloud-pin "$owner" "$device"
```

5. 确认范围后依次点「仅停用计费文本生成」「确认签名停用计费」，本人通过生物识别确认。手机使用本站账号密钥，签名只适用于当前账号、会话、路由和设备的计费停用操作，30 秒内有效。详情保留最多一分钟。切到后台或过期后重新核对。
6. 手机核对写入回执，并用新请求再次读回该设备后才显示「已复查」。断线、切换账号或结果不明时先从列表重新查询，不自动重试。验收时让隔离客户端在批准后暂停领取，停用后再尝试领取，核对无法取回、供应商未收到新请求、普通登记和其他账号未变化。不要用真实计费请求做首轮演练。

## 升级与轮换

从 b2368db 或更早预览版升级时，先关闭两个计费入口，停止相关流量，核实服务商用量，并等待至少 180 秒。不要直接恢复旧明文行。旧表结构保持不变。在确认目标库和备份策略后，仅对已有附加表的部署应用下列补丁。新安装已含索引，不需重复安装。

```sql
-- Account DB only
DELETE FROM review_requests WHERE expires<=unixepoch();
CREATE INDEX IF NOT EXISTS review_requests_expiry ON review_requests(expires,ticket);
```

```sql
-- Private gateway DB only
DELETE FROM review_spent WHERE expires<=unixepoch();
CREATE INDEX IF NOT EXISTS review_spent_expiry ON review_spent(expires,ticket);
```

核对两端没有残留旧记录，检查旧备份以及 D1 时间点恢复的留存期，配置独立的 REVIEW_STORE_KEY 和两个 Cron，确认只有账号站点允许新增的 status 路径。两端升级后先在关闭计费的状态下验收，最后升级客户端并重新核对授权。轮换存储密钥也必须先停止新申请、等待在途操作结束并清理旧记录。缺少密钥、明文旧行、无法验证的密文均不能继续原审批。

## 只读检查

在解压并校验的本地副本执行。下例使用指定配置对应的 Wrangler 本地数据库，不会连接生产环境。检查远程环境前先独立确认实际的 Cloudflare 账号和 D1 标识。使用 Bash，保持管道失败可见。

```bash
set -o pipefail
"$grant" cleanup-query account > account-check.sql
"$grant" cleanup-query gateway > gateway-check.sql
wrangler d1 execute DB --local --config "$config" --json --file account-check.sql |
  "$grant" check-cleanup account
wrangler d1 execute REVIEW_SPENT --local --config "$private" --json --file gateway-check.sql |
  "$grant" check-cleanup gateway
```

两条静态查询仅取聚合数据，检查过期索引、记录格式和过期积压。每次定时任务最多删除 500 条，以数据库时间为准。超过到期时间 120 秒仍未清除、旧明文格式、缺失索引或无效查询结果都会返回非零退出码。若失败，请保持计费关闭，复核触发记录、数据库和队列容量。检查可能扫描整表并产生读取费用。空表不能证明 Cron 已运行。格式检查也不能证明每个密文可解密，仍须做带测试短句的审批演练。

备份恢复期间在两条 check-cleanup 命令末尾加 `--restored`。此模式额外要求两端申请与消费表为空、所有计费登记均已停用。此项补充普通账号恢复检查。它不会核实云端资源身份、修改配置或开放流量。

使用 d1-live 时，另外核对私有网关控制表。用同一份经核验的公开配置生成 status.sql 并审阅，保留管道错误检查。

```bash
set -o pipefail
"$grant" control-text "$model" status < profile.json > status.sql
wrangler d1 execute REVIEW_SPENT --local --config "$private" --json --file status.sql |
  "$grant" check-control
```

缺行、索引缺失、封禁清理积压或时间与状态不一致时检查失败。灾难恢复时在 check-control 后加 `--restored`，额外要求控制表处于关闭状态、等待时间归零且封禁记录已自然清空。即使检查成功，仍须分别核对两个 check-cleanup 报告、库的身份、审批入口和实际隔离时间。新建的未启用空库也能通过状态检查。

## 撤回、退出与恢复

- 管理员用 `"$grant" retire-text "$site" "$owner" "$device" "$ticket" < enrollment.json` 生成撤回语句。ticket 是 Mac 显示的完整 43 字符申请编号。仅对待审、已批准但未提交的申请生效。执行后确认返回相同编号。没有返回时请核实状态，不能认定已撤回。
- 站点管理员可直接按[只停用单台设备的计费文本生成](../admin/README.md#只停用单台设备的计费文本生成)核对账号清单，用 `devkey-accounts disable-text-access` 交互确认并回读。使用与账号站点和 D1 UUID 一致的已核验管理计划。已完成停用时跳过下一条手动 SQL。
- 对设备使用 `"$grant" disable-text "$site" "$owner" "$device" < enrollment.json` 生成停用计费权限的语句。确认返回对应设备。重新启用需要新设备密钥和重新登记。撤销整个设备另用 revoke。退出审批会话、禁用或撤销设备在账号服务下一次检查生效。系统在提交前及返还结果前核查，已交给服务商的操作无法追回。
- 定期核对两端清理结果及备份过期策略。切勿提前删除未到期的防重放记录。检查日志、时钟和费用。
- 暂停或恢复时先关闭两端开关及流量，撤销会话、设备、签发与服务商凭据。清空申请并禁用所有计费登记。核对使用记录，至少隔离 180 秒，轮换密钥，重新确认预算、授权与当前撤销来源，再从关闭状态重新验收。普通账号恢复流程不验证这两套附加表。
