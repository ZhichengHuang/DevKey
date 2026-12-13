# 在 iPhone 批准一次计费文本生成

开发预览，默认关闭。一个实例只绑定一家服务商和一个模型。申请人需要本站账号、独立登记的 Mac 客户端和单独的计费许可。手机签名只适用于本次显示的原文、模型、输出上限、站点、客户端及目标。无法用来批准 Mac 系统权限、任意命令、其他请求或自动重试。

**适用范围**　只使用隔离账号和无敏感信息的测试短句。批准后可能产生费用，输出上限不等于金额上限。客户端关闭、断线、撤销、返回错误、没收到结果都可能发生在服务商收到请求之后。请在服务商侧配置预算和告警。

**数据流**　客户端通过 HTTPS 将原文交给账号站点。受信任的管理员和数据库备份可能看到原文。待审时 D1 保存明文，批准或拒绝后清空 details，暂存摘要及状态。无人处理的申请过期后仍需清理。批准后领取时，账号服务以私有服务绑定向指定网关发送已签名的规范正文，网关使用自己的专用密钥请求服务商。账号服务和服务商能看到生成结果。客户端只收到完整、通过检查的结果，不会拿到 sk1 或服务商密钥。不要记录请求、响应、会话、密钥、原文或审批回执。

## 先在本地验收

使用同一预览包中已验证的源码。把 DevKey-accounts.zip 和 DevKey-edge.zip 分别校验后解压到两个新目录，将绝对路径存入 ACCOUNTS_DIR 和 EDGE_DIR。按 [基础步骤](README.md#在本地复测)安装 Rust、Python 3.11+、Node 24、Miniflare，设置 NODE_PATH 和 CARGO_TARGET_DIR。在源码根目录运行。先执行不带 --offline 的构建准备本地 Cargo 缓存。

```bash
cargo test --locked --manifest-path phone/Cargo.toml --lib paid_review
cargo test --locked --manifest-path deploy/grant/Cargo.toml
cargo build --locked --manifest-path deploy/grant/Cargo.toml
python3 -I .github/kit/check-grant-client.py
node deploy/grant/check.cjs "$ACCOUNTS_DIR" "$EDGE_DIR" --reviewed
```

预期 18 条 Verified one-shot review。使用本地 workerd、D1、KV、真实服务绑定和 Rust 客户端的测试回环通道，服务商、用户身份、手机网络与生物识别均为模拟。Native Shell 在无窗口环境中操作审批页面，测试签名交给实际账号 Worker 验证。含四个目标、并发领取、篡改正文或预算、重复提交、异账号、审批期间及处理期间撤销、错误签发密钥、断流。不得把测试夹具中的密钥用于部署。

## 为隔离测试站点准备两套 Worker

1. 备份并核对 [独立账号服务](../../cloud/PACKAGE.md)。准备两个独立 D1 数据库和独立 KV，先在本地副本演练。账号库应用普通 0001 至 0004 迁移后，另行执行 [review-schema.sql](../../cloud/review-schema.sql)。网关专用库只执行 [review-spent.sql](../../edge/review-spent.sql)。额外表不能通过普通账号升级自动安装。网关不能绑定账号库。
2. 将 [账号模板](wrangler.review-account.example.toml) 和 [网关模板](wrangler.review-gateway.example.toml) 分别复制到相应构建目录作为新配置，勿覆盖现有站点。使用独立 Worker 名、D1、KV 和限流编号。已有账号站点应保留原有身份及迁移记录，只合并新增配置。设定 REVIEW_GATEWAY_SERVICE 的 service 为私有网关名。网关关闭 workers.dev、预览和所有公网路由。GATEWAY_HOST 用于匹配签名，无需开公网 DNS。账号域名可规划为 accounts.datamatrix.cc，签名主机可规划为 review.datamatrix.cc，示例未实际部署。
3. 参照[管理员准备](README.md#站点管理员准备)，在可信终端用 `devkey-grant issuer-key "$HOME/devkey-review-issuer"` 新建独立签发密钥。仅将 issuer.seed 经 Wrangler Secret 输入账号 Worker 的 REVIEW_SEED。公钥写入 REVIEW_PUBLIC_KEY 和 REVIEW_ISSUER_ED25519。禁止复用读权限、池、直接流式模式或任何其他站点的签发密钥。模型、环境、签名主机在两份配置中逐项相同。仅向网关提供对应的服务商 Secret。
4. 维护独立的 REVOCATIONS。按 [快照格式](../../edge/README.md)从可信撤销记录刷新 revoked，更新间隔不超过一分钟，撤销时立即重发。快照缺失、失效或超过 120 秒时拒绝。此预览不提供生产级自动发布器，不要用定时空快照代替真实记录。未准备好时保持关闭。
5. 先保持 disabled，在两份构建目录分别运行 `wrangler deploy --dry-run --config wrangler.toml`。下面的数据库命令只影响 Wrangler 的本地副本。变量指向已核对的配置、数据库名和完整源码目录。实际部署必须在目标环境重新执行并验证迁移，先上线关闭状态的私有网关，再配置账号服务和私有绑定。只给账号站点开放正常登录和 POST `/v1/streams/request`、`/v1/streams/next`、`/v1/streams/decide`、`/v1/streams/collect` 四个路径。关闭重定向、缓存和内容日志。使用受控注册和 HTTPS。
6. 核对登记及限额后才将私有网关 CATALOG_STATE 改为下表模式，最后将账号 REVIEW_STATE 改为 paid-once。启用前先演练停用与恢复。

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

## 撤回、退出与恢复

- 管理员用 `"$grant" retire-text "$site" "$owner" "$device" "$ticket" < enrollment.json` 生成撤回语句。ticket 是 Mac 显示的完整 43 字符申请编号。仅对待审、已批准但未提交的申请生效。执行后确认返回相同编号。没有返回时请核实状态，不能认定已撤回。
- 对设备使用 `"$grant" disable-text "$site" "$owner" "$device" < enrollment.json` 生成停用计费权限的语句。确认返回对应设备。重新启用需要新设备密钥和重新登记。撤销整个设备另用 revoke。退出审批会话、禁用或撤销设备在账号服务下一次检查生效。系统在提交前及返还结果前核查，已交给服务商的操作无法追回。
- 账号库定期运行 `DELETE FROM review_requests WHERE expires<=unixepoch();`，网关库定期运行 `DELETE FROM review_spent WHERE expires<=unixepoch();`。安排并验证定时清理和备份过期策略。切勿提前删除未到期的防重放记录。检查日志、时钟和费用。
- 暂停或恢复时先关闭两端开关及流量，撤销会话、设备、签发与服务商凭据。清空申请并禁用所有计费登记。核对使用记录，至少隔离 180 秒，轮换密钥，重新确认预算、授权与撤销快照，再从关闭状态重新验收。普通账号恢复流程不验证这两套附加表。
