# 在 iPhone 批准一次计费文本生成

开发预览，默认关闭。一个实例只绑定一家服务商和一个模型。申请人需要本站账号、独立登记的 Mac 客户端和单独的计费许可。手机签名只适用于本次显示的原文、模型、输出上限、站点、客户端及目标。无法用来批准 Mac 系统权限、任意命令、其他请求或自动重试。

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

预期 23 条 Verified one-shot review。使用本地 workerd、D1、KV、真实服务绑定和 Rust 客户端的测试回环通道，服务商、用户身份、手机网络与生物识别均为模拟。Native Shell 在无窗口环境中操作审批页面，测试签名交给实际账号 Worker 验证。含四个目标、并发领取、篡改正文或预算、重复提交、异账号、审批期间及处理期间撤销、错误签发密钥、断流、原审批会话单笔撤回、并发领取和撤回、密钥缺失或复用、篡改存储、定时清理与恢复检查。不得把测试夹具中的密钥用于部署。

## 为隔离测试站点准备两套 Worker

1. 备份并核对 [独立账号服务](../../cloud/PACKAGE.md)。准备两个独立 D1 数据库和独立 KV，先在本地副本演练。账号库应用普通 0001 至 0004 迁移后，另行执行 [review-schema.sql](../../cloud/review-schema.sql)。网关专用库只执行 [review-spent.sql](../../edge/review-spent.sql)。额外表不能通过普通账号升级自动安装。网关不能绑定账号库。
2. 将 [账号模板](wrangler.review-account.example.toml) 和 [网关模板](wrangler.review-gateway.example.toml) 分别复制到相应构建目录作为新配置，勿覆盖现有站点。使用独立 Worker 名、D1、KV 和限流编号。已有账号站点应保留原有身份及迁移记录，只合并新增配置。设定 REVIEW_GATEWAY_SERVICE 的 service 为私有网关名。网关关闭 workers.dev、预览和所有公网路由。GATEWAY_HOST 用于匹配签名，无需开公网 DNS。账号域名可规划为 accounts.datamatrix.cc，签名主机可规划为 review.datamatrix.cc，示例未实际部署。
3. 参照[管理员准备](README.md#站点管理员准备)，在可信终端用 `devkey-grant issuer-key "$HOME/devkey-review-issuer"` 新建独立签发密钥。仅将 issuer.seed 经 Wrangler Secret 输入账号 Worker 的 REVIEW_SEED。公钥写入 REVIEW_PUBLIC_KEY 和 REVIEW_ISSUER_ED25519。禁止复用读权限、池、直接流式模式或任何其他站点的签发密钥。模型、环境、签名主机在两份配置中逐项相同。仅向网关提供对应的服务商 Secret。另用 `devkey-grant storage-key "$HOME/devkey-review-storage"` 生成独立的 256 位存储密钥。新建目录权限 0700，review.key 文件权限 0600，文件内容为未加密的 Base64URL。请存放在管理员专用加密卷上，避开仓库、同步目录和共享终端。只通过 Wrangler Secret 的标准输入将其提供给账号 Worker 的 REVIEW_STORE_KEY。切勿将此密钥复制给客户端、网关或数据库。严禁复用签发密钥。
4. 维护独立的 REVOCATIONS。按 [快照格式](../../edge/README.md)从可信撤销记录刷新 revoked，更新间隔不超过一分钟，撤销时立即重发。快照缺失、失效或超过 120 秒时拒绝。此预览不提供生产级自动发布器，不要用定时空快照代替真实记录。未准备好时保持关闭。
5. 先保持 disabled，在两份构建目录分别运行 `wrangler deploy --dry-run --config wrangler.toml`。下面的数据库命令只影响 Wrangler 的本地副本。变量指向已核对的配置、数据库名和完整源码目录。实际部署必须在目标环境重新执行并验证迁移，先上线关闭状态的私有网关，再配置账号服务和私有绑定。只给账号站点开放正常登录和 POST `/v1/streams/request`、`/v1/streams/next`、`/v1/streams/decide`、`/v1/streams/collect`、`/v1/streams/status` 五个路径。关闭重定向、缓存和内容日志。使用受控注册和 HTTPS。
6. 两个专用模板均须保留 REVIEW_CLEANUP 为 expired-only 及每分钟一次的 Cron。先完成附加表安装。通过 Cloudflare 触发记录确认两端分别有成功执行，并核对下方状态检查。即使计费关闭也应保留清理，直至确认旧申请和票据已过期且清空。核对登记及限额后才将私有网关 CATALOG_STATE 改为下表模式，最后将账号 REVIEW_STATE 改为 paid-once。启用前先演练停用与恢复。

```bash
wrangler d1 migrations apply "$db" --local --config "$config"
wrangler d1 execute "$db" --local --config "$config" --file "$source/cloud/review-schema.sql"
wrangler d1 execute "$spent" --local --config "$private" --file "$source/edge/review-spent.sql"
```

| REVIEW_PROVIDER | CATALOG_STATE | 网关 Secret |
| --- | --- | --- |
| openai | review-chat-stream | REVIEW_STREAM_OPENAI_API_KEY |
| xai | review-chat-xai | REVIEW_STREAM_XAI_API_KEY |
| deepseek | review-chat-deepseek | REVIEW_STREAM_DEEPSEEK_API_KEY |
| openrouter | review-chat-openrouter | REVIEW_STREAM_OPENROUTER_API_KEY |

环境为小写字母、数字或连字符，首尾不得为连字符，最多 48 字符。模型格式、上游地址、OpenRouter 限制见 [STREAM.md](../../edge/STREAM.md)。所有占位域名、密钥及 example-text 均需替换。模板保留关闭注册，新账号需要先按站点注册流程获准。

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

手机登录对应站点，在「独立部署账号设置」点「查看计费生成申请」。核对完整正文、环境、模型、输出上限、站点、设备、签发公钥及两端核对码。未知或不符直接拒绝。确认批准后再次确认并签名。保持 Mac 命令运行，每 5 秒查询。每个设备在 180 秒内只允许一笔，包含已结束的申请。批准后最多 60 秒可提交，受会话与申请到期时间限制。成功输出仅含 model、text、finishReason 的 JSON，视为不可信数据，禁止直接执行。

## 在 iPhone 查看或撤回

批准后留在当前界面，手机仅在内存保留本次申请标识。点「查询领取状态」查看当前状态。若决定回执丢失，也可核对这笔申请。要取消时，点「撤回本次批准」，核对编号后再次确认。只有原审批会话可以执行。此操作只会减少权限，使用当前登录会话，不能批准任何新请求。切换操作、折叠页面、进入后台、会话或申请到期会清除本机回执，不会因此撤销云端授权。

领取和撤回只能有一方成功。查询结果只反映查询时的状态，Mac 每 5 秒轮询，实际可撤回的时间可能很短。已领取表示账号服务已经消耗批准，即使网关未完成或未发生费用也无法撤回。未收到成功回执时不要假定撤回成功，请核对发起端和服务商。不要用撤回代替预算控制。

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

## 撤回、退出与恢复

- 管理员用 `"$grant" retire-text "$site" "$owner" "$device" "$ticket" < enrollment.json` 生成撤回语句。ticket 是 Mac 显示的完整 43 字符申请编号。仅对待审、已批准但未提交的申请生效。执行后确认返回相同编号。没有返回时请核实状态，不能认定已撤回。
- 对设备使用 `"$grant" disable-text "$site" "$owner" "$device" < enrollment.json` 生成停用计费权限的语句。确认返回对应设备。重新启用需要新设备密钥和重新登记。撤销整个设备另用 revoke。退出审批会话、禁用或撤销设备在账号服务下一次检查生效。系统在提交前及返还结果前核查，已交给服务商的操作无法追回。
- 定期核对两端清理结果及备份过期策略。切勿提前删除未到期的防重放记录。检查日志、时钟和费用。
- 暂停或恢复时先关闭两端开关及流量，撤销会话、设备、签发与服务商凭据。清空申请并禁用所有计费登记。核对使用记录，至少隔离 180 秒，轮换密钥，重新确认预算、授权与撤销快照，再从关闭状态重新验收。普通账号恢复流程不验证这两套附加表。
