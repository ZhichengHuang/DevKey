# 正式交付验证清单

用可复现测试和实机证据区分开发预览与可发布版本。编译检查、模拟执行和真机验收分开记录。上游参考版本为 [ShipKey 5f0f7d6](https://github.com/chekusu/shipkey/tree/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac)。

| 范围 | 当前证据 | 正式交付前还需验证或实现 |
| --- | --- | --- |
| Codex 和 Mac 授权 | Codex CLI [本地部署、逐目标风险和本连接权限查询](codex.md#只读检查)、[操作影响及审批上限](codex.md#申请前核对操作影响)、MCP 实际调用、[票据更正、跨连接隔离和模拟 HTTPS 恢复](codex.md#按能力名申请和等待)、[同一连接找回申请与历史回执](codex.md)、[按编号结束任务](codex.md#按编号结束任务)、新一轮 HTTPS 测试期间迟到的旧任务结束请求被拒、原结束回执重查、跨连接隔离、[更正理由和拒绝旧签名](codex.md#补充等待中的申请理由)、可指定时长的只读等待、断开辅助程序后拒绝迟到审批、撤销后重复请求不再发起审批、两次模拟重启共用一次批准、加密 HTTP 桥、模拟审批、撤销和恢复测试 | Codex 实际任务、[真机票据申请](paired.md#真机检查票据申请)、账户隔离、安装后最小权限验证、[真机撤销与唤醒联调](paired.md)、[手机旧页面与理由更新](paired.md#真机检查理由更新) |
| 网络与服务 | [三轮模拟 HTTPS 代理切换](network.md#同一目标反复启用和恢复)、VPN 模拟轮次间手机撤销、旧恢复请求拒绝、共享期限、冲突与审计失败测试，Codex 下五类网络各五种模拟场景，单次执行审计丢失时尝试恢复，结束或恢复审计写入失败时报告缺失，多轮恢复审计两次独立写入分别失败时均停止复用授权、[HTTP 与 HTTPS 同端口签名隔离和重启恢复](network.md#选择代理开关)、实机入口的错误目标与失败清理检查、模拟预检、进程强制终止与重启、损坏策略、互斥锁、冲突恢复、模拟休眠与写入前过期、输出管道超时和 macOS 输出解析测试 | 隔离 Apple Silicon Mac [逐项核验真实网络变更与恢复](system-network.md)、[真机多轮与撤销](paired.md#真机检查多轮网络授权)和[系统模式 25 项检查](system-network.md#多轮启用与轮次间撤销)、服务重启、睡眠恢复、崩溃重启和卸载前恢复 |
| iPhone | Rust iOS 目标检查、模拟器安装和启动、[配对二维码独立解码及链接核对](bridge.md#扫码连接-mac)、错误模式拒绝与模拟钥匙串验证、签名协议、前台等待的模拟时钟与生命周期测试、界面到 Mac 内存加密查询、[核对码与多申请选择](bridge.md#按核对码选择申请)、拒绝、单次批准、撤销、迟到回执与[会话结束后核实决定](bridge.md#核实上次决定)测试、[手机查询网络恢复](bridge.md#在手机核对网络恢复)的界面超时、连接结束、多轮序号、唤醒与到期、恢复冲突和旧协议兼容测试、双 Mac 内存加密互操作及跨机签名拒绝、旧记录迁移与界面切换测试、预览换机、旧密钥拒绝、撤销副本恢复、临时目录中的系统策略换机测试 | 签名安装、Face ID 取消与重录、[真机相机与扫码连接](bridge.md#扫码验收)、[真机多申请验收](paired.md#真机检查多条申请)、[真机核实已结束的决定](paired.md#真机核实已结束的决定)、[真机核对网络恢复](paired.md#真机核对网络恢复)、[真机前台等待与中断](paired.md#真机检查前台等待)、[真机双连接与钥匙串迁移](bridge.md#双连接验收)、同一服务支持多部手机、[真机撤销、换机和重启复核](devices.md#复核与真机验收)，正式版管理员路径与策略保留检查 |
| [个人 APNs 提醒](alerts.md) | [桌面启动与切换模式](alerts.md#从-mac-桌面启动)的界面测试、等待期间关闭父进程管道、模式错误时拒绝读取钥匙串、本地签名登记和关闭、加密交互、发送进程隔离、过期与重放拒绝、ES256 验签、内存 HTTP/2 固定通知和签名权限匹配测试 | [真机登记、锁屏送达和停用](alerts.md#真机验收)、真实桌面退出与强制退出、钥匙串访问控制、跨网验证和多人中继 |
| 独立部署与注册 | iPhone 独立账号密钥、离线复制 ID 的界面测试、[按账号限时批准注册](../cloud/PACKAGE.md#按账号批准注册)、Worker/D1 本地注册与停用、短期登录、[单独及批量退出其他会话](../cloud/README.md#管理其他会话)、跨账号隔离、[离线生成独立部署模板](../deploy/README.md)、[本地注册和登录限流](../cloud/README.md#注册和登录限流)及[本地备份恢复演练](../cloud/PACKAGE.md#备份恢复演练) | [真机按账号注册与登录](#按账号注册验收)、边缘节点限流与共用网络误限、账号恢复、设备管理、真实 D1 备份恢复及独立域名演练 |
| 远程连接 | Noise 双向加密、固定 Mac 公钥、跨请求替换和篡改拒绝测试 | 独立协议审查、跨公网真机测试、离线恢复和超时验证 |
| 网关授权 | [Rust 校验器](../gateway/README.md) 通过上游签发样本、密钥轮换、服务交集、环境撤销和无有效快照拒绝测试。[独立的 Codex 测试网关](grant-mcp.md)已验证本机校验、即时注销、连接隔离和丢失回复恢复。[本地签发](grants.md) 已通过模拟手机审批、跨连接拒绝、限时续期和撤销测试。[独立实时校验](../gateway/README.md#实时签名校验)通过回环 HTTP、旧回复重放拒绝、状态服务离线和签名失效检查。[本机环境暂停](environments.md)通过模拟手机签名、跨会话撤销、保存失败重试与中断恢复测试 | [真机核对一次性签名](grant-mcp.md#自动化与真机验收)、环境暂停、跨机 HTTPS 实测、生产公钥分发与跨节点环境撤销同步、实际调用及凭据隔离 |
| 服务商 API | [模型列表](catalog.md)的[离线密钥管理](catalog.md#在-mac-管理模型密钥)验证服务互斥、输入不符、策略变更及管道拒绝。macOS CI 在临时钥匙串内用合成数据验证新增、重复拒绝、替换、移除与跨环境隔离。使用真实回环 HTTP 验证两种认证头、重定向拒绝、响应筛选、等待钥匙串及 HTTP 期间撤销。Codex 验证拒绝路径。[本机 HTTP 接口](catalog.md#单次-http-验收)已通过模拟控制服务的成功响应、多进程错误随机码、断连、迟到审批与拒绝测试 | [默认钥匙串选择、终端隐藏输入、访问授权弹窗](catalog.md#本机验收)与真机签名，受限测试密钥和线上接口验收，通用转发与流式响应 |
| 发行 | 只读 CI、Rust 打包工具、iOS 描述文件样例与最小权限检查、Mac 临时签名测试程序的归档解包及签名权限比对、后台注册流程模拟、[离线检查安装文件](install.md#检查安装文件)、拒绝异常网络策略文件、预览校验结束后的维护检查、未保存暂停阻止注销和停止后重试、预览包签名校验、正式版拒绝路径及模拟公证回执检查 | [开发证书、目标设备名单与真机 IPA 安装](apple.md#本机签名预检)、[真实 Apple 签名、公证、装订和独立 Mac 下载验收](release.md)、[真机升级、回滚和卸载验证](install.md#真机维护验收) |

## 部署审批查询验收

按[配置说明](deploy-status.md)单独启用 devkey_deploy。在授权的预发布站点，用同一条等待中记录的编号和链接分别核对仓库、完整提交、工作流和期限。确认只访问查询路径，审批仍处于等待状态。使用既有历史记录核对拒绝、已使用和过期结果。换错站点的链接应在发出请求前失败，仓库不符的结果不能返回详情。移除该服务并重连，检查本地 Mac 审批工具不变。不要为测试发放生产令牌。

## 按账号注册验收

在使用独立 D1 的预发布域名上，按[账号服务部署步骤](../cloud/PACKAGE.md)执行。需要两部有生物识别的真机。记录版本、操作时间和通过情况，避免把身份标识、登录证明和会话凭据写入公开报告。

1. 从旧实例升级时，先备份并核查停用记录，补齐至 0003 后部署。保持 closed，确认原用户能登录、停用用户被拒绝、两部新手机均无法注册。
2. 将两部手机切换到飞行模式并关闭 Wi-Fi，分别输入同一账号域名后复制本站 ID。验证两台不同，同一台重启应用后不变，换域名后不同。检查剪贴板只有完整的 43 位 ID。
3. 恢复网络，将站点改为 approved。只给第一台限时批准，先试「登录已有账号」，确认被拒且批准保留。再用「注册并登录」验证生物识别、账号 ID 与批准一致，数据库中对应的批准已删除。第二台仍无法注册。
4. 分别验证第二台批准到期、管理员取消、重新批准后注册成功。两台均点「查看其他会话」，记下各自当前短码，仅在本地核对。确认没有对方的会话。
5. 在第一台彻底关闭应用，不点退出。在 15 分钟内重新登录两次，分别核对短码，确认旧会话在其他会话列表。先选择旧会话，改选另一个，确认前检查服务端无写入。确认后只撤销最终选中的会话，当前登录和第二台均保持有效。断网时选择退出其他会话，确认超时后保留当前登录、清空旧列表且不重试。联网后主动查看。
6. 在隔离测试站点保持第一台账号超过七个有效会话，确认显示总数和六个其他会话。确认「退出其他会话」后仅当前会话保留，第二台不受影响。检查「退出所有会话」和管理员停用第一台也不影响第二台。另测断网时「退出登录」，收起再展开面板，检查超时提示服务端状态未确认，本地不再显示已登录。
7. 最后切回 closed，清理测试批准。按[恢复演练](../cloud/PACKAGE.md#备份恢复演练)确认旧会话及旧批准均未生效。账号操作应始终不改变 Mac 配对或执行权限。

## 重新生成验证包

1. 确认 main 上的 Mac、手机和账号服务都有匹配的成功运行。若构件已过期，分别手动运行 [Mac](../.github/workflows/check.yml)、[iPhone](../.github/workflows/phone.yml) 或 [账号服务](../.github/workflows/accounts.yml) 的工作流。创建验证包无需 Apple 签名或 Cloudflare 凭据。
2. 等三个组件完成后，在 [DevKey preview kit](../.github/workflows/kit.yml) 的 Actions 页面选择 Run workflow，使用 main。验证包工具本身有变更时也会触发一次。普通源码更新不自动组包，避免在组件仍构建时混用版本。
3. [脚本](../.github/kit/assemble.sh) 在各工作流最近 20 次成功运行中选择本仓库 main 上的匹配构件，只接受推送或手动触发的祖先提交。它比较各自的工作流、源码、打包输入及锁文件，允许文档等无关改动。找不到匹配构件、摘要不一致、Mac 包内含系统守护进程或账号服务默认开放注册或包内迁移与源码不符时会失败。原始工作流与摘要写入 BUILDS。
4. 组包后，[自动复测脚本](../.github/kit/test-package.sh)在新的 Linux 目录重新解压 ZIP，重新生成清单并比对，核对 BUILDS 的提交号、起始指南和本次提交的全部源码。随后从解压目录按锁文件运行服务、桌面、手机、账号、网关、打包及部署工具测试，用新编译的 Linux 辅助程序和临时应用目录验证离线检查、恢复提示及拒绝可写策略。另用临时 P-256 公钥检查五类不安全的策略文件，核对模拟 VPN 恢复审计已写入、策略被拒且服务未上线。离线生成示例域名模板并核对 Worker 配置与账号包一致。先检查三种 model-key 操作在非交互调用下均拒绝且未创建用户配置目录，再在隔离目录用 curl 检查单次 HTTP 模型列表接口在服务离线时拒绝并移除套接字。另用经摘要验证的 Codex CLI 0.177.3 执行 MCP 联调。测试结束再核对源码、清单和 ZIP。任一步失败都会阻止上传。测试阶段不使用组包步骤的 GH_TOKEN。
5. 下载归档后，先核对外层 SHA256SUMS。解压内部 ZIP 再核对其中的 SHA256SUMS。验证包只含版本库文件和已验证的预览构件，不使用自有 Apple 证书、描述文件、部署配置或测试数据库。摘要用于检测损坏，不能替代 Apple 签名和公证。对相同的源码提交和相同的三个原始构件，封装时统一文件时间、权限及顺序。可从组包步骤日志读取内部 DevKey-preview-kit.zip 的 SHA-256，在独立环境比较。重新编译 Apple 应用或更换构件后摘要可能变化。

### 在 Linux 复测已下载的验证包

使用可信的独立源码检出，切到与包内 BUILDS 第一行相同的完整提交，并从该提交对应的成功工作流确认 ZIP 摘要。需要稳定版 Rust、Git、GNU coreutils、OpenSSL 3、unzip、jq、支持 Unix 套接字的 curl 和 PATH 中的 Codex CLI 0.177.3。只对自己确认来源的验证包执行以下操作。不要把未知来源的压缩包交给脚本。

在源码根目录运行。将命令中的路径替换成已下载的外层归档。脚本会解压、编译并执行源码测试，临时目录需有充足空间。复测不启动内含的 Apple 应用，也不触发真实设备操作或云端部署。

```sh
export RUNNER_TEMP="$(mktemp -d)"
export GITHUB_SHA="$(git rev-parse HEAD)"
unzip -q /path/to/outer-artifact.zip -d "$RUNNER_TEMP/output"
bash .github/kit/test-package.sh
```

检查输出中的 `test codex_discovers_and_calls_devkey ... ok` 和末行 `Rechecked source, manifest and ZIP after regression tests.`。真实 Mac 应用和 iPhone 模拟器的运行证据分别见 BUILDS 所指的 Apple 工作流。真机和系统服务测试仍需独立执行。

## ShipKey 迁移

下表使用 [ShipKey 中文说明](https://github.com/chekusu/shipkey/blob/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/README.zh.md)和对应提交的源码作基线。DevKey 的 macOS 服务重启与网络测试是独立功能。上游 iPhone 应用和 Agent 插件各有自己的仓库，仍需单独核对版本与兼容性。

### Agent 请求与审批

按上游 [MCP 工具定义](https://github.com/chekusu/shipkey/blob/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/packages/issuer/src/mcp-tools.ts)逐项对照 [DevKey 工具](../devkey/src/main.rs)。下表列出相近的用户操作。前三项沿用上游名称并接受空对象，返回本机数据。八个工具名分布于[三个服务](codex.md#按用途选择服务)，票据仅在各自当前连接内有效。两套服务的身份、权限范围及其他工具仍有差异，现有 ShipKey 客户端无法直接切换到 DevKey。

| ShipKey 工具 | DevKey 已能验证的操作 | 迁移缺口 |
| --- | --- | --- |
| get_deployment | [get_deployment](codex.md#只读检查) 查询本机项目、服务模式、审批入口、配对要求及停止和恢复标志 | 云端部署信息、网页审批、环境注册码与授权配置列表 |
| list_capabilities | [list_capabilities](codex.md#风险和有效期) 按目标列出影响、风险、最坏后果、手机选项及剩余次数，与 mac_list_operations 共用策略 | 上游清单定义的环境级能力、自定义风险与长期授权 |
| get_status | [get_status](codex.md#只读检查) 汇总本连接的等待申请、可用次数及终态，mac_current_task 可进一步核对回执 | 跨容器的环境级持有权限与续期窗口 |
| request_grant | [devkey_grants](grant-mcp.md)按固定环境、服务与受众申请本机一次性校验。支持独立票据、更正、等待、主动结束与环境暂停。原有[私有管道](grants.md)单独处理令牌领取和续期 | 远程注册、环境级身份、动态配置选择、长期能力、审批链接和上游票据互操作 |
| request_capability | [按已配置的完整能力名申请临时权限](codex.md#按能力名申请和等待)，复用原生审批与网络预检 | 环境级常驻权限、上游令牌与票据互操作 |
| add_reason | [按票据更正理由](codex.md#票据与申请编号)或使用 mac_update_reason，原期限不变、旧签名失效 | 上游票据、无理由申请、理由变化提醒的真机送达及联调 |
| wait_for_approval | [按票据等待](codex.md#读懂返回状态)默认 25 秒，按编号等待默认 15 秒，均可选 0 至 50 秒 | 上游票据与跨连接查询 |
| check_deploy | [独立 Rust MCP 服务](deploy-status.md)支持已配置的 ShipKey 站点与 GitHub 仓库。按编号、链接或等待提示查询，已用五种上游回复、回环 HTTP 和 Codex 工具清单验证 | 真实签发站点联调、自托管部署审批、跨域审批页和 Hayabuild |

### 服务与客户端

| 上游范围 | 已验证的部分 | 迁移验收仍需覆盖 |
| --- | --- | --- |
| [issuer](https://github.com/chekusu/shipkey/tree/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/packages/issuer) | 普通用户预览进程的手机签名、测试令牌续期与[环境暂停](environments.md) | 云端策略同步、多设备、浏览器 Passkey、跨节点撤销、密钥轮换、GitHub OIDC 逐提交部署审批与受限 Cloudflare 临时权限 |
| [gateway](https://github.com/chekusu/shipkey/tree/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/packages/gateway) | [sk1 校验器](../gateway/README.md)兼容上游样本，测试池可在线校验撤销。[模型列表](catalog.md)支持独立审批和[单次本机 HTTP 请求](catalog.md#让本机-http-客户端读取一次) | 通用 HTTP、流式与 WebSocket 转发，按服务商和路由隔离凭据，实际断流和撤销故障演练 |
| [node](https://github.com/chekusu/shipkey/tree/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/packages/node)、provisioner 和 demo | [独立账号服务](../cloud/README.md)可在本地验证注册与登录，账号不能授予 Mac 权限 | 一体化自托管节点、邀请、独立租户的资源开通与回收、产品令牌和演示环境隔离 |
| [CLI](https://github.com/chekusu/shipkey/tree/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/src/commands) 和 core | [本地文件检查](scan.md)支持显式文件、模板差异、重复和引用形式，139 条上游虚构样本覆盖 50 个服务商及 General。模型列表支持在默认钥匙串离线新增、替换、移除及审批后读取 | 1Password、Bitwarden 和设备密钥，项目级递归发现、工作流与部署配置解析、可逆的 .env 引用迁移、同步、轮换与日志脱敏 |
| [iPhone](https://github.com/chekusu/shipkey-ios)、push-relay 和 [Agent 插件](https://github.com/chekusu/shipkey-agent-plugin) | Native Shell 手机界面、前台等待、[个人 Mac 直连 APNs 提醒](alerts.md)、[加密配对协议及二维码核对](bridge.md)、本地 Codex CLI | 真机生物识别、APNs 真机送达、多人推送中继、相机扫码、浏览器审批、云端 Codex、Claude、Cursor 与 Gemini 等客户端互操作 |
