# 在 Codex 查看 ShipKey 部署审批

已有 ShipKey 签发站点的用户可以在 Codex 中按链接或编号查询一次 GitHub 或 Hayabuild 部署审批。这个可选服务默认只提供 `check_deploy`，无需 Mac 守护进程、iPhone 配对、管理员权限或登录令牌。普通 DevKey Mac 审批用户可以跳过。DevKey 账号 Worker 和手机桥都没有这个接口。

如果要核对 DevKey 自己的账号 Worker 包，参阅[离线发布审批](../deploy/review/README.md)。这两套系统彼此独立。离线编号即使格式相同也只在本地发布机有意义，请勿把编号、申请或签名传给外部签发站点。

## 配置

1. 向站点管理员核对签发站点的 HTTPS 地址、基础路径和仓库全名。从可信渠道核对，不要从陌生日志自动导入。只支持标准 HTTPS 端口、全小写域名，路径段限英文字母、数字、连字符及下划线，末尾不带斜杠。默认审批页是签发站点基础路径下的 `/deploy`。如果站点另设审批页或使用 Hayabuild，请按下文替换参数。
2. 合并[独立 MCP 配置](../devkey/codex/deploy.example.toml)到自己的 Codex 配置，保留原有的 devkey 表。设置已核对过的 devkey 可执行文件绝对路径。以下配置以复制到个人 Applications 目录的预览 App 为例，须替换用户名、签发站点及仓库。不使用 `--system`，不填写密码、Cookie、API 密钥或账号会话。

```toml
[mcp_servers.devkey_deploy]
command = "/Users/your-name/Applications/DevKey.app/Contents/Helpers/devkey"
args = ["deploy-mcp", "https://issuer.example.org/issuer", "owner/project"]
startup_timeout_sec = 10
tool_timeout_sec = 20
```

3. 重连 Codex，执行 `codex mcp list` 核对 devkey_deploy。上述默认配置只列出一个工具。Mac 的 devkey 仍然只报告本地状态，get_deployment 中的 deployApprovals 仍为 false。两个服务各自运行，停止 Mac 审批服务不会停止外部查询。停用外部查询需移除 devkey_deploy 配置并断开对应连接。

### 使用独立审批页

如果管理员设置了 ShipKey 的 `DEPLOY_APPROVE_URL`，请独立核对该 URL。把以下参数放在原有 args 的末尾，GitHub 和 Hayabuild 都可使用。这里只保存一个固定页面地址，不含审批编号、查询串或片段。

```toml
args = ["deploy-mcp", "https://issuer.example.org/issuer", "owner/project",
        "--approval-page", "https://review.example.org/team/release"]
```

例如此配置可查询 `https://review.example.org/team/release#ca-0123456789abcdef01234567`。原来的 `https://issuer.example.org/issuer/deploy#…` 将不再匹配。只有域名时按浏览器格式补上根路径 `/`，其他路径末尾的斜杠须完全一致。链接只用于提取编号和展示。工具不访问审批页，不跟随重定向，也不采纳响应给出的跳转链接。审批页是否能进行 Passkey 认证仍需由站点管理员验证。

### 使用 Hayabuild

请用 [Hayabuild 示例](../devkey/codex/deploy-hayabuild.example.toml)替换 GitHub 示例。保留一个 `devkey_deploy` 表。下面是使用独立审批页时的参数。若使用签发站点默认页，去掉最后两个参数。

```toml
args = [
  "deploy-mcp", "https://issuer.example.org/issuer", "forgejo:owner/project",
  "--hayabuild", "https://git.example.org/team", "deploy",
  "--approval-page", "https://review.example.org/team/release",
]
```

- 仓库名按 [ShipKey CI 规则](https://github.com/chekusu/shipkey/blob/5d4e8054c4bb3d16a0e588d61c81d75d4acb7e45/packages/issuer/src/ci.ts)逐字匹配，含可选的来源前缀。来源以小写字母开头，可含小写字母、数字和连字符，最多 31 位。owner 和项目名各限 1 至 100 位英文字母、数字、下划线、点或连字符。不接受单独的 `.` 和 `..`。
- `--hayabuild` 后依次是规则里的 gitServer 和 check。Git 服务地址采用与签发站点相同的格式限制。示例要求返回的 repoUrl 恰为 `https://git.example.org/team/owner/project`。工具不连接该地址，也不把它传给模型。check 限 1 至 40 位，与项目名使用相同字符集，示例的 workflow 必须为 `hayabuild.json#deploy`。
- 即使仓库名没有来源前缀，也必须选明 Hayabuild 模式。GitHub 模式仅接受 GitHub 工作流路径且 repoUrl 缺失或为 null。两种模式不会相互回退。
- ShipKey 用当前规则构造 repoUrl。因此 Hayabuild 模式要求所有状态的 ruleCurrent 都为 true。历史规则更改后无法确认原 Git 站点，查询只返回失败。工具不校验任务身份令牌，也不能判定任务运行结果。

## 发送审批编号前核对目标

当同一台 Mac 要查看不同仓库或自部署站点时，可以先在本机核对本次连接的目标。只有愿意向 MCP 客户端公开指定的内部域名、路径、仓库和检查名称时，才把 `"--show-target"` 加在整个 `args` 数组的最后。不要把令牌或保密路径放进启动参数。这个选项只决定是否通过 MCP 提供目标信息，启动命令本身仍保存在本机配置中。

```toml
[mcp_servers.devkey_deploy]
command = "/Users/your-name/Applications/DevKey.app/Contents/Helpers/devkey"
args = ["deploy-mcp", "https://issuer.example.org/issuer", "owner/project",
        "--approval-page", "https://review.example.org/team/release", "--show-target"]
tool_timeout_sec = 20
```

替换路径和示例值后重开 Codex。此时除了 `check_deploy`，还应看到只读的 `get_deployment`。只向 **devkey_deploy** 的后者传空对象。不要传审批编号、等待日志或网址。安装[插件 0.39.0](codex-plugin.md)后可这样说。

> $devkey:keys 请离线核对 devkey_deploy。预期签发地址为 https://issuer.example.org/issuer，部署审批页为 https://review.example.org/team/release，GitHub 仓库为 owner/project。只报告各项是否相符，不查审批。

- 确认 `scope=externalDeployLookup`、`localOnly=true`、`remoteChecked=false`。没有访问签发站点、审批页或代码托管服务。工具不能批准或部署，`canApprove`、`canDeploy` 均为 false。
- 核对 `issuer`、`deployApprovalPage`、`repository` 和 `forge`。未另设审批页时使用签发基础路径下的 `/deploy`。此处的部署审批页只用于部署记录，不是给新环境发放权限的页面。
- GitHub 模式下 `repoUrl` 和 `workflow` 是 null。启动配置只固定仓库，实际工作流和提交仍要在查询后人工核对。Hayabuild 模式还会显示配置固定的完整仓库地址和 `hayabuild.json#检查名`，请逐一核实。
- 如果工具缺失或地址不符，停止并核对本机配置。不根据返回的地址自动发起请求。目标一致也无法证明站点在线、审批规则有效或部署已获准。查询具体审批需另外明确调用 `check_deploy`。

## 查询与判断

只向 `devkey_deploy.check_deploy` 传一个字符串字段 `link`。以下三行采用默认审批页和同一个演示编号，每次只传其中一行。换用可信预发布站点的实际链接。不要粘贴完整日志或其他凭据。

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
- 客户端只接受不超过 64 KiB 的未压缩 JSON，核对编号、仓库、40 位提交、工作流或 Hayabuild 检查名和有效期。链接由本地固定页面地址重建。只输出上述状态字段、编号与链接。上游的操作者、审批人、Cloudflare 资源和权限明细不会进入工具结果。Codex 会话本身可能记录输入与输出。
- 此版本不支持需要额外身份头的签发入口或 DevKey 自托管的部署审批签发。仅会话管理和 Mac 配对用户不需要新增任何防火墙例外。

## 复测

在仓库根目录执行。第一条检查固定样本和本机 HTTP 回环请求，第二条用 Codex CLI 0.177.3 分别启动两种默认查询配置、开启目标检查的独立审批页配置和本地预览服务，检查工具清单、拒绝路径与原有 Mac 预览功能。两者均无需真实部署或签发密钥。

```sh
cargo test --locked --manifest-path devkey/Cargo.toml --bin devkey deploy::
cargo test --locked --manifest-path devkey/Cargo.toml --test codex -- --ignored --nocapture
```

[GitHub 五份样本](../devkey/src/deploy/views.json)最早取自 ShipKey 5f0f7d6。[兼容性检查](../checks/shipkey-deploy.cjs)在固定提交 5d4e805 的原版 Worker 上重新核对这五份和 [Hayabuild 五份样本](../devkey/src/deploy/hayabuild.json)，并检查默认和独立审批链接。使用 Node 24、esbuild 0.28.2 和该提交的干净检出目录，可执行 `node checks/shipkey-deploy.cjs /path/to/shipkey`。测试在内存 SQLite 中应用 0008 迁移并写入虚构的记录，使用本地 D1 接口适配器。过期样本从已到期的 pending 记录读取。测试未使用真实 GitHub OIDC、Hayabuild 作业、Passkey、Cloudflare 或线上 TLS。正式验证还需在获授权的预发布站点核对一次真实查询与 CI、审批页面的结果一致，并确认访问日志只有精确的查询路径。
