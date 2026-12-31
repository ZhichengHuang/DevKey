# DevKey · Apple Silicon 命令行工具预览

独立工具包。请先按可信来源提供的外部 SHA-256 核对 ZIP，解压后进入所在目录执行以下只读检查。

```sh
shasum -a 256 -c SHA256SUMS
cat REVISION
for name in devkey-grant-check devkey-grant devkey-stream devkey-review devkey-site devkey-accounts devkey-tunnel devkey-lock-check devkey-signing-check devkey-signing-trial devkey-xcode-check devkey-xcode-archive devkey-ui-rehearse devkey-ui-steps devkey-paired-check; do
  lipo -archs "./$name"
  codesign --verify --strict "./$name"
  codesign -dvvv "./$name"
done
```

十五份工具均为 Apple Silicon 开发构建，临时签名。预期架构为 arm64，签名信息包含 Signature=adhoc。此签名不证明开发者身份，未做 Apple 公证。若 macOS 阻止运行，请保持系统安全设置，核对 REVISION 并从可信的相同提交源码编译。不要用 sudo，不需安装常驻服务。

- devkey-grant-check 用于核对 ShipKey 短期令牌。按 GATEWAY.md 使用 --request 逐个检查方法、服务路径和来源范围，结果不触发调用。
- devkey-signing-check 可[检查指定签名身份](#检查指定签名身份)，只对选定的已解锁文件查询，不执行签名。
- devkey-signing-trial 可由本人[对比锁屏前后的私钥访问](#对比锁屏前后的私钥访问)，只对固定临时文本执行一次试签。
- devkey-paired-check 用于[核对已配对的预览服务](#核对已配对的预览服务)。可选择只检查本机，或由本人使用 iPhone 参与模拟网络测试。
- devkey-lock-check 用于[检查测试中断](#检查测试中断)和[只读检查 Mac 锁屏标志](#只读检查-mac-锁屏标志)，无需先安装应用、配对手机或运行 Codex。
- devkey-site 用于生成和核对本机 Cloudflare Tunnel、WAF 和账号服务配置，见 SITE.md。先在工具目录设置 `tool="$(pwd -P)/devkey-site"`，即可跳过编译。prepare 和 check 不读取隧道凭据，不绑定 DNS，也不会发布服务。
- devkey-tunnel app 离线查看 iPhone 开发安装指引。app --qr 只显示公开指南，app --json 只说明版本支持范围。
- devkey-tunnel 的隧道命令仅接受带 --private-home 的独立单桥计划，要求配套的 DevKey.app 支持 bridge-check --private。旧版 TCP 登录项需要先停用并迁移。在本人终端按 TUNNEL.md 使用 `devkey-tunnel check --json` 离线核对计划和凭据，支持 cloudflared 创建的 0400 只读凭据和空 Endpoint。报告只指出本地检查结果。请先检查、再做前台验收，最后按需生成用户登录项。前台运行后，verify-https、pair 和 wait-inbox 会访问已核实的计划域名。pair 在本人终端显示二维码，wait-inbox 等待新签名刷新。升级或移除工具前先停用隧道登录项。
- 需要同时邀请多名用户时，按 ACCOUNTS.md 的「批量批准和撤回首次注册」准备名单，在本地演练后再操作独立站点。
- devkey-accounts 是独立站点管理员工具。在工具目录设置 `site="$(pwd -P)/devkey-site"` 与 `admin="$(pwd -P)/devkey-accounts"` 即可跳过两条 cargo build 命令和编译路径设置。可按 ACCOUNTS.md 运行 site-link 离线生成账号站点地址，加 --qr 可在本机前台终端显示二维码。已部署站点可直接按 ACCOUNTS.md 运行 check-https 核对公开入口。加上 --all-routes 可覆盖注册、会话查询和退出等 8 条标准账号路由。管理数据库前先安装 Node.js 24 和 Wrangler 4.173.1，再回到完整包的 DevKey 目录，按「本地演练」验证 D1 初始化、批准及撤回。在 ACCOUNTS.md 的「批量核对注册批准」中查看名单格式和按摘要撤回的步骤。若要保留账号并退出其所有有效会话，请阅读 ACCOUNTS.md 的「保留账号并退出全部会话」，核对身份及范围后再用 logout-all。需要阻止重新登录时请先阅读 ACCOUNTS.md 的「停用账号并核对撤销结果」，工具不提供重新启用。核对手工和邀请登记请见 ACCOUNTS.md 的「按账号核对和撤销云端客户端」，先用 review-devices 只读比对，退役单台时再考虑 revoke-device。仅收回计费文本生成许可时，请按 ACCOUNTS.md 的「只停用单台设备的计费文本生成」先用 review-text-access 核对，再用 disable-text-access 停用。不要将管理程序交给 Codex 或在生产库使用示例 ID。
- 共享只读测试环境的管理员请先读 TEAM.md。使用 `./devkey-grant team-schema` 生成独立账号库的可选结构，按完整资源编号和账号核实分配。普通客户端无需维护成员名单。
- 成员离开团队时先按 TEAM.md 的「按账号移除团队权限」运行 team-impact 只读预检。team-offboard 生成限时撤权 SQL，team-verify-offboard 用原名单核对回执。最后用更新后的名单重新审计。
- `./devkey-grant cloud-routes < routes.json` 离线核对多个站点和同名环境。按 GRANT.md 的「跨目标核对同名环境」使用清单摘要和目标编号。
- `./devkey-grant cloud-setup --platform codex --ref "$(cat REVISION)" < route.json` 生成 Linux 安装计划。请先按 GRANT.md 核对公开路由与安装位置，不要在镜像中存放密钥。已有登记时请按 GRANT.md 的「重建后核实原客户端」使用独立保存的指纹，避免重复登记。check 只核对本机，probe 可在本站启用登记查询时联网检查登记与网关，不发起授权。
- 在运行 Codex 的主机上，按 GRANT.md 的「生成并核对 Codex 云端客户端配置」使用 devkey-grant 的 codex-config 和 codex-check。它们只核对云端客户端，不授予 Mac 管理员权限。
- `./devkey-grant review-link DIR GRANT_ID --qr` 在本人终端离线显示已提交的模型列表查找码。省略 --qr 可输出专用链接。先在 iPhone 核对当前登录站点，按 GRANT.md 选择扫码或粘贴。打开链接不会批准申请。
- `./devkey-grant status DIR` 离线检查模型列表申请。按 GRANT.md 核对原编号后，wait 可继续等待并在获批后读取。不要重新提交或用于计费文本。
- 要在 Codex 单独核对固定网关，请按 GRANT.md 的「从 Codex 单独核对网关」配置 devkey_gateway。默认离线，另加 --allow-health 可查一次公开状态。
- `./devkey-grant gateway DIR` 离线核对模型列表路径。确认域名后可用 `gateway check DIR` 在线查公开标记。另行使用 `read DIR --gateway-report` 会发起新审批和模型读取，详见 GRANT.md。
- devkey-grant 用于隔离测试池的模型列表申请。请参照 GRANT.md，使用当前目录的绝对路径设置 grant 变量。先执行 `./devkey-grant inspect < profile.json` 离线核对。不要把私钥、授权或用户配置放在本目录。
- 单次计费生成使用独立的 devkey-grant inspect-text 和 request-text，部署和撤回见 REVIEWED.md。请只用非敏感的测试短句。账号服务可见原文，写入数据库前会加密，服务商可能收费。原审批会话可以在客户端领取前撤回。管理员可按 REVIEWED.md 使用 control-text 生成私有网关初始化、状态、单笔封禁、暂停和按版本恢复的 SQL。旧网关升级用 control-upgrade，状态检查用 check-control，清理核对用 cleanup-query 和 check-cleanup。
- devkey-stream 用于独立计费网关，步骤见 STREAM.md。请先用 inspect 核对目标，无需签发或使用真实票据。只有另获授权的 send-approved 才能发送请求。此工具不包含签发服务、密钥或默认账号。
- 迁移已有 ShipKey 站点时，可用 devkey-review shipkey-rules 离线验签并核对两版发布规则。参阅 REVIEW.md 的「离线核对 ShipKey 发布权限」。退出码 2 提示当前有账号级写权限，不会部署。
- 首次部署账号站点，按 REVIEW.md 的「一次准备独立账号站点」执行 devkey-review prepare-accounts 和 check-accounts。先核实同版预览包，选择新的私有目录。升级时可用 revise-accounts 生成新的站点计划并指定注册策略。这三条命令不会联网或修改云端。
- 升级账号站点前，按 REVIEW.md 的「离线对比两个账号服务版本」运行 devkey-review compare-accounts。核对 Worker、配置模板和数据库迁移差异。命令不连接 Cloudflare。
- devkey-review 用于手机批准后导出指定的账号包副本，见 REVIEW.md。同一发布公钥的多个站点可以用 inbox 生成离线待审清单，逐笔核对和签名。选用 GitHub Actions 身份验证时请按 OIDC.md 另建目录。模板 devkey-export.yml.example 默认未启用。export-oidc 和 stage-worker 会在批准后临时监听本机回环端口。只有按 OIDC.md 新建 init-stage 规则、由手机专门批准并提供签发权限的 stage-worker 可以申请临时令牌，写入一个隔离的 Cloudflare Worker 候选版本。停机、升级或卸载前请运行 stage-pending 查未决项。按 OIDC.md 用 stage-audit 只读比对，人工核对后用 stage-revoke 撤销指定临时令牌，再查 stage-status。请勿把令牌值当作 ID。
- 各工具的使用说明保留源码版相对链接。可在完整包 source 目录查看对应文档，或按 REVISION 打开 https://github.com/ZhichengHuang/DevKey 中同一提交。委托第三方管理网关时请另行核实其数据及费用政策。

升级前先结束正在处理的请求，核对新归档和版本，在独立目录测试新工具。卸载前按 OIDC.md 退役回调及专用工作流，保管审批记录，先核实隧道登录项已经移除，再删除工具目录中的十一个程序。已登记设备、远端授权及独立存放的密钥仍须按 GRANT.md 和网关说明撤销、退役及保管。


## 在锁屏期间检查 Xcode 工程编译

仅在已登录、保持唤醒的 Mac 上用普通构建账户运行。先核对共享 Scheme 的目标、构建脚本、插件与依赖。工程代码仍能访问当前账户的资源并运行任意命令。只对可信工程执行。

```sh
./devkey-xcode-check mac "$HOME/Projects/My App/My App.xcodeproj" "My App"
./devkey-xcode-check iphone "$HOME/Projects/Phone/Phone.xcworkspace" "Phone"
```

工具使用系统选定的 Xcode，固定 Debug、arm64、通用目标和 CODE_SIGNING_ALLOWED=NO。默认请求 build。若需同时编译测试目标，在 Scheme 之后追加 `--build-tests`，工具会请求 build-for-testing 并确认清单列出至少一个启用的测试目标。两种模式都不请求运行测试、签名、归档、上传或安装。每次新建并清理私有 DerivedData。工程仍可能自行写入其他目录或触发交互。首次请在机器旁准备依赖并实际核实。

退出码 0 表示构建成功，未验证签名或 UI。1 表示输入或运行条件无效，2 表示构建失败，3 表示超过 30 分钟，4 表示运行或清理异常，5 表示无法从生成的清单确认测试目标。超时后检查是否仍有后台任务。遇到异常请停止，不要自动签名或重试。本人可在私有终端添加末尾选项 `--show-log` 查看敏感构建输出。环境限制和真机检查见完整包 source/docs/apple.md 的「检查其他 Xcode 工程」。

## 为已审核的工程签名归档

`./devkey-xcode-archive --help` 仅显示说明。实际启动即同意执行工程脚本和一次 Release 签名归档。请先确认 Xcode 已能用指定身份归档，并在独占的可信构建环境中操作。以下用现有私有输出目录和全新归档名，替换为自己的真实配置。

```sh
export DEVKEY_SIGNING_KEYCHAIN="$HOME/Library/Keychains/DevKeyBuild.keychain-db"
export DEVKEY_MAC_IDENTITY="Developer ID Application: Example (TEAM000001)"
./devkey-xcode-archive mac "$HOME/Projects/My App/My App.xcodeproj" "My App" \
  com.example.myapp "$HOME/DevKeyArchives/Mac-001.xcarchive" --wait-desktop
```

若签名身份在构建账户的默认文件中，先在专用终端运行 `unset DEVKEY_SIGNING_KEYCHAIN`，保留相应的身份变量。用 `./devkey-signing-check diagnose mac --default-file` 只读核实。确定要签名时，将以上归档命令的最后一项改成 `--wait-default-desktop`，使用全新的输出路径。检测到默认文件切换会停止。无需改系统设置，不能与独立文件选项同用。

iPhone 项目用 iphone 和 DEVKEY_IOS_IDENTITY。最多等 120 秒，请回到原桌面完成认证并解锁文件，保持连接直到验签结束。工具会检查主应用的 Bundle ID、平台和证书指纹，不替 Xcode 指定私钥来源。重锁、失败或中断请检查进程和输出，已执行的签名不能撤销。不要自动重试。详见完整包 source/docs/apple.md 的「解锁后归档其他 Xcode 工程」。

## 为已有脚本逐步核对桌面

核对同目录的 devkey-ui-steps、devkey-lock-check 和 devkey_steps.py 后，先在本人确认的原桌面执行两个空步骤。

```sh
python3 -I -c 'import runpy; runpy.run_path("devkey_steps.py")["run_steps"]([lambda: True, lambda: True])'
```

工具只传递步骤编号与状态，动作仍由测试脚本执行。每步应短于一秒，明确成功才返回 True。动作已发出时不能撤销。默认在锁屏时结束。只在已核实下文专用双机连接时使用 pair=True。仅本人独占可信终端时可用 review=True 人工核实后继续。请勿允许 Agent 代答或重开失败任务。接入真实输入前按完整包 source/integrations/ui-checkpoints/README.md 的「让已有测试脚本逐步检查桌面」操作。

需要在终端断开后核对进度时，给 run_steps 加 `report=`，指向本人私有目录（0700）下未使用过的绝对路径。按[进度示例](https://github.com/ZhichengHuang/DevKey/blob/main/integrations/ui-checkpoints/README.md#解锁后查脚本停在哪一步)先测试空步骤。记录只留在运行脚本的 Mac 上。after 表示动作已返回成功，pending 表示结果未知。均不可自动重做。

## 检查测试中断

在实际运行测试的 Mac 上，以任务用户运行。下面三个命令可供脚本使用，不需要管理员权限。

- `./devkey-lock-check screen-status` 只报告 screen、uiTested=false 和 resumeAllowed=false。无需读取钥匙串。
- `./devkey-lock-check status` 输出一行 JSON。screen 为 locked、noLockSignal 或 unknown。defaultFileKeychain 为 locked、unlocked 或 unknown。状态查询不会读取条目或请求签名，退出码 0 只表示报告已生成。
- `./devkey-lock-check wait-clear 300` 用于已经因锁屏暂停的 UI 测试。初始状态必须明确锁屏。指定 10 至 600 秒的时限。原会话连续至少 2 秒未报告锁屏时返回 0，报告 lockSignalCleared。读取失败、切换会话、长时间中断或超时时保持测试暂停并人工核对。

三条命令都无法证明 UI 可用或签名会成功。先核对原窗口和任务进度，工具不会自动解锁或重放输入。详见同一提交的预览包 source/docs/remote-desktop.md。

### 让 Codex 等候解锁

只需观察 UI 测试时，把下方 args 换为 `["mcp", "--screen-only"]`。这时只有 get_screen_status 和 wait_for_lock_clear，无法调用 get_desktop_status 或 get_signing_keychain_status。两台 Mac 的独立配置与中断恢复见 source/docs/remote-desktop.md 的「跨 Mac 测试只查锁屏」。

在实际运行测试的 Mac 上将以下表合并到 Codex 用户配置，替换绝对路径后重启 Codex。此功能默认关闭，启用后 Codex 可见上述两项状态。

```toml
[mcp_servers.devkey_desktop]
command = "/Users/you/Tools/DevKey/devkey-lock-check"
args = ["mcp"]
tool_timeout_sec = 315
```

先暂停自动输入和录制。用 get_desktop_status 传空对象检查本机。仅在 locked 时，在同一连接用 wait_for_lock_clear 传 `{"seconds":120}`，支持 10 至 300 秒。由本人通过屏幕共享解锁。超时、取消或会话变化时保持暂停，解锁后先人工核对原窗口。工具不负责停止其他进程或恢复输入。

### 在 UI 测试的每一步前后检查

保留同一目录的 devkey-lock-check 与 devkey-ui-rehearse。运行 `./devkey-ui-rehearse local`，仅在本机等待 20 个空步骤。首次演练保持桌面可见。再次演练时看到 completed 后由本人锁屏至少 5 秒并正常登录，核对演练已停止。退出码 2 表示未通过检查。completed 只计入已完成事后核对的步骤。演练不操作应用、不解锁，也不会阻止其他进程输入。

双机模式 pair 需要预先核对本人管理的受限 SSH 别名 devkey-ui-b 和 B 上固定的 `/Users/tester/Tools/DevKey/devkey-lock-check mcp --screen-watch` 命令。先看完整预览包的 source/integrations/ui-checkpoints/README.md。未配置请继续在两端各自使用 local。

需要从锁屏前开始观察时，先暂停自动化，运行 `./devkey-ui-rehearse cycle-local`。双机连接已核实时可选 cycle-pair，只在 B 锁屏。看到 waitingForLock 后再由本人锁屏，从手机连接原桌面、认证、断开。核对最后一行和原窗口，不能自动继续。详见[从锁屏前演练到断开远控](https://github.com/ZhichengHuang/DevKey/blob/main/docs/remote-desktop.md#从锁屏前演练到断开远控)。

### 让 Codex 一次等候两台 Mac

Codex 可另选 mcp-return-local 或 mcp-return-pair。暂停输入、录制与截图后，仅调用一次 observe_ui_return，在等候本人解锁后沿用同一组连接复查 5 秒。复查时再锁屏就停止。按 [等候解锁后沿用原连接复查](https://github.com/ZhichengHuang/DevKey/blob/main/docs/remote-desktop.md#等候解锁后沿用原连接复查)核对历史和结果，始终由本人核实原桌面。

若想保留一份 devkey_ui 配置，按需选择等候或复查，用 mcp-review-local 或 mcp-review-pair。每条连接共用一次检查，失败或取消也不会重置。双机等候返回 noInitialLock 时，若 initial 中某端为 previouslyLocked，表示准备期间该端曾报告锁屏。保持暂停。详见[固定配置下选择等候或复查](../../docs/remote-desktop.md#固定配置下选择等候或复查)。

在已暂停自动输入与录制后，可选用 devkey-ui-rehearse 的 mcp-wait-pair。需要前述受限连接。将 ~/.codex/config.toml 中独立的 [mcp_servers.devkey_ui] 配置为该程序的绝对路径，args 为 `["mcp-wait-pair"]`，tool_timeout_sec 为 135。只查本机使用 `["mcp-wait-local"]`，不连接 SSH。

重开 Codex。双机用 `{"scope":"pair"}`，单机用 `{"scope":"local"}` 调用 wait_for_ui_review。每条连接一次。reviewRequired 表示等候期间连续至少两秒未见锁屏信号，无法判断系统认证是否完成。其他结果或无结果均保持暂停。本人需独立核实原窗口和最后一次操作。完整配置及停用步骤见预览包 source/docs/remote-desktop.md。

新版 `wait_for_ui_review` 在取得完整初始锁屏记录后，按端返回 `lockObserved` 和 `relockObserved`。local 是运行 Codex 的 Mac，second 是第二台，单机时为 null。后一项为 true 表示同一端先报告过锁屏，至少一个完整观察间隔未见锁屏，然后再报告锁屏，包含间隔内的短暂锁屏。A 解锁后 B 第一次锁屏不算任何一端重锁。连续锁定、只看到一次锁屏解除或采样遗漏也可能得到 false。旧版或没有完整初始锁屏记录时可能缺少此项。

使用本版的 `wait-pair`、`wait-local` 或 Codex 等候时，检查最后一条结果中的 `relockObserved`。一台 Mac 还在连接时，已连上的另一台可以报告多次变化。历史按每台机器的实际采样计算，只纳入两端都已完成的轮次。若有中断，先检查连接并保持暂停。更新严格解析 JSON 的调用方，使其接受最后一行新增的 `initial`、`lockObserved` 和 `relockObserved`。

报告人工复核前，工具重新检查两端的观察进程和各自最后一次读数。任一进程已退出、请求耗时达到两秒或读数已满 500 毫秒时，保持暂停。SSH 观察进程仍在运行也无法证明屏幕共享窗口可以操作。

### 等待期间锁屏即取消

在工具目录运行 `./devkey-ui-rehearse guard-local`。已核实上面的专用连接时，可在 A 运行 `./devkey-ui-rehearse guard-pair`。首次保持桌面可见，预期十秒空等待后输出 guardComplete。再运行一次，看到 guardStarted 时在任一端锁屏，预期 lockObserved、阶段 during、退出码 2。失联或中断返回 3。出错或没有结束记录时不能重放。此命令只演练本次等待，无法停止外部进程。Rust 项目接入 Run::step_monitored 的条件见 source/integrations/ui-checkpoints/README.md。

需要在取消后继续观察时，改用 `./devkey-ui-rehearse guard-review-local` 或已配置的 `./devkey-ui-rehearse guard-review-pair`。遇到有效锁屏后，原观察连接会保留到人工复核提示或异常退出。等待与复核共用 120 秒。reviewRequired 仍返回 2，不能恢复测试。原桌面和先前操作效果由本人核实。

### 在步骤中保留两端观察连接

运行 `./devkey-ui-rehearse step-local`，或在已按上文核对专用连接后用 `./devkey-ui-rehearse step-pair`。每个动作只等待一秒。先在桌面可用时启动，见到 stepConfirmed 后手动锁屏。lockObserved 表示须立即暂停外部自动化。phase 为 before 时本步未开始，为 after 时动作已返回成功且效果待查。step 是本次序号，completed 只包含已确认的步骤，不可用于自动重放。

保留进程，在原会话由本人解锁。两端原观察连接连续两秒未见锁屏后报告 reviewRequired，退出码为 2。核对共享窗口、焦点和动作实际结果。首次检查失败、会话变化、采样断开或其他检查失败返回 3，等候超出 120 秒返回 4。只有正常完成 20 个空步骤才返回 0。缺失记录或异常退出均需保持暂停。完整说明和 Rust 接口见 source/integrations/ui-checkpoints/README.md。

### 核对上一步后开启新一轮

若需要在本人核对效果和输入确认期间继续观察，用 `./devkey-ui-rehearse restart-live-local`。已核实受限双机连接时可用 `restart-live-pair`。沿用原连接，等候解锁、本人确认和末尾至少 5 秒的复查共用 120 秒。出现确认提示后任一端再锁屏就停止。只演练空步骤，不会解锁 Mac 或控制窗口。

在本人操作的交互终端运行 `./devkey-ui-rehearse restart-local`。已核实上面的专用连接时可在 A 使用 `./devkey-ui-rehearse restart-pair`。演练只做三个空等待。手动锁屏，看到暂停后由本人恢复原会话。核对窗口、焦点和动作效果后，结束远程控制，在本机按提示输入整行。START 表示本步未执行，DONE 表示本人已确认本步效果，新一轮从下一步开始。不要提交密码或让 Agent 代填。无法确认时按回车结束。

新一轮重新建立原范围的连接并复查至少 5 秒。人工核对、连接和复查共用 120 秒。输入不符、任一端重锁或失联会停止。成功仅表示完成空步骤。真实 Rust 测试请参阅同版源码 integrations/ui-checkpoints/README.md 的「人工核对后从原计划继续」。

### 连续观察到本人复核

在启动测试前用 `./devkey-ui-rehearse follow-local`。已核实双机专用连接时，在 A 用 `./devkey-ui-rehearse follow-pair`。异步逐行读取，收到 lockObserved 立即由测试端停止输入、截屏和录制。保留同一进程，按 observing 核对原两端变化。本人认证后连续两秒未见锁屏才提示 reviewRequired。任何结果都不允许自动恢复。连接中断、记录缺失或超时须保持暂停。观察和等候共用 120 秒。详细协议见预览包 source/integrations/ui-checkpoints/README.md。

### 提前观察本机或双机

在 A 用 `./devkey-ui-rehearse watch-local` 观察本机，或在核对上述专用连接后用 `./devkey-ui-rehearse watch-pair` 同时观察 A、B。程序用标准输出逐行发送 JSON，最长 120 秒。watching 表示两次查询间仍有采样。lockObserved 指出 local 或 second 见过锁屏。测试端要自行读取并在锁屏、超时、读数失效、记录缺失或进程退出时停掉输入和录制。观察结束总是非零退出，不自动恢复。协议、时限和双机验收步骤见整包 source/integrations/ui-checkpoints/README.md。

### 机主已解锁并断开远程控制

保持自动输入、截图和录制暂停。新建一次短观察，使用 `./devkey-ui-rehearse recheck-local`，双机按前面的专用连接配置使用 `./devkey-ui-rehearse recheck-pair`。两端就绪后连续观察至少五秒。报告 check 为 afterReturn，退出码 0 只提示本人核对原桌面、焦点和上一步效果。退出码 2 表示观察到锁屏或短暂重锁，检查 side 和 reason。其他错误或中断均需保持暂停。

选择 Codex 复查时，devkey_ui 的参数使用 mcp-recheck-local 或 mcp-recheck-pair。重启后仅开放 recheck_ui_after_return，分别接受 {"scope":"local"} 或 {"scope":"pair"}，每条连接一次。不会补查之前的空档、继续原任务或重放操作。

### 测试已暂停时等候机主解锁

先暂停操作、截图和录制。仅观察本机可运行 `./devkey-ui-rehearse wait-local`。已核对上面的双机连接时，可在 A 运行 `./devkey-ui-rehearse wait-pair`。两台共用 120 秒期限。先连上的机器会持续复查，首组有效读数中至少一台仍需明确锁屏。任一端读数已过期时结束本轮。机主须在原桌面完成认证，命令不提供解锁或输入功能。

- 输出每行一份 JSON。local 为 A，second 为 B，单机时 second 为 null。locked 表示当前锁屏，previouslyLocked 表示最近一次观察期间曾锁屏。任一端报告这两种状态都会重置稳定计时。
- 两端持续至少两秒 noLockSignal 后返回 reviewRequired，退出码 0。先由本人核实原桌面、窗口、焦点和上一步结果。不要自动继续测试或重放操作。此结果不能证明用户已登录、共享窗口可用或钥匙串已解锁。
- 退出码 1 表示启动或用法错误，2 表示没有初始锁屏，3 表示观察或连接中断，4 表示等待超时。双机时任一端失败都结束本轮，保持测试暂停。详见整包 source/integrations/ui-checkpoints/README.md。

### 跨 Mac 等待时观察本机锁屏

为选定连接将 args 改为 `["mcp", "--screen-watch"]`，重启连接。首次稳定调用 get_screen_status 后，本机最多观察 5 分钟。下一次稳定查询返回上一段记录并重新计时。两台 Mac 要各自配置、分别读取。此模式增加 wait_for_screen_interruption，不读取钥匙串。

- interval 为 firstCheck 表示没有前一段记录。sampled 表示按间隔采样，可能漏掉短暂变化。expired 表示观察已到期。interrupted 表示观察中断，切换用户或会话丢失后请核实原桌面并重连。
- 若 lockObserved 为 true，本段曾看到锁屏信号，即使 screen 已是 noLockSignal 也需查明哪台机器中断。仅当前 screen 为 locked 时才可在该连接等待解锁。
- 当前为 noLockSignal 时，在同一连接用 wait_for_screen_interruption 传 `{"seconds":120}` 等待一次锁屏或观察中断。不会延长五分钟时限。其他测试脚本可独立运行 `./devkey-lock-check watch-screen 120`，逐行处理 JSON。退出码 2 表示观察到锁屏，3 表示观察中断或达到五分钟上限，4 表示等待到期，1 表示错误。任何结束情况都需测试端暂停。
- 等待结束后分别读两端。任何结果都不自动恢复输入。停止时断开连接，改回 --screen-only 后重新启动。完整配置与验收见 source/docs/remote-desktop.md。

### 打包时观察默认文件钥匙串

如果打包工具没有指定独立的钥匙串，可先做一次只读观察。在实际构建的 Apple Silicon Mac 上，用同一普通账号和启动环境另开一个终端。先启动观察，再用原来的方式打包。

```sh
./devkey-lock-check watch-default 300
```

每行是一个 JSON 事件。看 `lastSample.screen` 和 `lastSample.defaultFileKeychain`。例如桌面已经 `locked` 而文件仍为 `unlocked`，说明该次读数只看到了桌面锁定。若出现 `keychainLocked`，表明读到了文件锁定。对照打包失败时间和 `firstScreenLockMs` 检查先后顺序，后者是观察开始至首次采到屏幕锁定的毫秒数，空值表示没采到。状态可能在两次检查之间改变。

若已中断，请先暂停打包、自动输入和录制。在原构建用户下运行下面的命令，由本人通过屏幕共享完成 Mac 认证，必要时在「钥匙串访问」中核实并手动解锁该文件。

```sh
./devkey-lock-check wait-default-review 300
```

| 最后事件 | 退出码 | 下一步 |
| --- | --- | --- |
| `keychainLocked` | 2 | 观察到启动时选中的默认文件锁定。核实实际签名身份存放位置 |
| `reviewRequired` | 0 | 同一控制台连续至少两秒未见锁屏，且同一默认文件报告已解锁。本人核对原窗口、之前的执行结果和签名提示 |
| `interrupted` | 3 | 无法继续确认文件、默认选择、控制台或时间。保持暂停 |
| `timeout` | 4 | 观察时限内未见目标事件。保持暂停 |

两条命令接受 10 至 600 秒。后者可以在已经解锁时使用，`keychainLockObserved` 只表示本轮是否曾采到锁定。观察模式在启动时缺少控制台的情况下仍可观察文件，屏幕显示 `unknown`。复核模式要求原控制台全程可确认。每次新命令或新连接独立绑定当时的默认文件，跨命令请本人核实设置没有改变。

工具由系统查询当前用户的默认文件，要求是本人所有的私有普通文件。在每次读数前后核对默认选择与文件身份。无法确认时停止，不建议为此更改权限。工具忽略 `DEVKEY_SIGNING_KEYCHAIN`，不列出条目，不读密码，不更改设置。默认文件未必包含打包所需私钥。全部结果都保留 `resumeAllowed=false` 和 `signingTested=false`。独立签名文件请用 `watch-signing` 或 `wait-signing-review`。

#### 在本地 Codex 使用

按需将下面的服务器分别添加到 Codex 配置中，替换为已核对的绝对路径。每条连接只允许调用一次，常规参数如 `{"seconds":120}`，范围 10 至 300 秒。默认文件复核工具还可[延长观察](#断开远控时复查桌面和钥匙串)。连接在服务器启动时绑定默认文件。中断或超时后先手动排查。

```toml
[mcp_servers.devkey_default_watch]
command = "/Users/you/Tools/DevKey/devkey-lock-check"
args = ["mcp", "--default-watch"]
tool_timeout_sec = 315

[mcp_servers.devkey_default_review]
command = "/Users/you/Tools/DevKey/devkey-lock-check"
args = ["mcp", "--default-review"]
tool_timeout_sec = 315
```

> 在我打包时，只调用一次 devkey_default_watch 的 watch_default_keychain，观察 120 秒。分别报告默认文件和桌面的读数，不执行签名或重试。

> 我已经暂停操作。只调用一次 devkey_default_review 的 wait_for_default_review，等候 120 秒。报告是否需要人工复核，不自动恢复操作。

### 连续观察一次锁屏和返回

如果想知道「手机远程解锁后，构建还会不会卡在钥匙串」，先在实际打包账户做一次演练。暂停自动输入、截图和录屏，在本人能接触到设备时操作。全程使用一个进程，绑定同一控制台会话和同一个文件。两次独立运行的观察与复核命令不能证明中间一直是同一会话。

在 Mac 尚未锁屏且目标文件已解锁时，按实际签名位置选一条。默认文件不一定存放签名身份。第二条要求预先设置 DEVKEY_SIGNING_KEYCHAIN 为本人私有的独立文件绝对路径。不要传密码。

```sh
./devkey-lock-check observe-default-cycle 300
# 或
./devkey-lock-check observe-signing-cycle 300
```

1. 终端出现 `waitingForLock` 后，按 Control + Command + Q 锁屏，保持数秒。再从 iPhone 或另一台 Mac 连回原桌面，亲自完成系统认证。工具不会发通知或启动远程连接。
2. 如果桌面已恢复而文件仍锁定，在「钥匙串访问」中核对目标文件并自行解锁。终端仅在采到变化时更新。以最后一行的 event 为准。
3. `reviewRequired`（退出 0）要求采到明确锁屏，随后同一会话连续至少两秒未见锁屏且原文件报告已解锁。请人工核对用户、签名提示、实际产物与上一步结果。工具不读取条目、不测试私钥、不重试打包，始终返回 `resumeAllowed: false`。
4. `baselineRequired` 或 `interrupted`（退出 3）表示初始条件不符、会话或文件无法确认、读数中断等。未观察到锁屏、未返回或未稳定就到期时可能收到 `timeout`（退出 4）。保持暂停并核对现场，不要把 lastSample 当作实时状态。

| 报告字段 | 读法 |
| --- | --- |
| firstScreenLockMs | 从开始到首次明确采到锁屏的毫秒数。空值表示未采到 |
| keychainLockedWithScreen | 是否有一次明确的锁屏读数与文件锁定同时出现。不能据此认定因果关系 |
| keychainAtFirstReturn | 首次锁屏之后，第一次前后均未见锁屏时的文件读数。locked 表示那一刻文件仍锁着，unlocked 表示已解锁，空值表示未取得该读数 |
| screenRelocked | 首次返回后是否再次观察到锁屏。初始稳定期重锁会重新计时，进入可选复查后重锁直接停止。均保留第一次返回的文件读数 |

终端总时限 10 至 600 秒。约每半秒采样，可能遗漏短暂变化。已经锁屏时请使用原有的 wait-default-review 或 wait-signing-review，无法补采锁屏前的状态。

也可按需选择下列一个只读服务加入本机 Codex 配置。换成可信工具的绝对路径，独立文件模式需在启动 Codex 前设置环境变量。每条连接仅调用一次，参数如 `{"seconds":120}`，范围 10 至 300 秒。调用开始时应尚未锁屏。MCP 只返回最终报告，不推送中间变化。第一次演练建议先用终端。

```toml
[mcp_servers.devkey_default_cycle]
command = "/Users/you/Tools/DevKey/devkey-lock-check"
args = ["mcp", "--default-cycle"]
tool_timeout_sec = 315

[mcp_servers.devkey_signing_cycle]
command = "/Users/you/Tools/DevKey/devkey-lock-check"
args = ["mcp", "--signing-cycle"]
env_vars = ["DEVKEY_SIGNING_KEYCHAIN"]
tool_timeout_sec = 315
```

默认文件用 `observe_default_lock_cycle`，独立文件用 `observe_signing_lock_cycle`。例如给 Codex 的指令可以写成

> 暂停自动操作。只调用一次 observe_default_lock_cycle，观察 120 秒，告诉我第一次回到桌面时默认文件是否仍锁定，期间有没有重锁。不要签名、输入密码、截图或重试。

### 断开远控时复查桌面和钥匙串

如果通过 iPhone 解锁后打包又卡住，可以加 `--recheck`。在实际构建用户的原会话中运行。暂停自动输入、录屏和构建重试。按实际签名位置和开始观察的时机选一条。

| 开始时机 | 默认文件 | 独立签名文件 |
| --- | --- | --- |
| 已经锁屏或刚恢复桌面 | `./devkey-lock-check wait-default-review 120 --recheck` | `./devkey-lock-check wait-signing-review 120 --recheck` |
| 锁屏前开始演练 | `./devkey-lock-check observe-default-cycle 120 --recheck` | `./devkey-lock-check observe-signing-cycle 120 --recheck` |

独立文件要求事先设置 `DEVKEY_SIGNING_KEYCHAIN`。命令行总时限为 20 至 600 秒，覆盖等候和复查。本人完成 Mac 认证，必要时单独解锁钥匙串。桌面连续两秒未见锁屏且原文件报告已解锁后，终端显示 `rechecking`。此时可断开手机远控。程序在同一会话、同一文件上再采样至少 15 秒。

**计时从进入复查开始。** 工具无法知道手机何时断开。如果要覆盖断开后的完整 15 秒，请在断开后启动上述等候命令。通过另一台 Mac 远程操作时，必须在实际运行打包的那台 Mac 上检查。采样之间可能漏掉短暂变化。

- `recheckStartedMs` 是从命令开始到复查启动的毫秒数，空值表示尚未进入复查。`recheckSeconds` 是预定复查时长。
- `recheckFailed`（退出 2）表示复查期间观察到重锁。查看 `lastSample.screen` 和 `lastSample.signingKeychain` 或 `lastSample.defaultFileKeychain`。哪项为 `locked` 就先核对哪项，两项可能同时锁定。此时程序立即停止。
- `interrupted` 或 `baselineRequired`（退出 3）、`timeout`（退出 4）都要保持暂停。会话变化或采样中断后不能根据历史读数继续操作。
- `reviewRequired`（退出 0）仅提示本人复核。确认原窗口、上一步结果和签名私钥访问。工具不会签名或恢复任务，`resumeAllowed` 始终为 false。

本地 Codex 使用相应的 `wait_for_default_review`、`wait_for_signing_review`、`observe_default_lock_cycle` 或 `observe_signing_lock_cycle`，参数可传 `{"seconds":120,"recheck":true}`，总时限为 20 至 300 秒。每条连接仍只有一次有效调用，MCP 只返回最终报告。省略 `recheck` 沿用两秒稳定检查。单独监听文件上锁的工具不接受此选项。

> 我已暂停打包。只调用一次 wait_for_signing_review，传入 `{"seconds":120,"recheck":true}`。报告是否开始复查、最终事件、屏幕和钥匙串各自的读数。不要输入密码、截图、签名或重试。

### 其他项目打包前检查

在 Apple Silicon Mac 上使用已核对的 devkey-lock-check，无需编译 DevKey 源码。把下面的检查放在自己的构建脚本中，按实际安装位置和独立钥匙串路径调整。紧邻签名步骤执行可缩短检查后再次锁定的时间窗口。

```sh
export DEVKEY_SIGNING_KEYCHAIN="$HOME/Library/Keychains/DevKeyBuild.keychain-db"
"$HOME/Tools/DevKey/devkey-lock-check" signing-status || exit 1
# 从这里继续项目已有的签名步骤
```

只有指定文件报告 unlocked 时命令才返回 0。locked、notSelected、invalid 或 unavailable 返回 2。其他错误同样应停止。可在「钥匙串访问」中由构建用户手动核对并解锁，再重新检查。这个环境变量仅供 DevKey 选择文件，不会替 Xcode 或第三方脚本选择签名身份。确保项目实际使用同一个文件，私钥仍可能要求单独确认。若使用普通系统搜索列表，请勿添加这个需要指定文件的步骤。

**可选的 Codex 接入**。将下表合并到用户配置。已有 devkey_desktop 表时更新原表，不要重复添加。用同一终端设置上述环境变量并启动新的 Codex 进程。桌面应用从其他环境启动时可能看不到变量。直接运行 `mcp` 保留原来的两个桌面工具，即使已设置环境变量也不会额外提供此查询。

```toml
[mcp_servers.devkey_desktop]
command = "/Users/you/Tools/DevKey/devkey-lock-check"
args = ["mcp", "--signing-keychain"]
env_vars = ["DEVKEY_SIGNING_KEYCHAIN"]
tool_timeout_sec = 315
```

用 get_signing_keychain_status 传空对象检查，只返回 signingKeychain 与 signingTested=false。服务启动时绑定文件，不接受工具参数指定或替换路径。观察到文件被更换、路径改指别处或文件权限不再安全时，该连接持续报告 invalid。人工核对后重启连接。关闭功能时改回 `args = ["mcp"]`，移除对应的 env_vars 配置并重启 Codex。报告可能保留在会话记录中，工具不会列出证书、密钥、路径或用户标识。

### 检查签名钥匙串的自动锁定设置

如果离开一段时间后才出现签名提示，先在实际构建账户中确认项目确实使用这份独立文件。本人解锁文件后，在工具目录运行以下命令。路径仅为示例，请使用已有的私有文件。

```sh
export DEVKEY_SIGNING_KEYCHAIN="$HOME/Library/Keychains/DevKeyBuild.keychain-db"
./devkey-lock-check signing-policy
```

示例输出

```json
{"signingKeychain":"unlocked","policyChecked":true,"lockOnSleep":true,"idleLockEnabled":true,"idleLockSeconds":900,"signingTested":false,"resumeAllowed":false}
```

- **lockOnSleep** 指 Mac 进入睡眠时锁定该文件。单独按 Control + Command + Q 锁屏不能验证睡眠策略。
- **idleLockEnabled** 指是否启用超时锁定。启用时 idleLockSeconds 是配置的秒数，示例中为 15 分钟，无法推算还剩多久。关闭时秒数为 null。
- **policyChecked** 为 false 时，以上三项都是 null，不能按已关闭处理。若 signingKeychain 为 locked，请本人在原构建会话核对钥匙串。若为 unlocked，可能是系统不支持读取设置。文件身份或权限变化后需要重新核对并重启工具。

只有读到设置才返回 0。无法确认返回 2，参数或平台不符返回 1。命令不会读取默认钥匙串、签名身份或密码，不改变锁定设置，也不授权签名或重试。先记录设置，再用 observe-signing 观察保持唤醒时的手动锁屏，分别核对中断时间、文件状态和实际构建日志。若文件始终解锁，另查身份是否可见、私钥访问是否需要本人交互。单次设置快照无法证明中断原因。

需要 Codex 代查时，使用独立的本地标准输入输出服务。用配置好 DEVKEY_SIGNING_KEYCHAIN 的终端启动 Codex，按安装位置替换绝对路径。此模式只开放一个工具，不会提供桌面、等待或签名操作。已有桌面观察服务可以保留。

```toml
[mcp_servers.devkey_signing_policy]
command = "/Users/you/Tools/DevKey/devkey-lock-check"
args = ["mcp", "--signing-policy"]
env_vars = ["DEVKEY_SIGNING_KEYCHAIN"]
```

> 只调用一次 devkey_signing_policy 的 get_signing_keychain_policy，参数为空对象。报告文件是否锁定、睡眠时是否锁定和超时秒数。不确定的项目标为未知，不改变设置，不解锁，不自动重试打包。

### 打包时观察签名钥匙串

适用于签名前检查正常，离开电脑后打包才卡住的情况。在**运行打包的 Mac** 上用同一普通用户打开第二个私人终端。先确认项目实际使用指定的独立文件，按前文设置 DEVKEY_SIGNING_KEYCHAIN，勿传密码。保持机器唤醒，执行以下命令。

```sh
./devkey-lock-check watch-signing 300
```

看到 `watching` 后，在原终端按原流程打包。无需特意锁屏。工具每约半秒只读检查所选文件和本机锁屏信号，观察 10 至 600 秒。每行是一个 JSON 对象。出现 `screenChanged` 时先暂停 UI 自动输入、截图与录屏。桌面锁屏不会结束对签名文件的观察。命令不控制构建，按 Control+C 只停止观察。

例如，下面的最后一行表示先在第 12 秒采到锁屏信号，第 42 秒采到文件锁定。请与构建日志中的时间和首个错误对照，两个读数的先后不能证明因果关系。

```json
{"event":"keychainLocked","firstScreenLockMs":12000,"lastSample":{"elapsedMs":42000,"screen":"locked","signingKeychain":"locked"},"signingTested":false,"uiTested":false,"resumeAllowed":false}
```

| 最终事件 | 退出码 | 如何处理 |
| --- | --- | --- |
| keychainLocked | 2 | 包括启动时就锁定的情况。由本人在原构建账户检查文件和自动锁定设置，桌面解锁后仍要复核文件 |
| interrupted | 3 | 检查文件是否已选择、被替换、权限不合规，或原控制台、采样时钟是否中断。上次读数不能代表当前状态 |
| timeout | 4 | 到期，期间未采到文件锁定。若签名仍卡住，检查私钥交互、证书和打包用户 |
| 没有完整的最终事件 | 其他 | 不使用部分结果判断能否继续。检查命令参数、平台、输出管道或取消情况 |

时间从观察开始计算，单位为毫秒。firstScreenLockMs 为 null 只表示没有稳定采到锁屏。lastSample 为最近一次记录，可能为空。启动时没有控制台信号则全程只查文件，screen 为 unknown。读取文件前后锁屏信号不一致时也显示 unknown。已确认的控制台丢失、会话变化或采样间隔超过两秒会中断观察。两次采样之间仍可能发生变化。

**让本机 Codex 观察一次**。在受信个人配置中按实际路径加入以下服务。从已设置上述变量的环境启动 Codex。变量仅保存文件路径。需要实时逐行查看或观察超过五分钟时使用终端。

```toml
[mcp_servers.devkey_signing_watch]
command = "/Users/you/Tools/DevKey/devkey-lock-check"
args = ["mcp", "--signing-watch"]
env_vars = ["DEVKEY_SIGNING_KEYCHAIN"]
tool_timeout_sec = 315
```

在另一终端运行构建，让 Codex 调用 `watch_signing_keychain` 并传入 `{"seconds":120}`。该模式只提供这一个工具，时限为 10 至 300 秒，仅返回最终事件。每条连接只允许一次有效观察，取消后也需重新连接。工具不接受路径、身份或命令，不查询默认钥匙串或私钥，不解锁、不签名、不自动恢复任务。报告会进入 Codex 会话，需要保密时只在私人终端运行。

### 同时等候桌面和签名钥匙串

打包因锁屏暂停后，桌面可能已经恢复，但签名钥匙串仍锁着。分别等候两次也可能错过期间再次上锁的情况。如果项目确实使用独立文件钥匙串，可以让 DevKey 同时观察这两项。只在**运行打包的 Mac** 上用原构建账户操作。先暂停自动输入、截屏和重试，保持电脑唤醒。下面的路径请换成项目实际使用的文件，切勿传入密码。

```sh
export DEVKEY_SIGNING_KEYCHAIN="$HOME/Library/Keychains/DevKeyBuild.keychain-db"
./devkey-lock-check wait-signing-review 300
```

终端等待 10 至 600 秒。由本人通过屏幕共享回到原桌面并完成系统认证。需要时在「钥匙串访问」核对并解锁选定文件。工具只查询锁屏提示和该文件的锁定状态，不读取条目、查询身份、尝试签名或更改锁定策略。

| 最后一条 JSON 的 event | 退出码 | 如何处理 |
| --- | --- | --- |
| `reviewRequired` | 0 | 同一控制台未见锁屏信号且同一文件显示解锁，采样覆盖至少两秒。请本人复核窗口、签名身份、产物和上一步结果。 |
| `interrupted` | 3 | 无法确认原控制台、文件不可信、计时异常或采样中断。保持暂停，人工排查。 |
| `timeout` | 4 | 未在时限内得到稳定读数。保持暂停，不自动重新等待。 |

参数或运行环境错误时返回 1。终端先报告 `waitingForReview`，状态变化时显示 `sampleChanged`。约每半秒读一次，文件检查前后都核对原会话。任一项重新上锁或前后锁屏读数不一致时，重新累计两秒，原截止时间不变。控制台丢失、切换用户或采样间隔超过两秒会中断。没有控制台时不会退回仅等文件的模式。

`lastSample` 是历史读数。若开始时两项都没有锁定迹象，也可能收到 `reviewRequired`。用 `firstScreenLockMs` 和 `keychainLockObserved` 判断是否实际采到过锁定。系统可能不提供锁屏标志，采样间也可能发生变化。结果始终包含 `uiTested=false`、`signingTested=false`、`resumeAllowed=false`。不要用退出码串联签名、重新提交或 UI 操作。

**从本机 Codex 等候**。在受信配置中指定已核实的工具绝对路径，从设置好上述环境变量的终端启动 Codex。

```toml
[mcp_servers.devkey_signing_review]
command = "/Users/you/Tools/DevKey/devkey-lock-check"
args = ["mcp", "--signing-review"]
env_vars = ["DEVKEY_SIGNING_KEYCHAIN"]
tool_timeout_sec = 315
```

> 调用 devkey_signing_review 的 wait_for_signing_review 一次，参数为 `{"seconds":120}`。只报告最终读数和待核对事项。保持暂停，不重试打包。

每条连接只提供这一个只读工具，时限为 10 至 300 秒。文件在启动时选定，调用方不能提供路径、命令或密码。有效调用仅一次，取消后也不能复用。只返回最后一条记录，超时或中断标为错误。

### 等待独立签名钥匙串解锁

适用于构建进程已暂停、你能回到原构建账户处理的情况。若桌面锁住，可先用屏幕共享连接原桌面并亲自登录。按上文设置 DEVKEY_SIGNING_KEYCHAIN。在调用签名程序前从原构建账户执行一次以下命令。

```sh
"$HOME/Tools/DevKey/devkey-lock-check" wait-signing 300
```

在「钥匙串访问」核对并解锁指定的独立文件。只解锁桌面可能不会解锁它。此命令每隔约半秒读取文件状态，连续至少 2 秒报告解锁后返回 0。即使启动时已解锁也要经过稳定检查。等待上限为 10 至 600 秒。成功示例如下。

```json
{"signingKeychain":"unlocked","signingTested":false,"resumeAllowed":false}
```

同一个文件再次锁定会重新计算稳定时间，总期限保持不变。未指定独立文件、文件身份变化、权限不安全、无法读取、采样中断超过 2 秒或超时均返回非零。保持暂停并检查原构建会话。计时包含系统调用耗时，无法中断尚未返回的系统调用。工具不查询默认钥匙串、签名身份或桌面状态。

**让 Codex 等待一次**。仅在上文的 `mcp --signing-keychain` 模式中使用。可以向 Codex 发送以下指令。

> 用 devkey_desktop 的 get_signing_keychain_status 检查独立签名钥匙串。如果显示 locked，在同一连接调用一次 wait_for_signing_keychain，最多等我 120 秒。只报告结果，不签名、不重试打包。

等待工具只接受 `{"seconds":120}` 这样的参数，范围 10 至 300 秒。必须先在原连接查到 locked。一次有效等待会消耗该读数。取消、断线或超时后不会自动重试。本人操作期间请暂停输入、录屏和截图。工具不接收密码、不修改文件或访问控制。结果无法证明私钥可用，需另外核对构建目标、原签名是否已执行及签名身份。避免自动重放打包、支付或发布。

验收时在专用测试用户中选一份空的独立钥匙串。先手动锁定，执行 wait-signing 10 并保持锁定，应超时。再通过 Codex 查询并等候，由本人解锁该文件。确认只返回状态、等待不能复用，默认钥匙串及搜索列表没有变化。此检查不需要导入私钥。

### 检查指定签名身份

锁屏后打包失败，先在实际构建账户中核实使用的是哪一份钥匙串。若已有独立文件，且已解锁，可用工具包中的 `devkey-signing-check` 检查签名身份在该文件中是否可见。无需安装 App、配置 Team ID、连接 iPhone 或启动 Codex。

使用和打包相同的普通用户及启动环境。在私人终端或受信的构建配置中设置以下变量，不要把真实姓名、路径或证书信息写入项目或聊天。不要输入密码。只设置当前目标所需的变量。

| 变量 | 如何填写 |
| --- | --- |
| DEVKEY_SIGNING_KEYCHAIN | 构建实际选用的本机文件钥匙串绝对路径。必须由当前用户独占、可读，不接受文件链接或组和其他用户可访问的文件 |
| DEVKEY_MAC_IDENTITY | Mac 证书的完整名称，以 Developer ID Application、Apple Development 或 Apple Distribution 加英文冒号和空格开头 |
| DEVKEY_IOS_IDENTITY | iOS 证书的完整名称，以 Apple Development 或 Apple Distribution 加英文冒号和空格开头 |

在工具目录按目标运行其中一条。可以在已有签名步骤前检查返回码，非零时停止该步骤。工具不会替项目选择钥匙串、证书或修改签名设置。

```sh
./devkey-signing-check mac
./devkey-signing-check ios
```

| 结果 | 下一步 |
| --- | --- |
| signingKeychain 为 locked | 本人回到构建用户的会话，在「钥匙串访问」检查指定文件。桌面解锁后该文件仍可能锁定 |
| signingKeychain 为 notSelected、invalid 或 unavailable | 检查实际路径、文件归属和权限。未选文件时不会自动搜索其他钥匙串 |
| identity 为 invalidLabel | 核对目标和完整身份名称，不能用指纹或部分名称 |
| identity 为 missing 或 ambiguous | 在指定文件中核对有效期、同名证书和配套私钥。没有唯一匹配时不会自行选取 |
| identity 为 interactionBlocked | 系统报告此查询无法进行用户交互。暂停本轮，在原构建账户的桌面检查钥匙串权限和待确认请求。此结果不能证明有弹窗或桌面已锁定 |
| identity 为 cancelled | 系统报告身份查询已取消。停止本轮，不自动重试。由本人核对取消原因后决定是否重新预检 |
| identity 为 timedOut 或 unavailable | 查询超时或未能确定结果。检查构建进程所在的登录会话和系统提示 |
| identity 为 visible | 系统在该文件中列出一个名称完全匹配的有效身份。若仍无法打包，检查私钥访问提示、签名配置和构建账户 |

查询只识别系统工具在标准错误中返回的部分完整英文诊断和错误名。未识别的失败仍可能显示 unavailable。即使清单列出了匹配身份，明确报告交互受阻或取消也会阻止本轮签名。若查询期间文件再次锁定或被替换，优先报告文件状态，identity 为 notChecked。请勿把真实证书、系统提示或命令原始输出发到会话里。

仅 `unlocked` 与 `visible` 同时出现时返回 0。检查未通过返回 2，不支持的系统、用户或参数返回 1。跳过或丢弃查询时 identity 为 notChecked。只在指定文件报告 unlocked 时运行系统的 `security find-identity -v -p codesigning` 并附加该文件路径，限制查询为 30 秒，前后复核文件及锁定状态。输出不含名称、指纹和路径。查询不执行签名或解锁，`signingTested` 始终为 false。不能凭报告确认私钥可无交互使用、证书与描述文件匹配或应用可以发布。上述两条命令不启动 MCP，也不发起手机审批。检查结束后清除仅为本次检查临时设置的变量。

### 对比锁屏前后的私钥访问

适用于签名身份已经可见，但只在离开 Mac 后打包失败的情况。先用[身份检查](#检查指定签名身份)核对构建账户、实际使用的文件钥匙串和完整证书名称。试签要求显式设置 `DEVKEY_SIGNING_KEYCHAIN` 和 `DEVKEY_MAC_IDENTITY` 或 `DEVKEY_IOS_IDENTITY`。不会回退到默认搜索列表。没有独立指定的文件时，请先用只读检查或已有失败日志。

**试签会请求真实私钥操作。** 仅在可信、已核对的 Apple Silicon Mac 前台终端由本人运行。先暂停自动输入和录屏。请勿交给 Agent、MCP、后台任务或远程脚本执行。终端确认只防误操作，无法证明本人在场。系统可能显示私钥访问提示，核实证书和调用方，存疑时取消。不要在工具中输入密码，也不要为测试授予永久访问。

1. 在实际构建用户的终端运行 `./devkey-signing-trial mac`。按提示确认，检查 `dryRunPassed`。如需系统交互，记录这一点。若失败，先处理当前会话的问题。
2. 保持相同的用户、钥匙串和身份，运行 `./devkey-signing-trial mac --on-lock`。**看到锁屏提示后**再按 Control-Command-Q。保持 Mac 唤醒，约 35 秒后本人解锁回到原终端。测试 iPhone 签名时，两条命令均把 `mac` 改为 `ios`。
3. 对照两次结果。若第一轮刚批准过访问，系统缓存可能影响第二轮。再按真实的离开时长观察打包日志和钥匙串自动锁定策略，不要仅凭短测修改安全设置。

| 结果 | 如何处理 |
| --- | --- |
| `codesignStarted=false` | 未启动试签。检查 `issue`。例如 `keychainLocked` 表示观察到所选文件已锁定，`identityMissing` 表示找不到匹配的有效身份 |
| `stableLockObserved=true` 且 `dryRunPassed=true` | 本次在采样显示锁屏时完成了试签。若项目仍失败，核对实际构建进程、证书选择、项目签名参数、描述文件和时间戳服务 |
| `codesignFailed` | 查 `diagnostic`。`interactionBlocked` 指向交互受限。`internalComponent` 还需检查证书信任和访问条件，单凭此项无法确定锁屏是原因 |
| `lockTimeout`、`trialTimeout`、`observationLost`、`sessionLost`、`lockCleared` 或 `unexpectedLock` | 本次无有效结论。回原终端查看有无遗留提示。若已启动试签，可能已经使用了私钥，工具不会重试 |

工具先在原会话中查询一次身份。锁屏模式随后最多等 120 秒，要求连续采样到同一桌面锁屏至少 2 秒。启动试签后约 30 秒超时。会话变化、文件失效、钥匙串重锁或采样中断会停止检查。采样可能漏掉瞬时变化，部分系统也可能不给出锁屏标志。

工具只在私有临时目录对固定的非可执行文本调用一次 `/usr/bin/codesign --dryrun --timestamp=none`，正常退出时删除样本。不会保留签名、改动 App、解锁桌面或启动构建。系统仍可能检查证书信任。只有试签通过才返回 0。所测权限仅限当前调用环境，不能代表 Xcode、SSH、其他 Agent、完整 App、正式分发或公证一定成功。

### 等待解锁并核对签名身份

打包遇到独立钥匙串锁定时，可让 Codex 等你在「钥匙串访问」解锁该文件。先按上一节在实际构建账户设置文件路径和目标的完整身份名称。停下失败的签名步骤，按目标运行其中一条。

```sh
./devkey-signing-check wait mac
./devkey-signing-check wait ios
```

工具在启动时固定文件和身份。即使文件已经解锁，也会每半秒检查一次，连续两秒均为已解锁才查询一次有效签名身份。再次锁定会重新计时，等待总限时仍为 120 秒。查询另有 30 秒限时，系统调用可能延迟或弹窗。查询前后都会复核文件。采样无法排除两次读数之间的短暂变化。

| 结果 | 处理方式 |
| --- | --- |
| wait 为 stable 且 identity 为 visible | 唯一匹配，命令返回 0。本人核对构建上下文和私钥访问要求后再决定是否重试 |
| stable 且 identity 为 missing、ambiguous、interactionBlocked、cancelled、timedOut 或 unavailable | 文件满足等待条件，身份仍未确认。按上一节排查 |
| interrupted 或 timeout | 文件被替换、访问异常、采样中断超过两秒、查询结束时文件已锁定或等待超时。保持暂停并重新核实文件 |
| invalidLabel | 目标的名称配置有误，未查询身份 |

其他有效报告返回 2，平台、用户或参数错误返回 1。报告始终保留 signingTested=false 和 resumeAllowed=false。工具不会解锁桌面或钥匙串，不检查屏幕，不测试私钥签名，不改变默认钥匙串、搜索列表或访问控制，也不会自动重试打包。

要让本机 Codex 执行这一步，在受信的个人配置中按实际路径单独添加以下服务。启动 Codex 前在本地私密环境中设置所列变量。iPhone 构建请把 mac 和 DEVKEY_MAC_IDENTITY 同时换成 ios 和 DEVKEY_IOS_IDENTITY。不要把密码或真实变量值写入配置、项目或聊天。

```toml
[mcp_servers.devkey_identity]
command = "/Users/you/Tools/DevKey/devkey-signing-check"
args = ["mcp-wait", "mac"]
env_vars = ["DEVKEY_SIGNING_KEYCHAIN", "DEVKEY_MAC_IDENTITY"]
tool_timeout_sec = 180
```

仅提供 `wait_for_build_identity`，用 `{}` 调用。调用方不能指定路径、名称、平台或时长。每个连接仅一次有效调用，取消后也不能复用。查询前收到取消或断线会停止等待。若系统查询已经开始，收到取消后会丢弃结果，不能保证立即中止系统调用。只想等待文件解锁时，请使用上面的 `wait-signing`，它不会查询身份。

### 等候桌面和文件后核对签名身份

适用于必须回到交互桌面才能继续的构建。若只需在后台确认身份，可用上一节的 `wait`，无需等桌面。若不希望查询身份，只用 `devkey-lock-check wait-signing-review 120`。

在**实际打包的 Mac** 上，以原构建用户设置 DEVKEY_SIGNING_KEYCHAIN 和完整的 DEVKEY_MAC_IDENTITY 或 DEVKEY_IOS_IDENTITY。使用项目实际选择的独立签名文件。先暂停自动输入、录制和打包重试。按目标只运行一条。

```sh
./devkey-signing-check wait-review mac
./devkey-signing-check wait-review ios
```

本人回到原桌面完成系统认证。如果使用屏幕共享，要在实际构建机上核实原会话。桌面已恢复但文件仍锁定时，由本人在「钥匙串访问」中核对并解锁指定文件。无需提供任何密码给 DevKey。

工具每半秒在读取文件前后检查同一个控制台。两秒内持续未见锁屏信号，且同一文件一直显示已解锁，才会查询一次签名身份。任一项再次锁定会重新计算两秒，等待上限仍为 120 秒。查询另有 30 秒限时，可能出现系统提示。查询前后会复核桌面与文件。命令启动时选定文件，等待开始时记录原控制台。即使未看到锁屏，也可以完成检查。

**屏幕共享断开后又锁屏**　`wait-review` 和对应的 Codex 等候工具在查询身份时约每 250 毫秒检查一次原控制台，独立文件和 `--default-file` 都适用。若在查询期间采到锁屏，即使随后解锁且系统查询成功，也会报告 `interrupted`、`screenRelocked` 和 `identity=notChecked`。原会话丢失、采样间隔超过两秒或时钟异常也会丢弃结果。已开始的查询可能仍需等它结束。请先暂停任务并核实原桌面，再由本人决定是否重新检查。短于采样间隔的变化可能漏检。文件锁定仍只在查询前后核对。`diagnose` 和无需桌面的 `wait` 沿用原来的检查方式。

| 报告 | 怎样处理 |
| --- | --- |
| wait 为 stable 且 identity 为 visible | 仅表示身份唯一可见。本人复核签名提示、上一步结果和已有产物。没有测试私钥访问。 |
| stable 且身份不可见 | 查看 identity。missing 或 ambiguous 请核对证书与完整名称。interactionBlocked 表示系统不允许交互，不能据此推断有待确认弹窗。cancelled 时停止。 |
| timeout | 两项没有按时稳定。screenLockObserved 和 keychainLockObserved 只表示期间是否观察到过对应锁定，不能代表当前状态。 |
| interrupted | 看 interruption。consoleUnavailable 或 sessionChanged 请核对原构建用户及会话。keychainUnavailable 请核对原文件、所有者和权限。screenRelocked 或 keychainRelocked 表示查询期间再次检测到锁定。samplingInterrupted 请检查睡眠和采样中断。旧身份结果已丢弃。 |
| invalidLabel | 按 mac 或 ios 核对完整签名名称，未查询身份。 |

仅 stable 且 visible 返回 0，其他报告返回 2，参数、账户或平台错误返回 1。screen 为 noLockSignal 只表明采样时未见锁屏标志。非稳定结果中的 unknown、unavailable、notChecked 表示没有可用的联合结论。signingTested、uiTested、resumeAllowed 始终为 false。不要根据退出码自动重试、签名、发布或恢复 UI 输入。

**可选的本机 Codex 配置**。使用受信个人配置和已核实的工具路径。由已设置变量的构建账户启动 Codex。若不希望 Codex 继承路径和名称，使用上面的独立命令。不要把真实路径、身份名称或密码填进聊天。

```toml
[mcp_servers.devkey_build_review]
command = "/Users/you/Tools/DevKey/devkey-signing-check"
args = ["mcp-wait-review", "mac"]
env_vars = ["DEVKEY_SIGNING_KEYCHAIN", "DEVKEY_MAC_IDENTITY"]
tool_timeout_sec = 180
```

为 iPhone 打包请同时改为 ios 和 DEVKEY_IOS_IDENTITY。重新连接 Codex 后可这样说。

> 只用 devkey_build_review 调用一次 wait_for_build_review，参数为空对象。等我解锁桌面和独立签名文件后核对签名身份。保持打包和界面测试暂停，不重新连接。

每个进程只允许一次有效调用。不能传路径、名称、时长或命令。取消或断开后停止等待，系统查询若已开始，可能要等它完成才能丢弃结果。此服务不接入手机桥或云端，报告可能保留在本地 Codex 会话中。

### 一次排查锁屏和打包中断

在实际打包的 Mac 上，使用构建账户并沿用上文的独立钥匙串和身份变量。先暂停自动输入、截图和录制。选择一条命令，mac 表示打包 Mac 应用，ios 表示在这台 Mac 上打包 iPhone 应用。

```sh
./devkey-signing-check diagnose mac
./devkey-signing-check diagnose ios
```

例如，下面的结果说明目标 Mac 报告了锁屏信号，但构建账户的独立钥匙串仍已解锁，且能找到一个匹配身份。

```json
{"target":"mac","screen":"locked","signingKeychain":"unlocked","identity":"visible","signingTested":false,"uiTested":false,"resumeAllowed":false}
```

| 读数 | 本人下一步核对 |
| --- | --- |
| screen 为 locked | 若需要操作桌面，回到该 Mac 的原登录会话完成系统认证。另查签名日志是否有私钥交互提示 |
| screen 为 unknown | 无法读取属于构建用户的控制台，或两次采样不同。不要使用其他账户的桌面代替 |
| signingKeychain 为 locked | 签名文件已锁定。即使 screen 为 noLockSignal，也需本人单独检查文件 |
| identity 为 notChecked | 这次没有可靠的身份列表。先检查文件状态，不能据此推断证书丢失 |
| 文件已解锁但身份不可见 | 按上表区分名称错误、缺少身份、重名、无法交互、取消和其他查询失败 |

查询前后各采一次控制台信号，无法发现采样之间的短暂变化。noLockSignal 仅表示两次均未见锁屏标志。同一用户的控制台会话变化会使屏幕读数失效，独立文件的检查结果单独报告。只查询指定文件，系统仍可能显示提示。不读取屏幕内容或默认钥匙串。

diagnose 仅在 noLockSignal、unlocked 和 visible 同时出现时返回 0。其他报告返回 2，参数或平台不符返回 1。退出码不会授权恢复。需要单独检查后台打包的签名身份，继续用原有 mac 或 ios 命令，避免把桌面状态作为后台签名的前置条件。

**从 Codex 发起一次检查**。在可信的本地 Codex 配置中填写工具的绝对路径。从具有相应环境变量的构建终端启动 Codex。若不希望 Codex 进程继承身份名称和私有路径，直接在独立终端运行上面的命令，只共享脱敏结果。

```toml
[mcp_servers.devkey_build]
command = "/Users/you/Tools/DevKey/devkey-signing-check"
args = ["mcp", "mac"]
env_vars = ["DEVKEY_SIGNING_KEYCHAIN", "DEVKEY_MAC_IDENTITY"]
tool_timeout_sec = 45
```

检查 iPhone 构建时把 mac 改为 ios，同时将 DEVKEY_MAC_IDENTITY 改为 DEVKEY_IOS_IDENTITY。用完移除这段配置并重启 Codex。不要设置任何密码变量。

> 只用 devkey_build 的 get_build_signing_status 检查一次，参数为空对象。报告打包目标、Mac 屏幕信号、签名文件状态和身份可见性。不要自动解锁、重启连接、重试打包或发布。

该服务只用本地标准输入输出。启动时固定文件和身份，每个进程至多执行一次有效请求。再次调用会拒绝，超时或断开后请核对原会话。重新连接会启动新进程，不是全局次数限制。报告不含用户名、会话编号、文件路径、身份名称或证书指纹。

### 在默认文件钥匙串核对签名身份

如果实际签名身份放在构建账户的默认文件钥匙串，可以在锁屏或远程解锁后核对一次。macOS 的默认文件常为登录钥匙串，但可以更改，也可能与 Xcode 实际使用的文件不同。先在「钥匙串访问」或原构建配置里核实。只想观察锁屏和文件锁定时，请使用 devkey-lock-check，无需提供证书名称。

在实际构建用户的私人终端，按上表设置一个身份名称变量。打包 Mac 应用用 DEVKEY_MAC_IDENTITY，打包 iPhone 应用用 DEVKEY_IOS_IDENTITY。不要设置 DEVKEY_SIGNING_KEYCHAIN，已设置时即使值为空也会拒绝默认文件模式。不要把证书名称、密码或路径提交到仓库。

先暂停自动输入、截屏和录制。按需要选一条，打包 iPhone 应用时把 mac 改成 ios。

```sh
# 立即检查。即使桌面锁着，文件已解锁时也可能查询身份并触发系统提示
./devkey-signing-check diagnose mac --default-file

# 后台打包只依赖默认文件时，等该文件稳定解锁后查一次，不观察桌面
./devkey-signing-check wait mac --default-file

# 等本人回到原桌面且文件解锁，再查询一次
./devkey-signing-check wait-review mac --default-file
```

- `keychainSource` 为 `defaultFile`。程序通过 Security.framework 选定启动时的默认文件，只接受当前用户独占且可读的普通文件。每次读取前后重新核对默认选择。只要检测到选择改变、文件被替换或不能核实，就丢弃身份结果。不会改查整个搜索列表，不支持数据保护钥匙串。
- `screen` 为 `locked` 时，由本人连接原会话并完成系统认证。`signingKeychain` 为 `locked` 时，不查询身份。需要时在原账户手动核对钥匙串。`invalid` 或 `unavailable` 时先核实构建用户、默认文件、权限和文件是否改变，不要放宽文件权限。
- `identity` 为 `missing` 表示该文件中未找到唯一名称对应的有效身份，`ambiguous` 表示重名。`interactionBlocked` 表示查询无法进行交互，不能据此判断屏幕上有待确认的弹窗。取消或超时请保持暂停。
- `wait` 和 `wait-review` 最长等 120 秒，稳定至少 2 秒后只查一次，查询最多 30 秒。`wait` 不读取控制台，不返回 screen，也不要求桌面解锁。文件仍锁着时，需要本人在原构建账户处理。`wait-review` 还要核对原控制台。即使 `identity` 为 `visible`，实际签名仍可能要求私钥授权。工具不测试签名、不解锁、不恢复任务，也不更改系统默认文件、搜索列表或授权设置。

**后台打包只查文件和身份**　桌面锁定时默认文件有可能仍可用。先确认构建实际使用这个文件，暂停签名重试。只在可信的本机配置中启用所需的一项。由设置了相应变量的构建终端启动 Codex。如果不希望 Codex 继承证书名称，请单独使用上面的终端命令。打包 iPhone 应用时将 mac 和 DEVKEY_MAC_IDENTITY 同时替换成 ios 和 DEVKEY_IOS_IDENTITY。

```toml
[mcp_servers.devkey_default_identity]
command = "/Users/you/Tools/DevKey/devkey-signing-check"
args = ["mcp-wait", "mac", "--default-file"]
env_vars = ["DEVKEY_MAC_IDENTITY"]
tool_timeout_sec = 180
```

插件 0.34.0 可以按以下请求调用一次 `wait_for_default_build_identity`，参数为空对象。查询期间仍可能弹出系统提示。不要提供钥匙串密码。

> $devkey:devkey 请仅用 devkey_default_identity 等候默认文件钥匙串稳定解锁，核对一次 Mac 签名身份。不要检查桌面、签名或重试打包。

核对 target、keychainSource、wait、signingKeychain 和 identity。只有 `stable` 和 `visible` 同时出现才表示指定身份唯一可见。若报告 `interruption=keychainRelocked`，表示查询期间曾观察到重锁。只有结束时再次核实锁定，才报告 `signingKeychain=locked`。中断、取消、超时或服务不可用时停止，不会改查独立文件或重试。每条连接只接受一次有效调用。

**还需核对原桌面时**　选择以下配置。

```toml
[mcp_servers.devkey_default_build]
command = "/Users/you/Tools/DevKey/devkey-signing-check"
args = ["mcp-wait-review", "mac", "--default-file"]
env_vars = ["DEVKEY_MAC_IDENTITY"]
tool_timeout_sec = 165
```

请 Codex 只调用一次 `wait_for_default_build_review`，参数为空对象。需要即时诊断时，将配置中的 mcp-wait-review 换为 mcp，重启后使用 `get_default_build_signing_status`。两种模式都只接受一次有效调用。调用者不能传入文件路径、证书名或命令。报告可能保存在本地会话中。

### 离线分析一次签名失败

只有 Xcode 纯文本日志时，在私有终端执行 `./devkey-signing-check explain-xcode < xcodebuild.log`。上限 16 MiB。按 findings 中的 firstLine 在本机核对目标。空数组表示未识别到支持的类别。命令只读取标准输入，报告后返回 2。不能据此推断锁屏或自动重试。

已有一次失败的 codesign 标准错误时，在私有目录中执行 `./devkey-signing-check explain-failure < codesign.stderr`。只传该次标准错误，最多 64 KiB。不要传入密码、证书、私钥或整份构建日志。没有输入、读取失败、过长或参数无效返回 1。输出诊断后返回 2，不能据此继续构建。此命令不读取钥匙串，也不执行签名。

只需分享 diagnostic 字段。interactionBlocked 或 authenticationFailed 需要核对原用户会话和私钥访问。identityNotFound 需核对身份及配套私钥。internalComponent、unknown 或 conflicting 无法确定失败原因。任何类别都不能单独证明桌面或钥匙串被锁定。完整说明见 source/docs/apple.md。

## 对比锁屏前后的钥匙串

在实际构建用户的私人终端执行 `./devkey-lock-check observe-signing 10`。如构建使用独立文件，沿用上文的 DEVKEY_SIGNING_KEYCHAIN。看到提示后 45 秒内按 Control + Command + Q。等待约 15 秒，由本人解锁原会话。保持唤醒，避免切换用户。参数是锁屏后的采样延时，允许 10 至 600 秒。

比较 beforeLock、whileLocked 和 afterClear 中的默认文件和指定签名文件。notSelected 表示未指定独立文件。文件解锁也不代表能用私钥。若原会话已恢复而文件仍锁定，请本人检查「钥匙串访问」。工具不读取条目、不执行签名，也不恢复测试。请勿使用管道、重定向或 sudo。

## 只读检查 Mac 锁屏标志

在 Apple Silicon 测试 Mac 本机登录，先按本页开头核对归档、架构和签名。在工具目录内打开普通用户的私人终端。请勿使用 sudo、管道或输出重定向。

```sh
./devkey-lock-check observe
```

看到提示后，在 45 秒内按 Control + Command + Q。看到锁屏界面后保持锁屏至少 6 秒，再由本人正常解锁。请勿合盖、睡眠、切换用户或注销。程序在看到明确的锁屏标志后连续采样 3 秒，输出结果和样本数。它不会锁定或解锁 Mac，不读取密码，不写入 DevKey 配置，也不启动手机桥或访问网络。

通过仅代表本次系统持续报告锁屏。若预检失败，请核对操作时机和本机登录状态。部分 macOS 版本可能不提供此标志，不能用熄屏代替。保持系统安全设置。需要验证锁屏时的手机审批和模拟网络恢复，请另按同版本预览包 source/docs/paired.md 操作。

## 核对已配对的预览服务

使用同一提交、已核对来源的临时签名 DevKey.app 和工具包。要求 Apple Silicon 测试 Mac 已登录，普通用户的预览服务运行在默认私有目录 ~/.devkey，已登记一个模拟 SOCKS 目标和本人的测试 iPhone。另需可信的 Codex CLI，自动化使用 0.177.3。请核对 PATH 内所有目录及命令来源。不要通过 sudo、管道或重定向运行。

在工具目录内的私人终端设置实际应用路径。工具核对应用和辅助程序的临时签名与标识，拒绝系统包和链接。签名无法证明发布者身份。工具使用一次性的 Codex 配置，不要求安装 Rust，无需模型密钥。

```sh
app="$HOME/Applications/DevKey.app"
command -v codex
codex --version
./devkey-paired-check check "$app"
```

check 会经 Codex 核对本地绑定、手机登记状态、预览模式、模拟目标和就绪状态，不会提交申请或确认手机在线。先在手机刷新，核实是同一台 Mac。需要实际审批时，请先读完整预览包 source/docs/paired.md。在隔离账户结束其他任务，每次只选择一个模式，将命令中的 check 替换为对应名称。

| 模式 | 需本人完成的步骤 |
| --- | --- |
| deny | 首次验收先用这一项。核对项目、完整编号、核对码、目标和理由后仅拒绝。必须显示模拟执行尝试为 0 次。 |
| locked-deny | 先通过 deny 和锁屏标志预检。核对申请，45 秒内手动锁屏，等 5 秒后从手机刷新并仅拒绝。再等 10 秒由本人解锁，确认四个阶段通过和 0 次执行。 |
| revoke | 逐项核对项目、编号、核对码、目标和理由，只批准本次。等待终端提示后从手机撤销。 |
| locked | 先通过 revoke 和锁屏标志预检。看到申请提示后本人锁屏，保持 Mac 唤醒，手机批准一次并撤销，确认恢复后等 5 秒再自行解锁。 |
| wake | 只批准本次。等提示后手动睡眠约 15 秒再唤醒，不要主动撤销。睡眠会使该服务的其他有效授权失效。 |

两种拒绝模式均不调用 mac_perform，误批准也不会执行。五项均使用模拟 SOCKS，不修改真实代理。任何一项失败或中断，请在 Mac 复核状态，必要时撤销并检查恢复，勿直接重试。请勿分享终端输出。工具不能解锁 Mac 或替代手机批准。
