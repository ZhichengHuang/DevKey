# 在 Codex 查看 ShipKey 部署审批

已有 ShipKey 签发站点的用户可以在 Codex 中按链接或编号查询一次 GitHub 部署审批。这个可选服务只提供 `check_deploy`，无需 Mac 守护进程、iPhone 配对、管理员权限或登录令牌。普通 DevKey Mac 审批用户可以跳过。DevKey 账号 Worker 和手机桥都没有这个接口。

如果要核对 DevKey 自己的账号 Worker 包，参阅[离线发布审批](../deploy/review/README.md)。这两套系统彼此独立。离线编号即使格式相同也只在本地发布机有意义，请勿把编号、申请或签名传给外部签发站点。

## 配置

1. 向站点管理员核对签发站点的 HTTPS 地址、基础路径和 GitHub 仓库全名。从可信渠道核对，不要从陌生日志自动导入。只支持标准 HTTPS 端口、全小写域名，路径段限英文字母、数字、连字符及下划线，末尾不带斜杠。审批页须与签发服务同源且共用基础路径。
2. 合并[独立 MCP 配置](../devkey/codex/deploy.example.toml)到自己的 Codex 配置，保留原有的 devkey 表。设置已核对过的 devkey 可执行文件绝对路径。以下配置以复制到个人 Applications 目录的预览 App 为例，须替换用户名、签发站点及仓库。不使用 `--system`，不填写密码、Cookie、API 密钥或账号会话。

```toml
[mcp_servers.devkey_deploy]
command = "/Users/your-name/Applications/DevKey.app/Contents/Helpers/devkey"
args = ["deploy-mcp", "https://issuer.example.org/issuer", "owner/project"]
startup_timeout_sec = 10
tool_timeout_sec = 20
```

3. 重连 Codex，执行 `codex mcp list` 核对 devkey_deploy。它只列出一个工具。Mac 的 devkey 仍然只报告本地状态，get_deployment 中的 deployApprovals 仍为 false。两个服务各自运行，停止 Mac 审批服务不会停止外部查询。停用外部查询需移除 devkey_deploy 配置并断开对应连接。

## 查询与判断

只向 `devkey_deploy.check_deploy` 传一个字符串字段 `link`。以下三行使用同一个演示编号，每次只传其中一行。换用可信预发布站点的实际链接。不要粘贴完整日志或其他凭据。

```text
ca-0123456789abcdef01234567
https://issuer.example.org/issuer/deploy#ca-0123456789abcdef01234567
Waiting for a passkey approval: https://issuer.example.org/issuer/deploy#ca-0123456789abcdef01234567
```

可将这段话交给 Codex，并在末尾单独附上待查链接。

> 只调用一次 devkey_deploy 的 check_deploy。列出 state、repository、完整 sha、workflow、ruleCurrent 和 expiresAt。核对是否与我指定的发布任务一致。如果还在等待，把审批链接交给我。不代替我批准、领取令牌、重跑或部署。无法确认就说明原因并停止。

| state | 含义 | 下一步 |
| --- | --- | --- |
| pending | 等待本人决定 | 核对链接域名、仓库、工作流和完整提交。在可信站点由本人处理 |
| approved | 签发站点报告已批准 | 核实对应 CI 运行。随后可能被领取、过期或撤销 |
| rejected | 审批已拒绝 | 停止，不重试 |
| used | 审批已用于签发 | 另查 CI 结果，不能据此判断部署成功 |
| lapsed 或 expired | 审批已失效 | 停止。当前上游实现返回 lapsed |

查询结果只反映响应时的状态，不能用来执行任何操作。若 ruleCurrent 为 false，历史决定所对应的规则已变化。等待或批准状态遇到规则变化、过期、期限异常或字段冲突时工具会报错。查询失败不会自动重试，也不返回站点原始错误。先核对时间、账号所属站点、基础路径、仓库和限流状态。没有部署审批记录时不应把失败理解成批准或拒绝。

## 数据边界

- 只接受一个 `ca-` 加 24 位小写十六进制的编号，或按配置精确匹配的链接和等待提示。拒绝别的域名、路径、查询参数、操作后缀、额外参数和多行文本。编号自身不证明归属。工具把编号发送给配置的签发站点，只有收到回复后才能检查仓库。服务器可看到请求来源与编号，请只查询自己有权查看的部署。
- 使用 [ShipKey 的只读查询路径](https://github.com/chekusu/shipkey/blob/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/packages/issuer/src/index.ts)，请求为 `POST {base}/ci/approvals/{id}`，正文为 `{}`。上游会计入限流并清理已到期的状态。DevKey 不发起审批、拒绝、令牌领取或云端部署。HTTP 客户端直连，不使用环境代理、不跟随重定向，不转发原始日志、Mac 会话或 Cookie。需要强制代理的网络可能无法查询。
- 客户端只接受不超过 64 KiB 的未压缩 JSON，核对编号、仓库、40 位提交、GitHub 工作流路径和有效期。链接由本地固定站点重建。只输出上述状态字段、编号与链接。上游的操作者、审批人、Cloudflare 资源和权限明细不会进入工具结果。Codex 会话本身可能记录输入与输出。
- 此版本不支持 Hayabuild、自定义跨域审批页、需要额外身份头的签发入口或 DevKey 自托管的部署审批签发。仅会话管理和 Mac 配对用户不需要新增任何防火墙例外。

## 复测

在仓库根目录执行。第一条检查固定样本和本机 HTTP 回环请求，第二条用 Codex CLI 0.177.3 分别启动两种服务，检查工具清单、拒绝路径与原有 Mac 预览功能。两者均无需真实部署或签发密钥。

```sh
cargo test --locked --manifest-path devkey/Cargo.toml --bin devkey deploy::
cargo test --locked --manifest-path devkey/Cargo.toml --test codex -- --ignored --nocapture
```

[五份样本](../devkey/src/deploy/views.json)来自 ShipKey 5f0f7d6 的原版 Worker 查询路由。测试在内存 SQLite 中应用 0008 迁移并写入虚构的记录，使用本地 D1 接口适配器。过期样本从已到期的 pending 记录读取。测试未使用真实 GitHub OIDC、Passkey、Cloudflare 或线上 TLS。正式验证还需在获授权的预发布站点核对一次真实查询与 CI、审批页面的结果一致，并确认访问日志只有精确的查询路径。
