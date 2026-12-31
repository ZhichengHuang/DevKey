# ShipKey 迁移进度

初次上游核对日期为 2026 年 12 月 20 日（北京时间）。初次检查覆盖 [DevKey 基础服务 4b7757e](https://github.com/ZhichengHuang/DevKey/tree/4b7757e)、[iPhone 申请汇总](../phone/src/overview.rs) 和本地 Codex 插件 0.9.1。本文还记录了后续增加的[桌面与签名状态检查](remote-desktop.md)和[多连接决定汇总](../phone/src/confirmation/history/activity.rs)。上游版本为 [ShipKey 主仓 5f0f7d6](https://github.com/chekusu/shipkey/tree/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac)、[iOS 1.0.4](https://github.com/chekusu/shipkey-ios/tree/4833ccf3f810c56abfa81bb0777962f17507300c) 和 [Agent 插件 b877c61](https://github.com/chekusu/shipkey-agent-plugin/tree/b877c61e9cc47b3305494831db7303a4023a4843)。对独立仓库核对了源码和命令说明，未运行上游 App 或接入上游签发服务。

**DevKey 当前可以做本地 Codex 权限审批预览，尚不能整体替换 ShipKey。** 工具同名、能解析一种令牌、用虚构数据通过测试，分别代表不同程度的兼容。不要把原来的令牌、私钥、配对记录或站点配置直接搬进 DevKey。

相对上述基线，上游增加了[同名环境和密钥保管提示](https://github.com/chekusu/shipkey/compare/5f0f7d6...3eba713)以及[iOS 产品申请链接定位](https://github.com/chekusu/shipkey-ios/compare/4833ccf...bb01b91)。DevKey 已支持[按编号查找云端模型申请](../deploy/grant/README.md#按编号查找待批申请)。对于同名环境的模型列表申请，还可[在手机上同时核对原客户端指纹](../deploy/grant/README.md#在-iphone-上同时核对客户端指纹)。iPhone 可[按原指纹筛选邀请登记设备](../deploy/grant/README.md#按原客户端指纹查找)，在开启五分钟模型列表授权或撤销前复核设备。DevKey 在云端安装计划提醒同名环境的身份风险，支持[核实原客户端](../deploy/grant/README.md#重建后核实原客户端)。手机发码前可[核对同一目标的有效邀请登记设备数量](../deploy/grant/README.md#创建前核对已有设备)，服务端在写入时复核登记编号，数量不变但成员不同也会拒绝发码。可用[公开路由清单跨目标检查同名环境](../deploy/grant/README.md#跨目标核对同名环境)，按整份清单摘要和完整路由编号生成单目标安装计划。尚无全站环境自动发现、原版环境密钥的保存与替换和产品令牌链接互通。

12 月 20 日继续核对了 [ShipKey fd684ea](https://github.com/chekusu/shipkey/commit/fd684eaa9b794d3bbb7e4123eeae60d37c3d989d) 的 Cloudflare 联合凭据和 [iOS 1.0.5 的版本调整](https://github.com/chekusu/shipkey-ios/compare/bb01b91...ba6e925)。DevKey 的 [Rust 联合凭据模式](../edge/README.md#cloudflare-联合凭据)限 OpenAI、Anthropic 的独立模型列表读取，缺少绑定时拒绝请求。[110 次隔离请求](edge-compatibility.md#联合凭据)覆盖原版签名与撤销，尚未验证真实服务商交换、池内凭据选择或付费推理。

12 月 25 日（北京时间）核对了 [ShipKey 最新路由变化](https://github.com/chekusu/shipkey/compare/fd684ea...5d4e805)。iOS 仍为 ba6e925，Agent 插件仍为 b877c61。新增的[按签发来源匹配和按已签范围跳过单条规则](../gateway/README.md#按请求方法和路径核对权限)已移植到 Rust 库与 Mac 工具。通过 [120 组离线对照](../checks/shipkey-routes.cjs)，另有 24 组缺少上下文或包含编码路径的拒绝检查。仅限逐请求授权校验。尚未接入通用转发、手机批准媒体费用和对应范围的签发。

本轮对照 [ShipKey 签发服务 7c09f1e](https://github.com/chekusu/shipkey/commit/7c09f1e117defe245e1d1bc22ffe68c5e25f9b9b)、[Agent 插件 d19f28f](https://github.com/chekusu/shipkey-agent-plugin/commit/d19f28fb31fa2f3332e43162343c41386fdd60f9) 和 [iOS 5159c8a](https://github.com/chekusu/shipkey-ios/commit/5159c8a431c83fa22b9b8b03054fba3b1a549199)。本机单项申请已支持[任务、费用与服务名](codex.md#在-iphone-上核对任务和费用)，手机签名覆盖整份声明，理由可另行修改。DevKey 仅接受整美分，拒绝重复服务名与不合规标题。费用不强制执行。[云端一次性计费文本生成](../deploy/grant/REVIEWED.md#申报任务和费用)也可由 CLI 申报，账号服务加密存储，iPhone 核对并签名。iPhone 可选择[在本机申请的最近决定中回看签署时的声明](bridge.md#回看签署时的任务与费用声明)。独立部署账号也能按次选择[随计费回执回看声明](../deploy/grant/REVIEWED.md#随计费回执回看声明)，只在本机前台有效。未迁移到通用环境签发、云端只读 MCP、邮件、网页或服务端历史列表。

继续核对了 ShipKey [成员和所有者](https://github.com/chekusu/shipkey/blob/173d037eb1e9eecea939e1b47850de7bdbc054a8/packages/issuer/src/people.ts)及[声明支出的审批规则](https://github.com/chekusu/shipkey/blob/173d037eb1e9eecea939e1b47850de7bdbc054a8/packages/issuer/src/grants.ts#L410-L433)。DevKey 站点管理员现在可[逐账号核对并单独停用设备的计费文本许可](../deploy/admin/README.md#只停用单台设备的计费文本生成)，保留普通登记和登录会话。允许名单内的账号本人也可在 [iPhone 单独停用计费许可](../deploy/grant/REVIEWED.md#在-iphone-只停用一台设备的计费许可)，需本站单独启用。当前独立账号仍由本人在手机上逐次审批生成。专用站点可选[单笔和全站每日申报额度](../deploy/grant/REVIEWED.md#每日申报额度)，在领取时累计申报值，无法限制实际账单。[团队只读测试环境](../deploy/grant/TEAM.md)支持按账号和设备分配成员范围，owner 可使用本人全部有效设备。可另建[双人联签站点](../deploy/grant/TEAM.md#双人联签模式)，由所有者先签名、成员再批准模型列表读取。专用[双人计费站点](../deploy/grant/REVIEWED.md#双人计费审批)支持成员先核对全文并授权共享摘要，再由一名指定所有者复核费用。成员可私下转交限时复核链接，所有者需用独立保存的客户端指纹主动查询并签名。限一次文本生成和共享申报额度。尚不支持所有者单方面代批、多环境团队管理和通用支出审批。

已按 [ShipKey b4feafb](https://github.com/chekusu/shipkey/commit/b4feafbdbfd12dae6bea7d4a829f1b000541f70b) 增加[发布规则离线验签与比较](../deploy/review/README.md#离线核对-shipkey-发布权限)。可查 D1 和容器发布涉及的账号级权限，核对 Worker、区域及分支绑定。用两种默认 Git 来源生成了 16 份测试清单，32 条规则与原版签发端对应字段一致。未接管上游签发、Passkey 审批或 Cloudflare 部署。

团队只读站点支持[按账号移除分配并核对回执](../deploy/grant/TEAM.md#按账号移除团队权限)，可同时处理多台设备及离开者的历史联签。范围限于同一资源的团队模型列表，不回收账号、Mac 权限或租户基础设施。

## 从使用场景判断

| 想做的事 | 当前可以验证 | 仍缺或尚未验收 |
| --- | --- | --- |
| 在 Mac 上用 Codex 申请权限 | [绑定本机服务](codex.md)、查看影响与风险、[一次性编号申请](codex.md#防止旧申请重复弹窗)、改理由、等待、取消等待、拒绝、撤销、只读查结束回执、[手机核对重启尝试和结果](bridge.md#在手机核对服务重启)、[断线后在 Mac 核对网络恢复](network.md#断线后按申请核对恢复) | 上游环境级授权、跨连接票据、长期能力、远程 MCP 身份和授权配置 |
| 在手机上核对请求 | [Mac 配对和加密通道](bridge.md)、[多连接申请汇总](bridge.md#汇总多台-mac-的申请)、申请列表、倒计时、签名决定、撤销、[按历史申请跟踪恢复](bridge.md#从最近决定跟踪原申请)、[个人 APNs 提醒](alerts.md) | 真机签名和安装、Face ID、跨公网审批、锁屏推送送达。缺浏览器 Passkey、多人推送中继与多台审批设备的统一管理 |
| 给 Agent 发短期凭据 | [本机测试池](grants.md)签发、领取、续期、撤销和环境暂停。[独立账号服务](../deploy/grant/README.md)可向指定测试模型池签发短期 sk1，支持[单设备五分钟环境授权](../deploy/grant/README.md#五分钟环境授权)、[领取前的手机撤回](../deploy/grant/README.md#在-iphone-上查询和撤回)、[iPhone 创建和撤销邀请](../deploy/grant/README.md#iphone-创建和撤销邀请)、[管理员一次性客户端登记码](../deploy/grant/README.md#一次性登记码)和[申请后退出和按原编号继续等待](../deploy/grant/README.md#分步申请和中断恢复) | 复用原版环境密钥、在线多环境管理和完整 OAuth 工作负载凭证交换、浏览器 Passkey 发码、原版登记码互通、动态授权配置、多受众 JWT、按需签发各类 Cloudflare 和 Tailscale 凭据、跨节点撤销和密钥轮换 |
| 用网关调用外部服务 | [独立 Worker](../edge/README.md)按限定路由验签、检查撤销、限流、隐藏上游密钥。部分模式支持签名密钥池和在线状态检查 | 通用 SDK 转发、完整流式和 WebSocket 接口、多服务商同时路由、生产密钥池轮换与故障演练 |
| 从手机审批一次发布 | [离线审批](../deploy/review/README.md)指定账号服务 ZIP、[GitHub OIDC 核对与候选 Worker 上传](../deploy/review/OIDC.md)、临时令牌回收。签名和云端操作用隔离环境验证 | 真实 GitHub OIDC 与 Cloudflare 权限全程联调、通用在线部署签发、生产切流、Hayabuild 与更多部署资源策略 |
| 让其他人注册和独立部署 | [账号 Worker 与 D1](../cloud/README.md)、[离线分享站点链接和二维码](../deploy/admin/README.md#离线分享站点地址)、按公钥注册登录、限时批准、[批量核对注册批准和按摘要撤销](../deploy/admin/README.md#批量核对注册批准)、[批量批准和撤回首次注册](../deploy/admin/README.md#批量批准和撤回首次注册)、[单账号公钥与会话核验](../deploy/admin/README.md#单独核对已注册账号)、[核对和撤销单台云端客户端](../deploy/admin/README.md#按账号核对和撤销云端客户端)、[管理员退出全部会话](../deploy/admin/README.md#保留账号并退出全部会话)、停用、[在 iPhone 分页核对和退出登录会话](../cloud/README.md#管理其他会话)、[站点配置和隧道](../deploy/README.md) | 一体化自托管节点、邀请审批人、自动开通和回收租户资源、产品令牌及演示环境。账号不会自动获得任何 Mac 权限 |
| 换用其他 Agent | 本地 Codex CLI 和[可选插件](codex-plugin.md)已跑过发现、调用、卸载测试。[Gemini CLI](../deploy/grant/README.md#接入-gemini-cli) 已验证隔离 Linux 目录的连接、指纹拒绝、八种配置与工具范围 | Codex Cloud、Claude Projects、Cursor Cloud Agents 的完整接入、Gemini CLI 托管 CI 与真机审批联调，以及远程 MCP 的工作负载身份校验 |

## 8 个 MCP 工具的实际范围

原版的 [8 个工具定义](https://github.com/chekusu/shipkey/blob/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/packages/issuer/src/mcp-tools.ts) 都能在 DevKey 的 Codex 测试中发现。按用途分成三个本地服务。前者生成的会话票据不能交给另一个服务或新连接使用。

| DevKey 服务 | 对应工具 | 范围 |
| --- | --- | --- |
| devkey | get_deployment、list_capabilities、get_status | 已绑定的 Mac、已登记的目标和当前会话 |
| devkey | request_capability、add_reason、wait_for_approval | 按完整能力名申请临时权限、申报任务和费用、改理由、等待。改理由不会延长期限 |
| [devkey_grants](grant-mcp.md) | request_grant，也提供部分查询、改理由和等待工具 | 固定环境、服务商和受众的一次本机校验，支持[申报任务和费用](grant-mcp.md#核对本机校验的任务与费用)、在 iPhone 签署和查询注销结果。Codex 拿到票据与结果，不能借此领取通用外部凭据 |
| [devkey_deploy](deploy-status.md) | check_deploy、可选 get_deployment | 查询预先指定的 ShipKey 签发站点和 GitHub 或 Hayabuild 仓库，支持独立审批页。十份原版查询回复已对照，尚未与实际签发站点联调。此工具本身不能批准、签发或上线 |

另可在受信任的云开发主机启动 [devkey_cloud](../deploy/grant/README.md#从-codex-申请云端模型列表)。可先[离线核对 Codex 选中的账号、设备和工具](../deploy/grant/README.md#生成并核对-codex-云端客户端配置)。它复用 get_deployment、list_capabilities 和 get_status，另可显式打开 request_grant，通过原设备签名向独立站点申请一次测试模型列表。可单独开启 [wait_for_approval](../deploy/grant/README.md#只查远程审批结果) 查询手机决定，这一步不会消耗授权。手机审批后可由操作者领取，也可预先开启 [read_approved_models](../deploy/grant/README.md#由-codex-读取一次获批的模型列表)，限制为本连接提交的一笔申请、一次读取，最多显示 50 个模型 ID。[get_window_status](../deploy/grant/README.md#核对设备时段和剩余次数) 可单独查询手机开启的五分钟授权、剩余次数与两端占用时间，可由操作者运行 read-window，或单独为本机开启 [read_window_models](../deploy/grant/README.md#由-codex-使用一次手机时段授权) 读取一次。本机 stdio 可要求[平台工作负载断言](../deploy/grant/README.md#平台工作负载断言)，在专用站点核验平台与设备双签名。仅覆盖一次测试模型列表申请，尚无托管远程 MCP 服务。

在[重连后核对原申请](../deploy/grant/README.md#codex-重连后核对原申请)时，get_status 可用 resumeId 检查能否继续核对原申请，也可单独用 outcomeId [核对本地领取和读取记录](../deploy/grant/README.md#断线后核对领取和读取结果)，包括已结束和过期的申请。启用 wait_for_approval 后，可用 maxChecks 限制为一次查询。不能跨设备转移授权或使用上游票据。

可让另一台可信机器上的 Codex [经 SSH 连接 HTTP MCP](../deploy/grant/README.md#通过-ssh-连接远程-mcp)。三个查询工具默认可用，可选 request_grant 和 wait_for_approval。也可开启 get_window_status，只查手机授权时段和剩余次数，不能与申请或登记检查同时启用。只支持一个已登记的设备和固定测试模型列表。申请必须启用一次性 OAuth 兑换，远程工具不提供模型读取。

可在源码根目录用 Codex CLI 0.177.3 执行 `cargo test --locked --manifest-path devkey/Cargo.toml --test codex -- --ignored --nocapture`。核对三段工具清单和测试结果。完整差异见[迁移验收表](acceptance.md#shipkey-迁移)。

### 核对部署信息的来源

[ShipKey 的 get_deployment](https://github.com/chekusu/shipkey/blob/7c09f1e117defe245e1d1bc22ffe68c5e25f9b9b/packages/issuer/src/mcp.ts) 读取签发站点的配置。DevKey 按已选择的 MCP 服务回答同名查询，参数为空对象。先核对服务名，再核对回复中的 scope。不要把多个站点的结果合并成一份权限清单。

| 服务与 scope | 可以核对 | 不能据此判断 |
| --- | --- | --- |
| devkey · macConnection | Mac 项目、服务模式、配对、停止和恢复标志 | 云端站点和发布审批 |
| [devkey_grants](grant-mcp.md) · localTestGrant | 当前测试环境、受众、限定的 profiles、配对、暂停及恢复标志 | 其他环境可选服务或某个服务已获准 |
| [devkey_cloud 或 devkey_remote](../deploy/grant/README.md#在-codex-只读核对客户端权限) · cloudTestCatalog | 已固定的站点、公开路由摘要 resource、环境、服务商和受众 | 远端登记是否仍有效、手机在线或已有批准 |
| [devkey_deploy](deploy-status.md#发送审批编号前核对目标) · externalDeployLookup | 显式启用 --show-target 后查看配置中的签发地址、CI 审批页、仓库和来源 | 规则、真实工作流、批准结果或部署结果 |

前两项的 app 只反映本机手机配对是否已撤销。云端查询使用固定站点域名作为 name，app 为 null 表示未查登记。三者的 approvalPage 均为 null，deployApprovals 为 false。外部部署审批页单独使用 deployApprovalPage。DevKey 不接受 ShipKey 原有的环境注册码、票据或授权配置。

## iPhone 上还能做哪些事

| ShipKey iOS 的入口 | DevKey 对应进度 |
| --- | --- |
| [授权、部署、设备配对、节点初始化四类 HTTPS 链接](https://github.com/chekusu/shipkey-ios/blob/9c0b38d2e5e09bab7b566f8312c59e20cbaeb105/Kit/Sources/ShipkeyKit/ApprovalLink.swift) | [扫码核对 Mac](bridge.md#扫码连接-mac)可打开 DevKey 专用配对页，支持保存最多 8 条连接。[模型列表](../deploy/grant/README.md#用-iphone-扫码或粘贴模型列表查找链接)和[计费生成](../deploy/grant/REVIEWED.md#扫码或粘贴计费生成查找链接)分别支持查找链接与二维码，类型不能混用。云端模型列表和单次计费生成可在已登录站点[按完整编号查找待批申请](../deploy/grant/README.md#按编号查找待批申请)，查找与签名分开。另有[申请查找码](bridge.md#扫码查找指定申请)，只定位已配对 Mac 的待批申请。原版四类链接不能直接导入。发布审批另走离线流程 |
| [系统 Passkey 和本机审批密钥](https://github.com/chekusu/shipkey-ios/blob/9c0b38d2e5e09bab7b566f8312c59e20cbaeb105/App/AppModel.swift) | [iOS 签名代码](../phone/src/enclave.rs)使用 Secure Enclave 和当前生物识别集合。缺少系统 Passkey 选择、第三方密码管理器作为签名来源，以及原版签发服务的挑战验证。真机生物识别待测 |
| [多站点收件箱、活动记录、产品请求、推送与节点安装](https://github.com/chekusu/shipkey-ios/blob/9c0b38d2e5e09bab7b566f8312c59e20cbaeb105/App/AppModel.swift) | 支持[汇总最多 8 条 Mac 连接的申请](bridge.md#汇总多台-mac-的申请)，按连接查看数量和核对码、[在每台 Mac 的快照中分组浏览并定位单笔申请](bridge.md#从汇总定位一笔-mac-申请)并重新核对后审批、[筛选未确认送达的决定](bridge.md#筛选未确认送达的决定)、[逐条核实多次丢失回复的决定](bridge.md#一次核实多条未确认决定)、查看单条决定和恢复结果。可选[切换时临时保留各连接的决定](bridge.md#切换连接时保留最近决定)，每条连接 8 项，最长 10 分钟。支持[离线汇总各台 Mac 的决定数与未确认数并按连接打开详情](bridge.md#汇总各台-mac-的最近决定)，也可[按签署时间查看多台 Mac 的决定](bridge.md#按签署时间查看多台-mac-的决定)、筛选未确认送达并打开原连接的一笔记录。独立部署账号可在同一前台会话[暂存和逐笔核实 8 笔云端回执](../deploy/grant/README.md#暂存多笔云端回执)，覆盖模型列表和计费生成。原登录仍有效时，可[在线找回未领取的模型列表授权](../deploy/grant/README.md#找回未领取的模型列表授权)并逐笔确认撤回，仅覆盖当前签发目标。另可[找回同一会话未领取的计费批准](../deploy/grant/REVIEWED.md#找回未领取的计费批准)，无正文、模型和历史用量。无需配对 Mac 即可[查看当前站点单账号的待审收件箱](bridge.md#仅查看本站待审收件箱)。也可[同时查看 Mac 和当前账号两个队列的数量](bridge.md#同时查看-mac-与云端的待处理数量)，可[在两个队列中分别翻页、点选并重新查询详情](bridge.md#从汇总选择一笔云端申请)。发布端可[汇总最多 8 条离线发布申请](../deploy/review/README.md#汇总多个站点的待审申请)，同一审批人在手机按站点和编号分别核对。[多站点收件箱](bridge.md#在-iphone-查看多站点收件箱)可同时登录 3 个独立域名，按站点翻页和签署这两类申请。可选[跨登录查看本站的模型列表和计费生成决定](bridge.md#在-iphone-查看本站审批历史)，近 7 天每类至多 48 笔，不含执行和扣费状态。尚缺同域多账号、在线发布队列、完整历史、产品令牌审批和节点邀请安装 |
| [登记、解除和移除其他设备](https://github.com/chekusu/shipkey-ios/blob/9c0b38d2e5e09bab7b566f8312c59e20cbaeb105/Kit/Sources/ShipkeyKit/DeviceClient.swift) | [Mac 端撤销和换机](devices.md)已有流程。另可用 [iPhone 管理当前目标的客户端邀请](../deploy/grant/README.md#iphone-创建和撤销邀请)，支持[分页核对和撤销此前登记的设备](../deploy/grant/README.md#查看此前登记的设备)。站点可独立开放 [iPhone 管理本账号全部云端客户端](../deploy/grant/README.md#在-iphone-管理本站全部云端客户端)，覆盖手工登记和邀请已归档的设备，也可由[管理员核查与撤销](../deploy/admin/README.md#按账号核对和撤销云端客户端)。同一服务还不能用多部审批手机统一管理。注销账号会话不会解除 Mac 配对 |
| [连接密钥库、断开和规划服务商密钥](https://github.com/chekusu/shipkey-ios/blob/9c0b38d2e5e09bab7b566f8312c59e20cbaeb105/App/Views/VaultView.swift) | Mac 有本地字段管理和轮换计划，尚无手机端连接密钥库并自动同步网关的流程。[上游说明](https://github.com/chekusu/shipkey-ios/blob/9c0b38d2e5e09bab7b566f8312c59e20cbaeb105/README.md)也将自动创建服务商密钥的 Agent 列为未完成，不能凭界面推断端到端可用 |

## Agent 插件的 7 个快捷命令

这 7 个入口来自 [Claude Code 插件命令目录](https://github.com/chekusu/shipkey-agent-plugin/tree/b877c61e9cc47b3305494831db7303a4023a4843/plugins/shipkey/commands)。[DevKey 的 Codex 插件](codex-plugin.md)提供七个本地快捷入口和一个综合入口。这里的名称按用途对照，原版斜杠命令不能直接在 Codex 中使用。

| 原版命令 | DevKey 当前做到哪一步 |
| --- | --- |
| keys | `$devkey:keys` 只读核对 Mac 当前连接的目标、等待状态与可用次数。另可[核对云端客户端](../deploy/grant/README.md#在-codex-只读核对客户端权限)的环境、服务商、本地记录和进程剩余次数。不能领取并复用原版环境令牌 |
| approve-link | `$devkey:approve-link` 只读定位当前待批申请。Mac 可[显示申请二维码](bridge.md#扫码查找指定申请)，已配对 iPhone 也可[粘贴本人 Codex 会话的查找链接](bridge.md#从-codex-粘贴申请链接)，手动刷新后核对。再次打开原链接可[查看仍保留的申请状态](bridge.md#重新打开申请链接时怎么看结果)。云端模型列表可用同一插件[从原 devkey_cloud 连接取回链接](../deploy/grant/README.md#从原-codex-连接取得链接)，也可用 devkey-grant review-link 在原设备生成。尚不解析原版日志或网页链接，不提供浏览器审批 |
| app | `$devkey:app` 提供安装说明，[devkey-tunnel app](../deploy/tunnel/README.md#查看-iphone-安装指南) 离线显示公开指南二维码或 JSON。支持[安装预检和指定设备开发安装](apple.md#从终端安装到指定-iphone)，缺直接分发、按部署发现应用和网页审批通用链接 |
| pair | `$devkey:pair` 只读检查当前 Mac 绑定并引导本人在桌面或[独立终端扫码](../deploy/tunnel/README.md#按计划扫码)。仍需提前登记手机公钥，缺少上游签发站点的配对流程 |
| gateway | `$devkey:gateway` 支持本机测试池及[单独绑定的云网关](../deploy/grant/README.md#从-codex-单独核对网关)。可离线核对模型列表路由，另行开启后只请求一次公开状态。独立客户端支持[九家服务商的地址核对、网关标记和获批读取回执](../deploy/grant/README.md#核对网关地址与连通性)。仍缺自动发现签发方、列出全部活跃授权和通用 SDK 转发 |
| need | `$devkey:need` 显式申请一项已登记的操作，可附任务标题与费用声明，获批后停止。修改理由、执行和恢复另用综合入口。尚不能给整个云环境追加长期能力 |
| cloud-setup | `$devkey:cloud-setup` 引导生成[六种平台安装计划](../deploy/grant/README.md#云开发环境)，Linux 初始化脚本固定版本并核对公开路由。已登记的客户端可用独立指纹核对设备、账号和完整路由，再[联网核对登记和网关](../deploy/grant/README.md#联网核对登记和网关)。支持[独立只读设备密钥目录](../deploy/grant/README.md#独立只读密钥目录)，重建后可用[原申请完整编号离线核实是否能继续](../deploy/grant/README.md#离线核对中断的申请)。支持固定公钥、租户和主体的 WAG 校验与[一次性 OAuth 兑换](../deploy/grant/README.md#一次性-oauth-兑换)。需另行登记客户端，缺少原版环境密钥、通用 skwa1 互通、JWKS 发现与更新、自动续期和各平台在线实测 |

另见[插件执行脚本](https://github.com/chekusu/shipkey-agent-plugin/blob/b877c61e9cc47b3305494831db7303a4023a4843/plugins/shipkey/skills/shipkey/shipkey-agent.mjs)。它还包括为子进程准备临时授权环境、设置远程 MCP 和提交密钥池变更等命令。DevKey 的密钥池检查、请求签名和本地 Codex 配置只覆盖其中部分步骤。

## 8 个密钥管理命令的实际范围

下表按 [ShipKey CLI](https://github.com/chekusu/shipkey/tree/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/src/commands) 的用途对应，DevKey 的参数与执行方式不同。

| ShipKey | DevKey 已有部分 | 尚缺部分 |
| --- | --- | --- |
| scan | [扫描项目、模板及 Git 暴露](scan.md)，生成和合并配置草稿。按需[推断 GitHub 工作流和根 Worker 的目标映射](scan.md#在草稿中推断部署目标)，用 72 组虚构项目与上游对照。DevKey 可[限制仓库密钥来源并排除部署作业引用](scan.md#限制-github-仓库的密钥来源)，另可[单独绑定多个 Worker 环境](scan.md#分开配置多个-worker-环境)，支持[跨子项目匹配命名环境](scan.md#为多个子项目分别选择-worker)，已和 Wrangler 对照 30 个目标 | 自动推断跨目录密钥来源、实际仓库与 Worker 核验、原地配置更新兼容性 |
| list | [按项目和环境核对已有名称清单](vault-review.md#一次核对多个环境)，支持原版 list 和 list --all 输出。Mac 可用 [op-list](vault-review.md#在-mac-上核对-1password-项目条目) 直接比对配置标题与 1Password 活跃、归档清单，已用虚构客户端验证。[bw-list](bw-list.md) 能直接核对专用 Bitwarden 个人文件夹中的隐藏字段，三个环境与上游对照了 156 个虚构字段 | 真实账号验收、直接跨项目枚举分区和字段、Bitwarden 组织共享库 |
| set | 1Password [新建](op-create.md)、[替换](op-replace.md)、[多字段编辑](op-fields.md)，需逐项确认。Bitwarden 支持[首次创建单字段个人安全笔记及核实中断结果](bw-create.md)，用虚构数据对照上游 156 组创建请求。[追加或替换一个隐藏字段](bw-edit.md)对照了 312 组已有笔记变更，支持中断后只读核对目标值 | 真实库写入联调、含附件或其他项目的笔记、自动创建文件夹及跨项目批量操作 |
| push | [多文件选择、冲突检测、生成映射](push.md)和[单文件 1 至 8 个 1Password 条目的引用迁移及整组回退](reference.md)。1Password 可[批量创建 1 至 8 个新条目](op-create-many.md)，按服务商分组，支持中断后只读核实。可[一次向同一已有条目写入 2 至 8 个字段](op-push.md)，与上游对照了 156 组新增和更新。可[按顺序写入 2 至 8 个已有条目](op-many.md)，对照了原版 writeMany 的两条完整模板和提交顺序。中断时先只读核实，再跳过已匹配的条目。1Password 还可[混合新建和编辑](op-mixed.md)，用同一模拟客户端核对 writeMany 的两种提交顺序和保留分区。Bitwarden 可[从环境文件新建一条含 1 至 8 个字段的安全笔记](bw-create.md#从环境文件一次新建多个字段)，对照了上游创建后追加的 156 组双字段结果，支持中断后只读核实。也支持[从一个环境文件向已有笔记批量写入 2 至 8 个字段](bw-push.md)，用 156 组虚构笔记核对提交结果。可[按顺序写入 2 至 8 条已有个人笔记](bw-many.md)，中断后核实并跳过已匹配条目 | 真实账号验收、跨文件夹与跨项目批量提交、跨文件自动改写 .env |
| pull | [按模板选择字段](vault-review.md)，[按环境和 Wrangler 配置生成并检查 1Password 引用文件](vault-review.md#按-shipkey-规则生成环境文件)，[补齐空值或缺失项并可撤销](vault-review.md#合并已有环境文件并撤销)，可[跳过 .envrc 只新建主文件](vault-review.md#只准备指定字段的主文件)、[直接指定要合并的字段并撤销](vault-review.md#指定字段补齐已有文件并撤销)、[根据上次配置更新已有的 1Password 引用并撤销](vault-review.md#更新已有的-1password-引用)、[按空白模板只合并所需字段并撤销](vault-review.md#按模板补齐已有文件并撤销)、[单独补齐已有的 .dev.vars](vault-review.md#补齐已有的-devvars)、[生成及核对仅含选定引用的 .envrc](vault-review.md#为-direnv-生成引用文件)、核对主文件后单独[更新已生成的 .envrc 并撤销](vault-review.md#更新已生成的-envrc-并撤销)，或[一次准备主文件和 .envrc 的同一组选定引用](vault-review.md#同时生成环境文件和-envrc)，可[用空白模板选择两份文件的字段](vault-review.md#用空白模板同时选择两份文件的字段)，按原摘要复查和补齐缺少的文件。还可[成对更新主文件和 .envrc](vault-review.md#同时更新主文件和-envrc)，支持中断后核实、续办和反向撤销。普通项目可[连同已有的 .dev.vars 一起更新](vault-review.md#同步更新已有的-devvars)，也可跳过 .envrc | 批量取值、任意已有值覆盖、自定义多文件自动更新和进入目录自动读取密钥 |
| status | [项目状态报告](project-status.md)关联库字段、别名与目标名称。可[合并核对这三项与原版同步记录](project-status.md#逐个目标核对同步记录)，对照了 360 份虚构项目报告。可[核对原版 synced.json 的时间和环境，并与本地文件比较短指纹](ledger-status.md)，可[读取 Bitwarden 专用文件夹的当前值并批量比较短指纹](ledger-status.md#直接比较-bitwarden-中的当前值)，已对照 60 个虚构目标位置。可[核对 1Password 单条目的多个字段和部署别名](ledger-status.md#直接比较-1password-中的当前值)，也可[一次核对 2 至 8 个已有条目](ledger-status.md#一次核对多个-1password-条目)。两种布局都用相同的 60 个 1Password 位置复测。可[离线核对两台机器的记录副本](ledger-status.md#离线核对两份同步记录)，分别处理不同盐值。可[保存单目标同步记录](sync-run.md#单目标同步与历史)，或用 [sync-github 和 sync-worker 的 --record](sync-run.md#给直接同步保存回执) 记录本次直接提交，也可[汇总跨任务历史](sync-run.md#汇总本地同步历史)并标出同一配置的记录。[指定任务复查](sync-run.md#查看归档与核对变化)对比来源版本和 GitHub、Worker 元数据，可查归档 | 两种密钥库真实账号验收、跨机器实时变更追踪。未启用记录的旧提交无法补录。名称齐全不能证明值一致 |
| sync | [检查来源与目标名称](destinations.md)，标出缺项。Mac 可[单项同步到个人私有仓库](github-sync.md)，也可向[已有 Worker 提交一个绑定](worker-sync.md)，[1 到 8 个位置分步同步](sync-run.md)可按序续办，支持[同一 GitHub 仓库的多个别名](sync-run.md#同一仓库的多个别名)和[同一 Worker 的多个绑定](sync-run.md#同一-worker-的多个绑定)，逐次核对最新部署，支持[按账号和脚本 tag 绑定 Worker](scan.md#绑定-worker-的账号和脚本)，模拟中断后阻止重发 | 真实账号端到端验收、组织与跨字段同步。两种目标均无法回读密钥值 |
| rotate | [轮换范围、进度、恢复与归档](rotation.md)，手动轮换可[关联分步同步并复查后登记全部目标](rotation.md#用本轮同步回执登记目标) | 服务商自动生成和撤销、密钥库自动更新、真实多绑定发布及端到端验证 |

## 网关覆盖范围

- **模型列表**可分别配置 OpenAI、Anthropic、Gemini、DeepSeek、xAI、OpenRouter、[火山方舟 Ark](edge-compatibility.md#火山方舟-ark-模型列表)、[ElevenLabs](edge-compatibility.md#elevenlabs-模型列表) 和 [Fish Audio](edge-compatibility.md#fish-audio-公开语音模型)。单实例选定一个环境和服务商，只取第一页模型 ID。
- **生成和流式输出**有[单次审批生成](../deploy/grant/REVIEWED.md)、[受限文本 SSE](../edge/STREAM.md) 和 [OpenAI Realtime 文本](../edge/REALTIME.md)。SSE 限 OpenAI、xAI、DeepSeek、OpenRouter 和火山方舟（北京）的单条文本请求。不能据此推断支持多轮、工具调用、音频或文件。
- **App Store Connect** 已按 [ShipKey 的 asc 路由](https://github.com/chekusu/shipkey/blob/173d037eb1e9eecea939e1b47850de7bdbc054a8/packages/gateway/src/providers.ts#L80-L88)迁移[单一应用的只读核对](../edge/ASC.md)。支持管理员签发 60 秒 sk1，也可在专用实例由[配对手机批准一次核对](../edge/ASC.md#用配对-iphone-批准一次核对)。客户端通过网关核实数字 ID 和 Bundle ID。网关按请求生成短期 Apple JWT。固定上游签名测试仅核实票据格式，尚未接入 iPhone 签发 sk1、通用 App Store Connect API、构建管理或发布，真实 Apple API 待验。
- **尚缺整条服务商路由**的上游示例包括 fal、RunPod、Browser Use。扫描器识别一项密钥不代表网关能调用它。
- [145 组模型列表对照](edge-compatibility.md)中，20 组转发一致，72 组双方拒绝，53 组 DevKey 额外拒绝。这是选定输入的对照结果，不能换算为迁移百分比。

## DevKey 新增的 Mac 权限管理

预登记的服务重启和 DNS、HTTP、HTTPS、SOCKS、VPN 测试属于 DevKey 的本机扩展。多轮网络权限限定同一目标，最多 5 分钟、3 轮。同一次启用期间，[本机脚本可以逐组核对设置和剩余时间](network.md#脚本在每组测试前核对本轮设置)。预览用模拟配置测试 5 类网络各 5 个场景。断线后可[从 Native Shell 概览核对原申请的恢复记录与当前设置](network.md#在-mac-概览核对)。[命令行停止](install.md#从命令行确认停止)会检查网络恢复和撤销记录是否已保存。Mac 预览版不含系统特权服务，不能消除所有 sudo 或系统隐私授权提示。

目标 Mac 还可[限时向配对 iPhone 共享锁屏提示](remote-desktop.md#在-iphone-查看目标-mac-的锁屏提示)。单台和多台刷新按已验证连接区分，提示不会改变任何授权。另可在两端分别允许[本次共享锁屏时提醒一次](alerts.md#mac-锁屏时提醒一次)。这项 DevKey 扩展沿用个人 Mac 直连 APNs，实际送达待真机验证。

另可配置只读的 [devkey_desktop](remote-desktop.md#让-codex-等候解锁)。Codex 可以查看锁屏信号、等候本人解锁，并检查指定签名钥匙串的锁定状态。远程恢复桌面要通过已获准的屏幕共享连接，由本人完成 Mac 登录。钥匙串已解锁也不代表签名私钥已允许使用。

真机验收顺序为[开发签名和指定 iPhone 安装](apple.md#从终端安装到指定-iphone)、[加密配对](bridge.md)、[用户级审批与撤销](paired.md)、[Mac 签名与公证](release.md)、[隔离网络实测](system-network.md)。每一步单独记录结果。模拟器或普通用户预览通过后，真实网络变更仍需单独验收。
