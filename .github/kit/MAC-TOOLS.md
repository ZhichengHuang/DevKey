# DevKey · Apple Silicon 命令行工具预览

独立工具包。请先按可信来源提供的外部 SHA-256 核对 ZIP，解压后进入所在目录执行以下只读检查。

```sh
shasum -a 256 -c SHA256SUMS
cat REVISION
for name in devkey-grant devkey-stream devkey-review devkey-site devkey-accounts devkey-tunnel devkey-lock-check; do
  lipo -archs "./$name"
  codesign --verify --strict "./$name"
  codesign -dvvv "./$name"
done
```

七份工具均为 Apple Silicon 开发构建，临时签名。预期架构为 arm64，签名信息包含 Signature=adhoc。此签名不证明开发者身份，未做 Apple 公证。若 macOS 阻止运行，请保持系统安全设置，核对 REVISION 并从可信的相同提交源码编译。不要用 sudo，不需安装常驻服务。

- devkey-lock-check 用于[只读检查 Mac 锁屏标志](#只读检查-mac-锁屏标志)，无需先安装应用、配对手机或运行 Codex。
- devkey-site 用于生成和核对本机 Cloudflare Tunnel、WAF 和账号服务配置，见 SITE.md。先在工具目录设置 `tool="$(pwd -P)/devkey-site"`，即可跳过编译。prepare 和 check 不读取隧道凭据，不绑定 DNS，也不会发布服务。
- devkey-tunnel app 离线查看 iPhone 开发安装指引。app --qr 只显示公开指南，app --json 只说明版本支持范围。
- devkey-tunnel 的隧道命令仅接受带 --private-home 的独立单桥计划，要求配套的 DevKey.app 支持 bridge-check --private。旧版 TCP 登录项需要先停用并迁移。请按 TUNNEL.md 先检查、再做前台验收，最后按需生成用户登录项。前台运行后，verify-https、pair 和 wait-inbox 会访问已核实的计划域名。pair 在本人终端显示二维码，wait-inbox 等待新签名刷新。升级或移除工具前先停用隧道登录项。
- devkey-accounts 是独立站点管理员工具。先按 ACCOUNTS.md 安装 Node.js 24 和 Wrangler 4.173.1，在工具目录设置 `site="$(pwd -P)/devkey-site"` 与 `admin="$(pwd -P)/devkey-accounts"` 即可跳过两条 cargo build 命令和编译路径设置。再回到完整包的 DevKey 目录，按「本地演练」验证 D1 初始化、批准及撤回。不要将管理程序交给 Codex 或在生产库使用示例 ID。
- `./devkey-grant cloud-setup --platform codex --ref "$(cat REVISION)" < route.json` 生成 Linux 安装计划。请先按 GRANT.md 核对公开路由与安装位置，不要在镜像中存放密钥。已有登记时请按 GRANT.md 的「重建后核实原客户端」使用独立保存的指纹，避免重复登记。check 只核对本机，probe 可在本站启用登记查询时联网检查登记与网关，不发起授权。
- `./devkey-grant status DIR` 离线检查模型列表申请。按 GRANT.md 核对原编号后，wait 可继续等待并在获批后读取。不要重新提交或用于计费文本。
- `./devkey-grant gateway DIR` 离线核对模型列表路径。确认域名后可用 `gateway check DIR` 在线查公开标记。另行使用 `read DIR --gateway-report` 会发起新审批和模型读取，详见 GRANT.md。
- devkey-grant 用于隔离测试池的模型列表申请。请参照 GRANT.md，使用当前目录的绝对路径设置 grant 变量。先执行 `./devkey-grant inspect < profile.json` 离线核对。不要把私钥、授权或用户配置放在本目录。
- 单次计费生成使用独立的 devkey-grant inspect-text 和 request-text，部署和撤回见 REVIEWED.md。请只用非敏感的测试短句。账号服务可见原文，写入数据库前会加密，服务商可能收费。原审批会话可以在客户端领取前撤回。管理员可按 REVIEWED.md 使用 control-text 生成私有网关初始化、状态、单笔封禁、暂停和按版本恢复的 SQL。旧网关升级用 control-upgrade，状态检查用 check-control，清理核对用 cleanup-query 和 check-cleanup。
- devkey-stream 用于独立计费网关，步骤见 STREAM.md。请先用 inspect 核对目标，无需签发或使用真实票据。只有另获授权的 send-approved 才能发送请求。此工具不包含签发服务、密钥或默认账号。
- devkey-review 用于手机批准后导出指定的账号包副本，见 REVIEW.md。选用 GitHub Actions 身份验证时请按 OIDC.md 另建目录。模板 devkey-export.yml.example 默认未启用。export-oidc 和 stage-worker 会在批准后临时监听本机回环端口。只有按 OIDC.md 新建 init-stage 规则、由手机专门批准并提供签发权限的 stage-worker 可以申请临时令牌，写入一个隔离的 Cloudflare Worker 候选版本。停机、升级或卸载前请运行 stage-pending 查未决项。按 OIDC.md 用 stage-audit 只读比对，人工核对后用 stage-revoke 撤销指定临时令牌，再查 stage-status。请勿把令牌值当作 ID。
- 各工具的使用说明保留源码版相对链接。可在完整包 source 目录查看对应文档，或按 REVISION 打开 https://github.com/ZhichengHuang/DevKey 中同一提交。委托第三方管理网关时请另行核实其数据及费用政策。

升级前先结束正在处理的请求，核对新归档和版本，在独立目录测试新工具。卸载前按 OIDC.md 退役回调及专用工作流，保管审批记录，先核实隧道登录项已经移除，再删除六个程序。已登记设备、远端授权及独立存放的密钥仍须按 GRANT.md 和网关说明撤销、退役及保管。


## 只读检查 Mac 锁屏标志

在 Apple Silicon 测试 Mac 本机登录，先按本页开头核对归档、架构和签名。在工具目录内打开普通用户的私人终端。请勿使用 sudo、管道或输出重定向。

```sh
./devkey-lock-check observe
```

看到提示后，在 45 秒内按 Control + Command + Q。看到锁屏界面后保持锁屏至少 6 秒，再由本人正常解锁。请勿合盖、睡眠、切换用户或注销。程序在看到明确的锁屏标志后连续采样 3 秒，输出结果和样本数。它不会锁定或解锁 Mac，不读取密码，不写入 DevKey 配置，也不启动手机桥或访问网络。

通过仅代表本次系统持续报告锁屏。若预检失败，请核对操作时机和本机登录状态。部分 macOS 版本可能不提供此标志，不能用熄屏代替。保持系统安全设置。需要验证锁屏时的手机审批和模拟网络恢复，请另按同版本预览包 source/docs/paired.md 操作。
