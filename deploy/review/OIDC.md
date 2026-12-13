# 在手机批准后核验 GitHub Actions 身份

开发预览，适用于自行托管的公开 GitHub.com 仓库。每次导出同时要求三项证据。

1. GitHub 的 accounts.yml 首次运行成功，源仓库、main、提交号及原始归档与申请相符。
2. iPhone 专用密钥已签署本次账号包、Worker 和目标站点。批准仍有效且未撤销。
3. 同一仓库、同一提交上的 devkey-export.yml 手动任务向发布机提交短期 OIDC 身份，响应本次独有的随机核对值。

使用 init-oidc 的导出模式成功后只在可信发布机生成一份指定的 DevKey-accounts.zip。工作流收到空的 HTTP 204，拿不到文件、手机签名或 Cloudflare 凭据。工具不会上线、授予 macOS 管理员权限或阻止其他持有者自行使用原 ZIP。请先在隔离站点演练。

需要上传隔离候选版本时，请先完成下列启用前检查和接收端准备，再按[专用流程](#上传单个-worker-的候选版本)操作。两种模式分别建目录。

## 启用前

- 参照 [发布审批](README.md) 编译 devkey-review 或核验同版本 Apple Silicon 工具包。工具包内的发布审批说明名为 REVIEW.md。保留专用发布公钥和可信的审批渠道。不要把发布目录放入仓库或同步盘。
- 保护 main 和两个工作流文件，限制谁能合并、触发任务或更改部署环境。建立 GitHub Environment `devkey-export`，仅允许 main，配置所需复核人并禁止自批。工具核实签名中的环境名，无法证明 GitHub 的保护规则已正确设置。
- 在环境变量中设置 `DEVKEY_EXPORT_HOST`，只填受控的独立接收域名，如 `review-ci.example.org`。与账号 Worker 的目标域名分开。限制变量的修改权限。信任接收机和终止 HTTPS 的代理，它们能看到短时身份令牌。不要填第三方调试站点。
- 审核 [工作流模板](devkey-export.yml.example)，在自己的仓库按指定名称放置为 `.github/workflows/devkey-export.yml`。模板没有在 DevKey 主仓库启用。它只支持 workflow_dispatch，唯一的任务权限是 id-token 写入，不检出代码。禁止添加输出请求头、令牌或环境的步骤。无需设置仓库密钥。
- 先合并并审核模板，再在 main 手动运行 accounts.yml 构建同一提交的账号包。导出任务也必须运行在该提交。若 main 前进，需要为新提交重新构建和审批。不要改用旧标签或重跑已失败的任务。

## 接收端

发布机运行普通用户进程。仅在已有有效批准且原归档摘要相符时，export-oidc 才会临时监听 127.0.0.1 的 48736 端口。不要开放该端口到外网。让同机受信任的 HTTPS 反向代理只转发指定域名的单一路径，保留原始 Host 和 Authorization，使用 HTTP/1.1，禁用缓存、请求日志、重定向、重试和请求追踪。此代理以及能抢占本地端口的进程必须可信。请使用隔离的单用户发布机并设置入口限流。

以下为已有 HTTPS 代理的 Caddy 路由片段示例。将域名改成自己的值，按实际环境配置证书和访问策略。不要覆盖其他站点。若经 Cloudflare 接入，请确保到源站的连接经过认证和加密，并核对代理没有记录或改写请求头。

```caddyfile
review-ci.example.org {
    @proof {
        method POST
        path /v1/devkey/export
    }
    handle @proof {
        reverse_proxy 127.0.0.1:48736 {
            transport http {
                versions 1.1
                keepalive off
            }
        }
    }
    handle {
        respond 404
    }
}
```

回调不接受正文、Cookie、Origin 或重复请求头。只处理一个连接。外部探测、错误回调或代理插入多余请求头都可能导致本次监听退出。此时不要改用旧导出命令。命令最长等待连接 240 秒，读取请求头最多 5 秒，并受手机批准截止时间限制。核验涉及 GitHub 公钥及构件 API，请预留时间。代理上游超时应允许该组查询完成。

## 逐次导出

下面的 tool 指向核验过的程序。新建目录使用 init-oidc，不能将已有的 init 或 init-github 目录直接升级成 OIDC 目录。先按发布审批说明核实仓库数字 ID、发布公钥指纹、账号域名与 Worker。示例使用 macOS 剪贴板，Linux 可以用经核实的公开密钥文件作为标准输入。

```sh
umask 077
tool="$HOME/.cache/devkey-review/debug/devkey-review"
gate="$(cd "$HOME" && pwd -P)/accounts-oidc"
repo=owner/project
repo_id=123456
receiver=review-ci.example.org
"$tool" check-oidc-keys
pbpaste | "$tool" init-oidc "$gate" "$repo" "$repo_id" accounts.example.org staging-worker "$receiver"
```

check-oidc-keys 只访问 GitHub 官方 JWKS，检查 HTTPS 和公钥格式。成功不能证明真实身份令牌或回调可用。按发布审批说明设置 run 为账号构建编号，archive 为未改动的 Actions 外层构件 ZIP。

```sh
"$tool" check-github "$gate" "$run" "$archive"
"$tool" request-github "$gate" "$run" "$archive" | pbcopy
"$tool" open "$gate"
```

在 iPhone 的「离线发布审批」中核对完整申请、提交、构建运行、内部 ZIP 摘要、Worker 和目标，签名后经可信渠道传回。手机显示的是账号包申请。发布机单独核验工作流身份。将 id 设为本次完整申请编号。完成下面两条命令，核实状态为 approved 且 oidc.receiver 和 oidc.workflow 与计划一致。

```sh
pbpaste | "$tool" record "$gate"
"$tool" status "$gate" "$id"
```

准备好 GitHub 手动任务页面后执行下列命令。

```sh
"$tool" export-oidc "$gate" "$id" "$run" "$archive"
```

发布机会显示 64 位小写十六进制 challenge、接收域名、提交号和截止时间。在 GitHub 上选择 DevKey reviewed export，核对 main 及提交，只将 challenge 输入同名字段。不要复制或传输任何令牌或签名。提交后按仓库的部署环境要求复核。每次监听会生成不同的 challenge，其他监听的响应无效。

```sh
"$tool" status "$gate" "$id"
shasum -a 256 "$gate/$id.zip"
```

核对 used、oidc.exportRun 与实际导出任务编号，内部 ZIP 摘要必须与手机审批相符。工作流回执丢失或任务失败时先查状态。used 不能重试，核对文件或重新申请。approved 仍在时限内可以重新启动监听并发起全新的手动任务。重复运行同一 GitHub 任务会被拒绝。需要中止时，在同机另一终端执行 `"$tool" cancel "$gate" "$id"` 并确认 cancelled，随后结束等待进程。若并发导出先完成，取消无法收回已导出的文件。

## 验收与退役

- 在源码根目录运行 `cargo test --locked --manifest-path deploy/review/Cargo.toml` 和 `python3 -I .github/kit/check-oidc.py`。测试使用 /usr/bin/openssl 临时生成 RSA 密钥、回环 TCP、模拟 GitHub 数据和工作流请求替身。测试依赖 Bash、Python 3 和 jq。无生产令牌和外部发布。
- 仅接受 GitHub Actions 官方签发的 RS256、单一受众、最长 600 秒的有效令牌。要求公开仓库名、仓库 ID、所有者、分支、提交、调用工作流及其版本、受控环境、GitHub 托管运行器、首次手动运行均相符。拒绝转到其他可复用工作流。核销时复查手机签名、接收域名、完整来源和时限。只保存导出运行编号，不保存 OIDC 令牌。
- 正式启用前需要真机和真实 HTTPS 验收。先验证一次指定归档的正常导出，再验证错提交、旧 challenge、等待期间取消、签名过期、代理断线和失去 GitHub 连通性。确认拒绝后无新文件，核对源站与代理日志均不含凭据。本机管理员、时钟、状态目录和工作流保护是信任前提。
- 升级前核对 open 并取消未完成申请。停止接收，核验新版本后再恢复。退役时取消申请，停止监听并移除代理路由、手动工作流和专用环境配置。按保留策略处理状态、历史签名和导出副本，禁止从旧备份重新激活批准。

## 上传单个 Worker 的候选版本

**仅供隔离站点验收，默认关闭。** 这是一次真实云端写入。手机端需支持 `dk-stage-1`。本流程只处理 DevKey 账号包，上传的版本不会由 DevKey 切换流量。当前验证使用模拟 API，尚未在真实 Cloudflare 账户上确认角色支持范围、接口响应和令牌传播时间。禁止在生产站点试用或将上传的版本直接上线。

### 先核对权限与隔离条件

1. 在独立测试账号准备一个已有的普通模块 Worker、专用空 D1 和独立限流命名空间。不要绑定真实用户数据、密钥、生产域名或共享资源。禁止 Workers Builds 自动部署、定时触发器、路由和自定义域名预览。关闭 workers.dev 和版本预览。工具检查脚本标签及两个 subdomain 开关，无法确认其他入口都已隔离。独立记录当前活动部署、版本及流量分配，验收期间禁止其他写入。
2. 核对 Cloudflare 账号 ID 与现有 Worker 的脚本标签。两者均为 32 位小写十六进制。脚本标签取自该服务 default_environment.script.tag，不能使用 Worker 名称或版本 ID 替代。另核对 D1 UUID、正整数限流命名空间、拟用的账号域名和 GitHub 仓库数字 ID。域名只写入 AUDIENCE，不在本流程配置 DNS。
3. 在受信单用户发布机的凭据管理器中单独保存测试账号的签发凭据。仅授予查询权限组、创建及撤回账号令牌所需的账户 API Tokens 权限。签发者本身可授予高权限，必须与 Codex、开发进程和构建环境隔离。不要放入仓库、环境变量、命令行、剪贴板、文件或工作流。禁用终端录制、调试跟踪、崩溃转储和代理抓包。工具在内存中使用凭据，不保证系统、TLS 库或内存转储中没有副本。
4. 发布机和 iPhone 均需准确对时。使用上文受保护的工作流、独立 HTTPS 回调和一台发布机。给反向代理预留 150 秒处理回调。工作流名称仍是 DevKey reviewed export，审批人必须另行核对手机显示的实际动作及 challenge 来源。发布机信任的操作员负责核对目标与限制签发者权限。不得使用来自仓库或待审批工件的脚本提供凭据。

### 新建目录并申请

沿用前文的 tool、repo、repo_id、receiver、run 和 archive。设置 account、script_tag、db_uuid、namespace 为上一步核实的真实测试资源标识。将示例域名和 Worker 名替换为专用测试值。以下第一次粘贴只用于手机发布**公钥**。

```sh
umask 077
gate="$(cd "$HOME" && pwd -P)/accounts-stage"
pbpaste | "$tool" init-stage "$gate" "$repo" "$repo_id" accounts.example.org staging-worker \
  "$receiver" "$account" "$script_tag" "$db_uuid" "$namespace"
"$tool" check-github "$gate" "$run" "$archive"
"$tool" request-github "$gate" "$run" "$archive" | pbcopy
"$tool" open "$gate"
```

核对公钥指纹、申请编号、账号和构建。通过可信渠道把申请交给手机。在「离线发布审批」逐项比对目标、脚本、D1、限流命名空间和摘要。只有确认看到「上传 Cloudflare 候选版本」并接受临时编辑权限才继续二次确认。导出签名不可用于上传，上传签名也不能用于导出。将签名传回发布机，设置 id 为该申请编号。

```sh
pbpaste | "$tool" record "$gate"
"$tool" stage-status "$gate" "$id"
```

核对 status 为 approved，action 为 stage-accounts-version，stage 全部字段和 oidc.receiver 均正确。准备好手动任务页。下面的 macOS 示例假定已在钥匙串中创建名为 devkey-isolated-issuer 的独立通用密码条目，账户字段是测试账号 ID。请先确认程序路径和权限。只允许通过本机私有管道交付一行凭据。禁止单独执行管道左侧命令。

```sh
set +x
set -o pipefail
/usr/bin/security find-generic-password -a "$account" -s devkey-isolated-issuer -w |
  "$tool" stage-worker "$gate" "$id" "$run" "$archive"
```

按照上文操作，将唯一 challenge 提交给同一提交的手动任务。等待期间可在另一终端取消尚未使用的批准。收到 OIDC 证明后，工具重新核对 GitHub 归档和批准，至少保留 45 秒有效时间。先持久化 used，再向 Cloudflare 发起请求。此后即使断线也不能重复使用批准。GitHub 拿不到云凭据和版本内容。

发布机只请求精确匹配的 Individual Workers Editor，限定在账号下的单一脚本标签。该角色也能修改这个服务的设置和密钥，必须保护进程。令牌请求期限取 120 秒、手机批准、原构件及 OIDC 身份剩余时间中的最短值。拒绝回退到账号级 Workers 写权限。只有临时令牌用于 Worker 请求。上传内容只含已核验的 index.js、index_bg.wasm 和固定元数据。兼容日期 2026-03-01，REGISTRATION 为 closed，DB 指定测试 D1，AUTH_LIMIT 为每分钟 30 次。不运行迁移，不调用部署、路由或密钥写入接口。请求回读版本 ID 后撤销令牌。只有读回 ID、撤销响应及本地记录都确认后才返回 204。回读 ID 不能证明远端字节、绑定或流量，仍须人工核对。

### 中断恢复与退役

```sh
"$tool" stage-status "$gate" "$id"
```

- approved 表示尚未核销。仍在时限内可以取消或启动新监听。used 只代表已核销。绝不能从备份恢复旧状态重试。
- used 后若 result 为空、cleanup 为 unknown 或 absent，先按下节核对。无法确认时按 tokenName、tokenId、expiresOn 和账号审计日志立即核实并人工撤销残留令牌。若签发响应丢失可能只有名称和截止时间。404 记录为 absent，仍需现场核实。若权限异常或怀疑泄露，先停用签发凭据，再核查全部子令牌。
- upload 为 unknown 时，按申请编号、提交和时间查找版本。核对版本 ID、模块和绑定，以及原活动部署和流量不变。即使上传失败也要核对 cleanup。只有 upload 为 verified 且 cleanup 为 confirmed 才算工具端成功。未完成核对前不要重新申请。
- 验收应覆盖错误脚本、预览开关、过期、重复任务、上传断线和回收失败。保留脱敏记录，清理隔离资源，撤回签发凭据和专用钥匙串条目，再按前文退役。工具不会替你删除云端版本。

### 找回未回收的临时令牌

适用于 stage-worker 在签发请求之后断线、崩溃或未能确认删除的场景。此功能由管理员主动运行。它没有后台定时任务，也不会批量撤销整个账号的令牌。只有原发布机保存的、签名有效且已核销的申请可以进入该流程。不要复制目录到多台机器。升级前先停掉旧版发布进程，新版按申请编号互斥，旧版不认识这把锁。

**先离线检查**。沿用前面的 tool 和 gate。第一条命令无需凭据，列出没有结果、回收未确认、上传结果不明的已用申请。设置 id 为要核对的一个申请编号，然后查详情。活跃上传也可能暂时列在其中，先确认原任务已经停止。

```sh
"$tool" stage-pending "$gate"
"$tool" stage-status "$gate" "$id"
```

如果 result 为 null，工具没有足够信息发起云端回收。请按账号、tokenName 和时间手动查审计日志。若 cleanup 已 confirmed 而 upload 仍为 unknown，仅需核对版本和流量。即使本地清单为空，仍可能存在来自其他目录的令牌。

**只读比对**。使用受信发布机和原测试账号。下列代码沿用上文的钥匙串设置。只读检查需要账号令牌清单、令牌详情和权限组的读取权限。凭据通过管道传递，禁止单独执行左侧命令。

```sh
set +x
set -o pipefail
/usr/bin/security find-generic-password -a "$account" -s devkey-isolated-issuer -w |
  "$tool" stage-audit "$gate" "$id"
```

- matched 说明找到唯一匹配项。对照云端审计日志，核实账号、脚本、申请编号、令牌 ID、签发时间和过期时间。命令不会打印其他令牌的名称或内容，不保存清单，也不会修改云端。
- not-found 仅表示本次清单中没有找到。可能已过期、已删除或尚未可见。请另查审计日志。本地不会自动标记已回收。
- 扫描每页 50 条，最多 20 页。分页不完整、重复 ID、重名、角色或脚本变化、令牌签发时间不符、详情缺失、权限不足均会停止。签发响应丢失时允许按唯一名称找回 ID，仍要求详情中的时间、权限组和资源完全匹配。若 Cloudflare 未提供完整元数据，改用控制台人工核对。不要扩大签发权限以跳过检查。

**单笔撤销**。仅在确认属于本次申请后执行。将 token_id 设置为上一步已核实的 32 位小写十六进制 tokenId。不要输入任何令牌值。需要原测试账号的令牌管理权限。撤销只删除指定的临时令牌，无法撤销已经上传的版本。

```sh
/usr/bin/security find-generic-password -a "$account" -s devkey-isolated-issuer -w |
  "$tool" stage-revoke "$gate" "$id" "$token_id"
"$tool" stage-status "$gate" "$id"
"$tool" stage-pending "$gate"
```

撤销会重新查询列表、权限组和详情，核对操作者指定的 ID 后才允许删除。查询超过 60 秒会停止撤销。遇到同编号上传或回收正在执行时，请等该命令结束再查。只有删除响应包含相同 ID 且本地写入成功，才会显示 revoked 为 true、cleanup 为 confirmed 及 recoveredAt 时间。404、超时或响应 ID 不符都不能证明已回收。禁止用新的上传请求代替核查。

**确认遗留影响**。已回收不会把 used 改回 approved，也不会补发工作流成功回执。核对 stage-status 的 upload、版本、活动部署和流量。unknown 会继续列在待查清单，需人工留档。保留私有状态文件和脱敏审计结论，禁止手改记录或删除锁文件。当前仅用接口替身验证过恢复流程，真实 API 的分页、时间格式、权限组和回收行为仍需隔离账号实测。
