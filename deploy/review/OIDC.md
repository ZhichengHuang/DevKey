# 在手机批准后核验 GitHub Actions 身份

开发预览，适用于自行托管的公开 GitHub.com 仓库。每次导出同时要求三项证据。

1. GitHub 的 accounts.yml 首次运行成功，源仓库、main、提交号及原始归档与申请相符。
2. iPhone 专用密钥已签署本次账号包、Worker 和目标站点。批准仍有效且未撤销。
3. 同一仓库、同一提交上的 devkey-export.yml 手动任务向发布机提交短期 OIDC 身份，响应本次独有的随机核对值。

成功只在可信发布机生成一份指定的 DevKey-accounts.zip。工作流收到空的 HTTP 204，拿不到文件、手机签名或 Cloudflare 凭据。工具不会上线、授予 macOS 管理员权限或阻止其他持有者自行使用原 ZIP。请先在隔离站点演练。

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
