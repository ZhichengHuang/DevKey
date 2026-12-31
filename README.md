# DevKey

用 iPhone 确认 Codex 在 Mac 上发起的受限操作。项目参考 [ShipKey](https://github.com/chekusu/shipkey) 的远程授权思路，以 Rust 重写，界面使用 [Native Shell](https://nsh.dev/zh-CN/)。上游 MIT 声明见 [LICENSE](LICENSE)。

**开发预览版**。已支持预先登记的服务重启和限时 DNS、[HTTP、HTTPS、SOCKS 代理](docs/network.md#选择代理开关)及 VPN 测试。系统设置默认模拟执行，网络操作需单独开启。独立启用的[模型列表](docs/catalog.md)会访问真实服务商，即使在预览模式下也会发送请求。可在桌面「接入设置」检查网络设置，或由 Codex [只读检查单个网络目标](docs/codex.md#申请前检查网络目标)，服务也会在发送网络审批前自动检查。详见[网络测试与恢复](docs/network.md)。请勿在生产 Mac 上安装为特权服务。[ShipKey 功能迁移](docs/shipkey-migration.md)尚未完成，Mac 审批协议独立于 ShipKey。网关支持在普通用户预览中[用手机审批、签发和续期测试令牌](docs/grants.md)。

## 下载整套开发验证包

打开 [DevKey preview kit](https://github.com/ZhichengHuang/DevKey/actions/workflows/kit.yml)，在最近一次成功运行的 Artifacts 中下载 ZIP。解开外层归档，运行 `shasum -a 256 -c SHA256SUMS`，再解开 DevKey-preview-kit.zip，查看 START-HERE.md。包含普通用户版 Mac 应用、iPhone 模拟器应用与截图、独立账号服务、网关、源码和测试指引。模拟器包无法安装到真机。不同运行的组件来源见包内 BUILDS。构件保留七天。首次在自己的仓库构建或下载过期时，在 main 手动运行该工作流，保留 rebuild 勾选即可[一次重新生成全部组件](docs/acceptance.md#重新生成验证包)。

需要长期保留验证依据时，请在四个组件构件到期前[按发布清单下载原始构件并离线复核](docs/acceptance.md#按发布清单复现验证包)。同一提交的多次构建可能产生不同的 ZIP。

## Mac 快速开始

首次安装到个人目录时，在已核对的源码根目录执行以下命令。需要 Apple Silicon、macOS 14 或更新版本、完整 Xcode 和稳定版 Rust。

```sh
cargo run --quiet --locked --manifest-path xtask/Cargo.toml -- mac-preview-install
```

命令预检后从源码构建并安装到 `~/Applications/DevKey.app`。无需 sudo 或开发者证书。保存输出中的 `preview-sha256`，按[首次安装和复核](docs/install.md#从源码首次安装到个人目录)验证。已有应用会保留，命令不会启动应用或注册后台服务。

要试用新版或暂时移除应用，可在停服并核对网络恢复后[移出和恢复个人预览版](docs/install.md#移出和恢复个人预览版)。命令使用安装时保存的应用摘要，保留原版和配置。未完成升级检查时请先停在检查步骤。

只想检查构建条件时，在源码根目录运行 `cargo run --quiet --locked --manifest-path xtask/Cargo.toml -- preflight preview`。可选 [simulator、iphone 和 release](docs/apple.md#按测试目标预检)，分别核对模拟器、已连接的 iPhone 和 Mac 发布条件。报告不输出签名身份和设备编号。

先查看[安装、升级与卸载](docs/install.md)。已运行的安装可在停服后[核对升级前后的配对、撤销与网络策略](docs/install.md#离线核对升级前后的授权状态)。桌面应用的「接入设置」可初始化预览、注册后台服务、[检查手机桥和最近一次签名刷新](docs/bridge.md#手机收不到申请时)、[显示连接二维码](docs/bridge.md#扫码连接-mac)、[对照 iPhone 刷新码](docs/bridge.md#对照本次刷新码)、复制手机配对码和 Codex MCP 配置。初次使用可在初始化后、启用服务前点「创建网络测试示例」，免手写预览配置。启用前可离线[检查安装文件](docs/install.md#检查安装文件)，查看服务文件和恢复记录是否存在。在 Mac 概览可以[单独撤销一项申请](docs/devices.md#在-mac-撤销单项申请)，网络测试会尝试恢复，恢复失败时服务会停止。维护前可在「接入设置」[同时检查预览与系统](docs/install.md#升级与卸载检查)，分别查看两种模式尚未结束的任务和待恢复记录。使用桌面模式时无需另开终端运行 serve 和 bridge。预览包只含当前用户的服务。正式安装前可用普通用户运行 [review-policy](docs/install.md#安装前核对系统权限)，离线核对手机指纹、候选网络目标和审批上限。完成 [Developer ID 签名、公证和安装前验证](docs/release.md)后，管理员可以[一次安装已审核的策略](docs/install.md#首次安装已审查的策略)。启用后台服务仍需 macOS 单独批准。

在 iPhone 上开启「切换连接时保留最近决定」后，可离线[按签署时间查看多台 Mac 的决定](docs/bridge.md#按签署时间查看多台-mac-的决定)，筛选未确认送达的记录。每条连接最多保留 8 笔，每笔最多 10 分钟，仅存于手机内存。

现有测试脚本可通过[私有管道监测本轮授权](docs/network.md#在脚本中监测本轮授权)，附 Python asyncio 示例。Rust 项目可在[异步测试中监测本轮网络授权](docs/network.md#在-rust-异步测试中监测本轮授权)。获悉手机撤销、Codex 断线或设置无法核实时，停止轮询可取消的测试任务，避免继续发送请求。

手机批准网络测试后，可[在前台跟踪网络恢复](docs/bridge.md#在前台跟踪网络恢复)，连续查看同一任务的轮次与恢复结果，最长两分钟。处理过其他申请后，也可在「最近决定」里[按原申请跟踪](docs/bridge.md#从最近决定跟踪原申请)。断网或切到后台会停止，查询不会重复批准。任务结束后，可在同一列表点[只读复查网络设置](docs/bridge.md#从手机复查网络设置)，检查原目标在读取时是否仍符合初始状态。

**Mac 已经锁屏时，可[用屏幕共享或 iPhone 连接原桌面](docs/remote-desktop.md#现在已经锁屏)，由本人完成 macOS 认证。** DevKey 无法直接解锁 Mac 桌面、登录账户或解锁 FileVault。 iPhone 只批准预先登记的操作。离开 Mac 屏幕后，可从本人私有 Codex 会话[复制查找链接到 iPhone](docs/bridge.md#从-codex-粘贴申请链接)定位待审申请。离开电脑后需要继续测试时，可先用 [lock-check 独立检查锁屏标志](docs/paired.md#先独立检查锁屏标志)，再用 [locked 验证锁屏期间的审批、撤销与恢复](docs/paired.md#在锁屏期间审批和撤销)。两项均需真机验收。

可在目标 Mac 上[向配对 iPhone 共享锁屏提示 15 分钟或 1 小时](docs/remote-desktop.md#在-iphone-查看目标-mac-的锁屏提示)。手机刷新或汇总申请时按连接查看上次读数。默认关闭，提示不会触发解锁或自动恢复输入。需要主动提醒时，可在 Mac 和手机分别确认[本次共享锁屏时提醒一次](docs/alerts.md#mac-锁屏时提醒一次)。

在 Mac「接入设置」点[「查看远程解锁方法」](docs/remote-desktop.md#在-mac-打开共享设置或客户端)，可打开本机共享设置或屏幕共享客户端。iPhone 上可点[「查看 Mac 解锁方法」](docs/remote-desktop.md#在-iphone-查看操作步骤)，查看打包与跨 Mac 测试步骤。可选择[打开 Screens 中已保存的 Mac](docs/remote-desktop.md#从-devkey-打开-screens)，由本人在原会话完成 macOS 认证。断开后可能重新锁屏。

打包出现钥匙串提示或远程 UI 测试停在锁屏时，可[从 iPhone 或另一台 Mac 连接原桌面](docs/remote-desktop.md)，由本人完成 macOS 认证。借助[目标机只读检查](docs/remote-desktop.md#检查桌面与钥匙串)，可分别查看桌面和默认文件钥匙串状态，还可让[本机 Codex 等候解锁](docs/remote-desktop.md#让-codex-等候解锁)。DevKey 的 Mac 发布包和 iPhone 真机包可[指定独立签名钥匙串](docs/apple.md#使用独立签名钥匙串)。其他项目可用[独立命令或 Codex 在打包前检查](docs/apple.md#其他项目打包前检查)。

打包卡住时，可在 Mac 另选[共享锁屏与默认钥匙串状态 15 分钟](docs/remote-desktop.md#在-iphone-区分锁屏和默认钥匙串锁定)。若构建指定了独立文件，可改用[选择签名钥匙串并共享状态 15 分钟](docs/remote-desktop.md#在-iphone-查看所选签名钥匙串状态)。iPhone 刷新后可分开核对两个状态。默认关闭，不读取条目，也不会解锁或尝试签名。若想离开 Mac 等待打包，可在 Mac 展开[「打包时也需要锁屏提醒」](docs/remote-desktop.md#打包时同时查看钥匙串状态和接收锁屏提醒)，共享文件状态 15 分钟，并在 iPhone 单独登记一次锁屏提醒。

若桌面仍可用，签名钥匙串却会单独锁定，可改用[钥匙串锁定提醒](docs/alerts.md#钥匙串锁定时提醒一次)。在 Mac 和 iPhone 分别确认同一类型，15 分钟内最多提醒一次。收到通知后仍需本人处理。

签名失败后手机却显示文件已解锁时，可在打包前开始[观察两次读取之间的钥匙串锁定](docs/remote-desktop.md#两次读取之间的钥匙串锁定)。即便桌面一直可见，Mac 采到的短暂文件锁定也能单独显示。

离开前可用 [cycle-local 或 cycle-pair 演练从 iPhone 解锁](docs/remote-desktop.md#从锁屏前演练到断开远控)。本人锁屏、远程认证并断开后，查看是否再次锁屏。复查从采到完整无锁屏间隔起算 15 秒，工具无法识别手机断开的时刻。

从 iPhone 远程登录后，担心断开连接又锁屏，可以在单机或双机观察页点[断开后复查 15 秒](docs/remote-desktop.md#在-iphone-复查断开后的-15-秒)。请先结束远控并保持自动化暂停。复查会指出哪台 Mac 报告过锁屏，签名钥匙串状态单独显示。

打包时，在 iPhone「连接设置 → 观察一台 Mac 锁屏」选中打包机。断开远控后可[同时复查桌面和钥匙串 15 秒](docs/remote-desktop.md#打包机断开远控后同时复查桌面和钥匙串)。请选择与 Mac 共享一致的默认或所选文件。任一项锁定或无法连续核实时都会停止复查。

在 iPhone 上可[对照两台 Mac 的锁屏提示](docs/remote-desktop.md#在-iphone-对照两台-mac-锁屏)。两端分别开启限时共享后，在「连接设置」点「对照两台 Mac 锁屏」，选好 A 和 B，单次核对或连续观察最多 1 分钟。断开屏幕共享后，可点「间隔 5 秒核对两次」，检查哪台 Mac 再次报告锁屏。新版本还会指出[两次读取间曾报告锁屏](docs/remote-desktop.md#两次读取之间的锁屏)，即使两次查看时都没看到锁屏信号。点「停止观察并查看解锁方法」可清空读数并暂留两台 Mac 的选择 5 分钟，由本人认证后返回手动复查。

远程终端可能中断时，可在脚本启动前选择[把步骤进度留在 Mac 本机](integrations/ui-checkpoints/README.md#解锁后查脚本停在哪一步)。本人解锁后可对照哪台 Mac 报告锁屏或失联，确认最后一个动作是否已返回成功。操作结果不明时切勿自动重试。

如果担心解锁后重复点击，先用 [step-local 或 step-pair](integrations/ui-checkpoints/README.md#区分动作前和动作后的锁屏) 演练。Rust 接口 `Run::step_with_review` 在锁屏后保留原观察连接，区分动作尚未开始和动作已返回成功但效果待核实两种情况。

在 iPhone 解锁 Mac 后，担心人工核对时再次锁屏，可用 [restart-live-pair 双机空步骤演练](integrations/ui-checkpoints/README.md#在人工确认期间沿用原连接)。原观察连接一直保留到本人确认和最后 5 秒复查结束。单机使用 `restart-live-local`。

需要在本人复核后继续原测试计划时，可使用 [Rust 测试库的中断位置](integrations/ui-checkpoints/README.md#人工核对后从原计划继续)。先用 `./devkey-ui-rehearse restart-local` 或 `restart-pair` 在交互终端演练。新一轮会重新观察至少 5 秒，只有确认上一步已生效才跳过它。结果不明时保持暂停。

从 iPhone 解锁开发机时，Codex 可[在原连接等候并连续复查 5 秒](docs/remote-desktop.md#等候解锁后沿用原连接复查)。复查期间任一端再次锁屏就停止，结果只供本人核实。

暂停输入和录制后，可让 [Codex 一次等候两台 Mac](docs/remote-desktop.md#用-codex-同时等候两台-mac)。双机模式须预先核实专用连接。本人完成认证后，Codex 可报告哪端见过锁屏并提示复核原窗口，不能自动恢复测试。

本人已解锁并断开手机远程控制时，可[复查是否再次锁屏](docs/remote-desktop.md#解锁后复查是否重锁)。在工具目录运行 `./devkey-ui-rehearse recheck-local` 或已配置的 `recheck-pair`，也可通过 Codex 插件 0.29.0 在[同一配置下选择等候或复查](docs/remote-desktop.md#固定配置下选择等候或复查)。会连续观察至少五秒，发现锁屏或断线就停止，不会操作桌面。

已有测试脚本可用 [devkey-ui-steps](integrations/ui-checkpoints/README.md#让已有测试脚本逐步检查桌面) 在每个短动作前后核对一台或两台 Mac。工具包附 Python 标准库调用示例。默认锁屏即停止，另可由本人在可信终端复核后继续，已确认的动作不会重放。

Rust UI 测试可在[锁屏时取消异步等待](integrations/ui-checkpoints/README.md#锁屏时取消异步等待)，用 `guard-local` 或 `guard-pair` 演练十秒可取消的等待。需要在取消后等候本人认证时，可用 [guard-review-local 或 guard-review-pair](integrations/ui-checkpoints/README.md#取消等待后复核原桌面) 保留原观察连接。

Rust UI 测试程序可[逐步检查两台 Mac](integrations/ui-checkpoints/README.md)。在每个短操作前后核对锁屏和连接，出错就停止后续步骤。先用 Apple Silicon 工具包中的 `./devkey-ui-rehearse local` 演练，不发送输入。其他测试程序可提前启动 [watch-pair 接收双机锁屏通知](integrations/ui-checkpoints/README.md#提前观察两台-mac-的锁屏中断)，由测试端停止后续操作。测试暂停后，可用 [wait-pair 同时等候两台 Mac](integrations/ui-checkpoints/README.md#暂停后同时等候两台-mac)，由本人认证并核实原窗口。

跨 Mac 做 UI 测试时可[仅查询各自的锁屏信号](docs/remote-desktop.md#跨-mac-测试只查锁屏)。使用 `./devkey-lock-check screen-status`，或为 Codex 启用 `mcp --screen-only`，无需读取钥匙串状态。等待另一台 Mac 解锁时，可选用 [mcp --screen-watch](docs/remote-desktop.md#在两次查询之间观察锁屏) 了解两次查询间是否观察到锁屏。也可[等待锁屏或观察中断](docs/remote-desktop.md#等待锁屏或观察中断)，其他测试程序可从 `./devkey-lock-check watch-screen 120` 逐行读取通知。测试程序需要自己停止输入与录制。

锁屏期间可以让 Codex [先编译 DevKey 并检查应用结构](docs/apple.md#锁屏期间预构建)。在源码根目录运行 `cargo run --locked --manifest-path xtask/Cargo.toml -- prebuild mac`，iPhone 真机目标改用 `prebuild iphone`。不需要签名身份，保留编译缓存，确认签名条件后再单独打包。其他受信任的 Xcode 工程可用 [devkey-xcode-check](docs/apple.md#检查其他-xcode-工程) 检查 macOS 或 iPhone 的 Debug 构建。修改 UI 测试时可加 [`--build-tests`](docs/apple.md#锁屏时预编译测试目标) 先编译测试代码，不启动应用或运行测试。

其他已配置签名的 macOS 和 iPhone 工程可用 [devkey-xcode-archive](docs/apple.md#解锁后归档其他-xcode-工程)。启动即同意执行一次 Release 归档。本人恢复原桌面和所选文件钥匙串后，程序调用 Xcode 并核对主应用标识与签名证书，保存到全新 `.xcarchive` 路径。

签名证书和私钥在默认文件钥匙串时，可在启动 DevKey 打包或 Xcode 归档时选 [`--wait-default-desktop`](docs/apple.md#使用默认文件等待本人解锁后签名)。无需另建文件。请先取消设置 DEVKEY_SIGNING_KEYCHAIN，核对本人账户的默认文件和证书。程序等候本人解锁，不会代填密码。

如果已决定签名打包 DevKey，可在 `ios` 或 `mac-release` 后加 [`--wait-keychain`](docs/apple.md#解锁指定钥匙串后自动继续打包)。需预先指定独立签名钥匙串。程序先预编译，再等文件稳定解锁并继续打包。它不会解锁 Mac、重试签名或安装应用。

如果私钥访问可能需要本人点击确认，改用 [`--wait-desktop`](docs/apple.md#等候原桌面和钥匙串后打包)。程序在预构建后最多等 120 秒，原桌面和指定钥匙串同时恢复后自动进入签名流程。请通过原会话完成认证，保持连接直到验包结束。

想知道打包期间 Mac 是否曾锁屏，可在 DevKey 构建命令前加 `DEVKEY_SIGNING_SCREEN=1`，查看[每次签名期间的锁屏变化](docs/apple.md#签名期间记录锁屏变化)。默认关闭，结果只写到标准错误。

只有 xcodebuild 文本日志时，用 [explain-xcode](docs/apple.md#从-xcode-构建日志定位签名错误) 在本机找出签名、团队、描述文件与权限声明的错误类别和行号。可把分类交给 Codex，原始日志留在本机。

已有一次失败的 codesign 标准错误时，可在本机[离线判断签名错误类别](docs/apple.md#离线分析一次签名失败)。指定独立签名钥匙串的 DevKey 构建还会在签名失败后单独复查文件状态，不自动重签。

使用系统默认文件签名时，可以[等待本人解锁后在默认文件核对签名身份](docs/apple.md#在默认文件钥匙串核对签名身份)。只读检查一份文件，不执行签名或自动重试。

身份可见但锁屏后打包失败时，可由本人在 Mac 前台[对比锁屏前后的私钥访问](docs/apple.md#对比锁屏前后的私钥访问)。独立工具 `devkey-signing-trial` 使用真实私钥对固定临时文本试签一次，不会解锁桌面或签署项目。

打包中断后，可用 [devkey-signing-check diagnose mac 或 ios](docs/apple.md#一次排查锁屏和打包中断) 在同一次检查中区分桌面锁屏、独立钥匙串锁定和签名身份不可见，也可由本机 Codex 单次检查。若系统明确报告身份查询无法交互或已取消，工具分别返回 `interactionBlocked` 或 `cancelled`，并停止本轮操作。

打包暂停后，可用 [`./devkey-lock-check wait-signing-review 300`](docs/apple.md#同时等候桌面和签名钥匙串) 或本机 Codex 同时等候原桌面和独立签名文件。两项稳定两秒后提示人工复核，不自动签名或恢复输入。

需要回到交互桌面再签名时，可用 [`./devkey-signing-check wait-review mac` 或 `wait-review ios`](docs/apple.md#等候桌面和文件后核对签名身份)。等原桌面和指定文件共同稳定后，检查一次身份是否唯一可见。Codex 可单独配置 devkey_build_review。

已确认是独立签名钥匙串锁定时，可以让 [Codex 等待本人解锁并核对一次签名身份](docs/apple.md#等待解锁并核对签名身份)。终端也可执行 `./devkey-signing-check wait mac` 或 `wait ios`。不会解锁桌面或自动签名。

打包前正常、离开后才卡住时，可在构建机另一终端运行 [`./devkey-lock-check watch-signing 300`](docs/apple.md#打包时观察签名钥匙串)，或让本机 Codex 单次观察指定签名钥匙串。对照首次锁屏读数与文件锁定时间，观察期间不执行签名。

延迟一段时间后才打包失败时，可用 [signing-policy 查看独立钥匙串的睡眠和超时锁定设置](docs/apple.md#检查签名钥匙串的自动锁定设置)。要查明打包时哪个钥匙串处于锁定状态，可在构建机运行 [`./devkey-lock-check observe-signing 10`](docs/remote-desktop.md#比较锁屏前后的签名钥匙串)，对比锁屏前、锁屏期间和返回原会话后的读数。若独立钥匙串已解锁，还可用 [devkey-signing-check](docs/apple.md#检查指定签名身份) 核对所选签名身份是否唯一可见。

要让 Codex 在锁屏期间继续运行，可在 Mac 的「接入设置 → 锁屏期间继续开发」[保持唤醒 15 分钟或 1 小时](docs/paired.md#限时保持唤醒)。默认关闭。开启后仍可锁屏和熄屏，预览模式也会实际影响 Mac 的空闲睡眠和耗电。它不会延长审批或测试权限。

需要在 iPhone 上接收审批通知时，先[准备开发者密钥和签名 iPhone](docs/alerts.md)，再从 Mac「接入设置 → iPhone 审批提醒」[启动桌面提醒](docs/alerts.md#从-mac-桌面启动)。保持应用运行，在手机端开启提醒即可，无需保留终端。提醒默认关闭，通知内容固定，审批仍需手动刷新并核对。实际送达尚待验证。

在「接入设置 → 接入 Codex」中，预览模式点「复制 Codex 配置」，系统模式用[已审查的策略摘要](docs/install.md#用已审查的摘要生成配置)点「核对策略并复制配置」。日常可直接点 [Codex 接入自检](docs/codex.md#日常接入自检)，普通用户即可检查配置文件和本机服务。重新连接时若项目、配对公钥或目标策略发生变化，Codex 会在加载工具前停止。原有 mcp 配置仍可使用，建议重新复制。升级后可用 [codex-check 核对 Codex 实际配置](docs/codex.md#核对-codex-实际配置)。

首次设置 VPN、DNS 或代理测试时，点[切到系统服务 → 接入设置 → 准备首次网络策略](docs/install.md#在桌面准备首次网络策略)。核对 iPhone 指纹并指定服务后，应用读取端口、生成候选文件和交接包。点[核验首次安装交接包](docs/install.md#在桌面核验交接包)可离线比对文件、查看授权上限，再单独复查本机网络。终端用户也可用 [draft-network](docs/install.md#从本机读取网络目标)。安装与手机审批仍需单独完成。

测试仍反复要求管理员密码时，在 Mac「接入设置 → 接入 Codex」点[选择脚本检查权限提示](docs/codex.md#定位脚本中的管理员提示)。本机按行标出 sudo、签名及网络操作，终端也可用 `review-script` 对照已审查的候选策略。已接入 Codex 时点[对照已登记目标](docs/codex.md#对照正在运行的授权服务)查看目标、审批次数上限和恢复行号，也可单独选择检查网络基线。终端用 `plan-script` 查看全部行号。无需管理员权限，不执行脚本。

多个项目可按需使用[本地 Codex 插件](docs/codex-plugin.md)。在 Codex 中用 `$devkey:app` 查看手机安装指引，或在独立工具包目录运行 [./devkey-tunnel app --qr](deploy/tunnel/README.md#查看-iphone-安装指南) 显示公开指南二维码。用 `$devkey:gateway` 核对已接入的本机测试池或[离线核对独立网关，按需检查一次在线状态](deploy/grant/README.md#从-codex-单独核对网关)，`$devkey:pair` 查看配对指引，`$devkey:keys` 查看权限，`$devkey:need` 只申请一项操作，`$devkey:devkey` 处理完整测试和恢复。插件提供操作说明，Mac 服务仍需独立绑定。接入后可先让 Codex [只读检查当前权限](docs/codex.md#只读检查)。get_deployment 核对项目和服务状态，list_capabilities 按目标显示风险和审批上限，get_status 查询当前连接的申请及剩余次数。以上查询沿用 ShipKey 工具名，作用范围为本机 DevKey 服务。

有多条待审批申请时，可用 `$devkey:approve-link` 核对当前任务，在 Mac 概览点「手机查找」，用已配对的 iPhone [扫码定位](docs/bridge.md#扫码查找指定申请)。手机需手动刷新并点开匹配项，扫码不会批准。

在 Codex Cloud、Claude、Cursor、Copilot、[Gemini CLI](deploy/grant/README.md#接入-gemini-cli) 或通用 Linux 容器中使用独立测试网关时，选择 `$devkey:cloud-setup` 查看[生成安装计划和核对路由的步骤](deploy/grant/README.md#云开发环境)。需要另行登记和本人授权。多个站点共用相同的环境名时，可先[核对路由清单并选定安装目标](deploy/grant/README.md#跨目标核对同名环境)。

云端还可使用[Linux x86_64 客户端预览和跨目录复建检查](docs/linux-grant.md)。容器重建后可[核实原客户端](deploy/grant/README.md#重建后核实原客户端)，每次用独立保存的指纹确认设备、账号和路由。需要核对手机撤销是否已生效时，可[联网检查设备登记与网关](deploy/grant/README.md#联网核对登记和网关)。

多账号共用一个站点时，先[生成并核对 Codex 的云端配置](deploy/grant/README.md#生成并核对-codex-云端客户端配置)。用独立保存的设备指纹确认 Codex 选中的程序、客户端目录和工具清单，整个检查离线完成。

可在 devkey_cloud 启用 [申请前核实设备登记](deploy/grant/README.md#让-codex-在申请前核实设备登记)。加上 `--require-probe` 后，只有原连接确认设备仍有效、网关健康检查通过，才能提交新的模型列表申请。检查本身不会发起手机审批或读取模型。

Codex 也可[通过 SSH 连接远端的 HTTP MCP](deploy/grant/README.md#通过-ssh-连接远程-mcp)。设备私钥保留在已登记主机，默认只能查询本地记录。可单独加 `--allow-window-status` 查看手机给远端设备开启的模型列表授权还剩几次。允许提交时需要平台凭证、设备签名和手机审批。此入口不能领取令牌或执行 Mac 管理操作。

独立站点的模型列表申请可以[用 iPhone 扫码或粘贴链接查找](deploy/grant/README.md#用-iphone-扫码或粘贴模型列表查找链接)。通过 devkey_cloud 提交的申请也可以在[原 Codex 私有会话](deploy/grant/README.md#从原-codex-连接取得链接)用 `$devkey:approve-link` 取回查找链接。手机只向当前已登录站点查询，签名前仍需独立核对。

云端 Codex 断线后，可用[原回执核对已有申请](deploy/grant/README.md#codex-重连后核对原申请)。核对在运行 DevKey 的主机上完成。另行启用审批查询后，可限定只查一次手机决定，避免重复申请。

在受信任的专属云开发主机上，可将[设备密钥和可写申请记录分开存放](deploy/grant/README.md#独立只读密钥目录)。独立测试站点可额外要求[平台签发的短期工作负载断言](deploy/grant/README.md#平台工作负载断言)，可直接提交或先做[一次性 OAuth 兑换](deploy/grant/README.md#一次性-oauth-兑换)，两种方式都需要设备签名和手机审批。Codex 可用 [devkey_cloud](deploy/grant/README.md#从-codex-申请云端模型列表) 离线核对绑定的环境和申请记录。可独立开启申请和[只读等待手机审批](deploy/grant/README.md#只查远程审批结果)，也可显式启用[手机批准后由 Codex 读取一次](deploy/grant/README.md#由-codex-读取一次获批的模型列表)。还可单独[查询五分钟授权剩余次数和最早可用时间](deploy/grant/README.md#核对设备时段和剩余次数)，查询不消耗授权。仅限测试模型列表，读取可能产生费用。

在独立站点用 iPhone 创建邀请前可[核对已有设备数量](deploy/grant/README.md#创建前核对已有设备)。即使数量不变，发码时登记设备编号有增减也会停止创建。在同名环境里管理多台云端客户端时，可在 iPhone 上[按原客户端指纹查找](deploy/grant/README.md#按原客户端指纹查找)。手机在本地筛选邀请登记记录，选择后再向独立站点核对设备。

独立测试网关支持[分步申请和中断恢复](deploy/grant/README.md#分步申请和中断恢复)。终端断线后先用 `devkey-grant status DIR` 核对本地记录。指定原编号的 wait 在获批后会实际读取，不要用它只查状态。

打包被独立签名钥匙串锁定打断时，可[让 Codex 等候本人解锁](docs/apple.md#等待独立签名钥匙串解锁)，无需反复查询。桌面锁屏请另按[远程连接步骤](docs/remote-desktop.md#连接并解锁)进入原会话。

插件 0.28.0 和新版项目说明使用[一次性申请编号](docs/codex.md#防止旧申请重复弹窗)，防止迟到的旧请求再次触发手机审批。结束回复丢失时，可在原连接按申请编号只读查回执。网络测试可[复查最后一轮的恢复情况](docs/codex.md#结束后复查最后一轮网络恢复)。升级需同步更新 Mac 服务和 MCP 辅助程序，重新生成绑定配置并重启 Codex。

在独立部署的账号页，iPhone 切到后台丢失回执时，可在原登录下[找回未领取的模型列表授权](deploy/grant/README.md#找回未领取的模型列表授权)，逐笔核对并确认撤回。也可以单独[找回未领取的计费批准](deploy/grant/REVIEWED.md#找回未领取的计费批准)。已被客户端领取的令牌或计费申请不能在这里撤销。

同时收到多条申请时，可在 iPhone 上按[核对码选择任务](docs/bridge.md#按核对码选择申请)，再核实完整编号、目标和理由。审批按钮上方的[本次决定发往](docs/bridge.md#核对本次决定的接收方)会列出服务模式、域名和 Mac ID，可与原配对指纹比对。详情会显示[审批倒计时](docs/bridge.md#审批倒计时与切换应用)。切到后台后要重新刷新，当前申请到期不会自动选中下一条。如果手机没有收到审批回复，点[核实上次决定](docs/bridge.md#核实上次决定)，可以在 Codex 结束任务后短时间内核对 Mac 收到的决定。已经处理了下一条申请时，可从[最近决定](docs/bridge.md#在手机核实最近决定)选回原记录，或[只看未确认送达](docs/bridge.md#筛选未确认送达的决定)。同一台 Mac 还有多条未确认决定时，可[一次核实送达](docs/bridge.md#一次核实多条未确认决定)。确认送达后仍需核实当前授权和执行结果。默认打开连接设置即清空查询入口。可选择[切换时按连接保留最近决定](docs/bridge.md#切换连接时保留最近决定)，仅存于内存，每条连接最多 8 项，每项最多 10 分钟。有至少两条已验证连接时，可[离线查看各台 Mac 的未确认送达数](docs/bridge.md#汇总各台-mac-的最近决定)，点选一条连接后再核实决定。网络测试可[在手机核对网络恢复](docs/bridge.md#在手机核对网络恢复)，区分模拟与系统设置。

如果服务在网络测试期间意外退出，重启后可在 Mac 概览或本机 status [查看启动时的恢复结果](docs/network.md#重启后核对网络恢复)，区分已经处于初始状态、已执行恢复和恢复未确认。预先单独启用 [devkey_startup](docs/codex.md#服务重启后查看启动记录) 后，Codex 也能读取这条记录。如需复查同一目标的当前设置，可独立启用 [devkey_baseline](docs/codex.md#重启后复查原网络目标)。请同时核对当前设置。

一次启用代理、VPN 或 DNS 后，可以让[本机脚本在每组测试前核对本轮设置和时间](docs/network.md#脚本在每组测试前核对本轮设置)，无需为每组用例重复申请。核对失败时停止。如果 DevKey 确认当前设置已经恢复，随后[其他程序重新启用同一设置](docs/network.md#其他程序重新启用了同一设置)，旧任务收尾时只核验，不会再次关闭它。

原 Codex 连接中断后，已配置的 [devkey_recovery](docs/codex.md#断线后用独立连接核对恢复) 可在新连接按最后一轮编号核对 DNS、HTTP、HTTPS、SOCKS 或 VPN 的恢复记录和当前设置。它只有一项只读工具。

刚断线时可在独立复查工具中加 `"observe": true`，[连续核对最后一轮](docs/network.md#连续核对最后一轮)。只有连续三次读到相同的已恢复状态才报告通过。

同一目标的多轮网络测试中，如果 Codex 没收到某轮恢复回复，可以在原连接[核对恢复记录和当前设置](docs/network.md#核对轮次间的恢复)。符合原审批范围且时间、次数仍足够时，可以继续下一轮。

还可[按能力名申请](docs/codex.md#按能力名申请和等待)。request_capability 从已登记的目标中选择一个，add_reason 可更正待审批理由，wait_for_approval 使用当前连接的票据等待手机决定。票据不具备执行权限，结束任务或断开连接后失效。

当一次授权覆盖多个构建步骤或多轮网络测试时，请升级 Mac 服务与 MCP 辅助程序，并合并[项目示例](devkey/codex/AGENTS.example.md)中的[执行前次数检查](docs/codex.md#按步骤核对执行次数)。先按步骤查回执，再使用当时的剩余次数。即使两个调用使用不同编号，拿着同一旧次数也无法多执行一次。已有的手机授权范围和期限不变。

Codex 断线后，在 Mac 概览点击「核对网络恢复」，使用原申请编号和最新核对码[复查 VPN、DNS 或代理是否已恢复](docs/network.md#断线后按申请核对恢复)。只检查已登记目标，不会申请新权限。

若 Mac 显示「仅核验」，请暂停测试。关闭命令可能尚未执行，重试不会再更改网络。请机主[核对恢复记录和实际设置](docs/network.md#仅核验时如何处理)，确认恢复后再重启服务。

在同一次开发任务里，可用 [mac_wait_for_approval](docs/codex.md#等待手机决定) 等待原申请的审批结果，默认 15 秒，可指定 0 到 50 秒。旧配置请将 devkey 的 tool_timeout_sec 从 45 调成 60。收到匹配的取消通知后会[停止等待](docs/codex.md#取消等待与断开连接)，原申请可能仍在，结束任务请按编号核实并关闭。需要[补充申请理由](docs/codex.md#补充等待中的申请理由)时，原编号和截止时间不变，手机刷新后须核对新码。用 [Codex 当前任务查询](docs/codex.md)找回申请、剩余次数与执行回执。测试服务的会话授权最多支持 30 分钟内重启 10 次。同一网络设置生效期间可以做多次检查。需要反复切换时，iPhone 可单独批准[同一目标 5 分钟内最多 3 轮启用与恢复](docs/network.md#同一目标反复启用和恢复)。

## 组件

- [Mac 服务与 Codex MCP](devkey/src) 通过 Unix socket 校验本地用户，把授权绑定到连接、申请编号、机器、用户、项目和服务。项目是配置标签。同一用户的其他进程也可提交申请，审批时请核实操作。
- [桌面控制台](devkey/desktop) 用于首次配对、管理后台任务、查看状态、切换预览和系统视图、紧急停止。执行日志保存在本机。
- [iPhone 客户端](phone) 支持[保存和切换最多 8 条 Mac 连接](docs/bridge.md#在-iphone-切换多台-mac)、[汇总各连接的申请和核对码](docs/bridge.md#汇总多台-mac-的申请)、[按到期时间分组查看并定位一笔 Mac 申请](docs/bridge.md#从汇总定位一笔-mac-申请)、手动配对、刷新申请、[在前台等待新申请](docs/bridge.md#在前台等待申请)、单次批准、会话批准、拒绝和撤销。使用 Secure Enclave，审批密钥要求当前设备的生物识别。Mac 端可[核对、撤销或更换配对手机](docs/devices.md)。系统换机需管理员在 Mac 本地离线核对新旧指纹。真机验证尚未完成。
- [签名协议](protocol/src/lib.rs) 使用独立的 P-256 读取密钥和审批密钥。Mac 验证签名，手机无需接收 Mac 管理员密码。
- [Codex 测试网关授权](docs/grant-mcp.md)支持从机主列出的服务中选择一项，使用原连接的一次性 requestGuard 调用 request_grant，防止已结束的申请重复弹出。可在 iPhone [粘贴查找链接](docs/grant-mcp.md#用-iphone-查找待审批的校验)核对并批准一次本机校验。Mac 完成签发、验签与注销，Codex 只拿到结果和会话票据。
- [iPhone 离线发布审批](deploy/review/README.md)可核对账号 Worker 的发布目标、GitHub 提交和构件摘要，签名后仅允许发布端导出一次指定 ZIP。审批使用独立密钥，手动传递申请与签名。同一审批人可[汇总多个站点的待审申请](deploy/review/README.md#汇总多个站点的待审申请)，在手机逐笔选择。发布端可选[核对 GitHub 公开构建](deploy/review/README.md#在发布机核对-github-来源)，申请与导出各核对一次。可选用 [GitHub Actions OIDC](deploy/review/OIDC.md) 核验同一提交的手动导出任务。这些导出模式均不签发云凭据。
- [在隔离的 Cloudflare Worker 上传候选版本](deploy/review/OIDC.md#上传单个-worker-的候选版本)需另建规则并重新审批。手机核对账号、脚本 ID、D1 和限流配置，发布机核实 GitHub Actions 身份后才申请最长 120 秒的单脚本权限。只上传关闭注册的账号版本，回读后撤销临时令牌，不切换流量。[中断恢复](deploy/review/OIDC.md#找回未回收的临时令牌)可离线列出待查申请、只读比对账号中的令牌，再按明确 ID 单笔撤销。已做模拟联调，真实云端待验收。
- [离线核对 ShipKey 发布权限](deploy/review/README.md#离线核对-shipkey-发布权限)可验证两版签名清单，列出变更的 Worker 和区域，并标记 D1 或容器所需的账号级写权限。不会部署或签发令牌。
- [部署审批查询](docs/deploy-status.md)为已有 ShipKey 站点提供独立的只读 MCP 服务。Codex 可按链接或编号查看指定 GitHub 或 Hayabuild 仓库的部署审批，支持单独指定审批页。默认不启用，不会签发部署令牌。可选[离线核对部署目标](docs/deploy-status.md#发送审批编号前核对目标)，在发出审批编号前确认接收方。
- [手机批准云端读取](edge/PHONE.md)让 Codex 通过 Mac 申请一次模型列表，由独立 Worker 使用服务商密钥。手机核对网关和目标后签名，D1 限制一个编号只能提交一次。默认停用，管理员可用 [离线登记工具](deploy/catalog/README.md) 核对身份和目标。
- [首次部署独立账号站点](deploy/review/README.md#一次准备独立账号站点)可用 prepare-accounts 一次生成 Worker、迁移和站点配置，使用 check-accounts 离线复查。[升级与回滚](deploy/review/README.md#在新目录生成升级或回滚计划)支持保留站点配置，并用三个临时账号演练注册、登录与会话撤销。
- 独立部署者升级账号服务前可[离线对比两个账号服务版本](deploy/review/README.md#离线对比两个账号服务版本)，核对 Worker、模板和四份 D1 迁移脚本。
- [Apple Silicon 命令行工具预览](.github/kit/MAC-TOOLS.md)在同一预览包工作流中单独提供。包含 devkey-site、[devkey-tunnel](deploy/tunnel/README.md)、devkey-accounts、devkey-review、devkey-grant、devkey-stream、[锁屏预检工具](docs/paired.md#先独立检查锁屏标志)和[Codex 与 iPhone 联调工具](docs/paired.md#使用预编译工具)，均为临时签名。可[为各项服务指定独立子域名](deploy/README.md#使用指定测试域名)，先做本地演练。受管隧道仅使用当前用户的私有 Unix 套接字，旧 TCP 登录项须[重新生成](deploy/tunnel/README.md#从-tcp-计划升级)。
- [iPhone 本站审批历史](docs/bridge.md#在-iphone-查看本站审批历史)可在再次登录后核对最近的模型列表和计费生成决定。需由站点管理员[按队列开启](cloud/history/README.md)，默认关闭。
- [iPhone 多站点收件箱](docs/bridge.md#在-iphone-查看多站点收件箱)支持同时登录最多 3 个独立域名，按站点查看模型列表和计费生成申请。每个站点单独核对、签名与退出，无需配对 Mac。
- [iPhone 本站待审收件箱](docs/bridge.md#仅查看本站待审收件箱)可在未配对 Mac 时分页查看当前账号的模型列表和计费生成申请。选定编号才加载详情，逐笔核对后签名。
- [iPhone 批准一次计费生成](deploy/grant/REVIEWED.md)支持五家服务商。Mac 使用 devkey-grant 离线核对后提交申请，手机可[扫码或粘贴计费生成查找链接](deploy/grant/REVIEWED.md#扫码或粘贴计费生成查找链接)，核实原文、模型和输出上限后再决定。签名前可选择[随计费回执回看声明](deploy/grant/REVIEWED.md#随计费回执回看声明)，每笔默认关闭。私有网关核验正文并拒绝重复提交。可[启用专用审批范围](deploy/grant/REVIEWED.md#按审批范围限制私有网关)，仅允许指定签发方和服务商的固定 POST 请求。新实例可用 [D1 实时撤销](deploy/grant/REVIEWED.md#私有网关实时撤销)封禁单笔或暂停整个实例，免维护 KV 快照。默认停用，待审正文加密存储，过期自动清理。原审批会话可以在领取前查询或撤回批准。
- [受限文本流](edge/STREAM.md)使用单独的 sk1 签发方和完整路径受众，每批输出前复查授权。可能收费，默认关闭。只读授权无法请求生成。[Rust 客户端](deploy/stream/README.md)支持 OpenAI、xAI、DeepSeek、OpenRouter 和火山方舟（北京），已与上游做[75 组流式对照](docs/edge-compatibility.md#75-组文本流对照)。
- [实时文本 WebSocket](edge/REALTIME.md)每条连接只接受一次 OpenAI 文本生成，逐条复核授权，空闲时也检查撤销。使用独立签发方和专用模型，可能收费，默认关闭。见[11 组上游对照](docs/edge-compatibility.md#11-组实时连接对照)。
- [从整包源码重编网关](docs/edge-compatibility.md#从整包复核)可在独立的 Linux 主机核对 ZIP 里的 Wasm、JavaScript 和包描述文件，不需要线上服务凭据。
- [按账号移除团队权限](deploy/grant/TEAM.md#按账号移除团队权限)支持核对影响、一次移除多台设备的团队分配和逐行核对回执。双人审批可同时作废离开者此前联签的授权。
- [iPhone 批准云端模型读取](deploy/grant/README.md) 支持独立站点登记 Mac 客户端、核对申请、签发和领取短期 sk1。Rust 客户端只输出模型 ID。可选[逐次核对账号授权](edge/LIVE.md)，退出批准会话或停用设备后会阻止下一次检查。默认关闭，限隔离测试池，不授予 Mac 管理权限。
- [App Store Connect 核对](edge/ASC.md)可在打包前确认一个预设应用的数字 ID 和 Bundle ID。可由[配对 iPhone 逐次批准](edge/ASC.md#用配对-iphone-批准一次核对)，或由管理员单独签发短期票据。Rust 客户端不接触 Apple 私钥。已通过本地模拟联调，线上需独立开通。
- [独立 Cloudflare 只读网关](edge/README.md)验证 ShipKey sk1 和 KV 撤销快照后，向预先绑定的一家服务商查询第一页模型 ID，支持 OpenAI、Anthropic、xAI、DeepSeek、OpenRouter、Gemini、ElevenLabs、火山方舟 Ark 和 Fish Audio。默认关闭，需单独配置信任的签发方与服务商凭据。OpenAI 和 Anthropic 可选用 [Cloudflare 联合凭据](edge/README.md#cloudflare-联合凭据)，免存长期 API 密钥。已在 workerd 中用原版签发、撤销函数与模拟服务商验证。迁移前请核对[96 组双网关对照和接口差异](docs/edge-compatibility.md)。
- [离线密钥池检查](deploy/pools/README.md)支持 ShipKey v1 配置验签和候选顺序预演，区分生产池与测试池。pin 可核对[只读密钥池 Worker](edge/POOL.md)的专用绑定名与部署摘要。只读实例按授权选择一个成员，遇错不重试，默认停用。 [D1 热更新](edge/REGISTRY.md)允许管理员在独立部署中轮换已审核的成员，支持并发发布冲突检查和永久停用。两种密钥池均可选用[单实例冷却](edge/POOL.md#可选的成员冷却)，仅影响后续已授权请求。
- [Rust 网关校验器](gateway/README.md) 支持 ShipKey sk1 令牌的受限子集，检查签名、期限、环境、服务与撤销记录。可用 [devkey-grant-check --request](gateway/README.md#按请求方法和路径核对权限) 另行检查服务路径、请求方法、来源和例外范围。本地测试签发器支持显式授权续期和实时撤销。独立网关可选用[逐次签名查询](docs/grants.md#验证独立网关的实时状态)，状态服务不可用时拒绝访问。Mac 和 iPhone 可[暂停指定网关环境](docs/environments.md)，恢复需在 Mac 本机停服后操作。
- [Git 提交前检查](docs/scan.md#检查-git-跟踪和忽略状态) 会标出已跟踪或未被忽略且可能含明文的环境文件，只显示编号和状态。
- [本地环境配置检查](docs/scan.md) 可在普通用户终端运行 `devkey scan --compare .env.example .env`。按行定位缺项、重复项和可能的明文值。项目根目录执行 `devkey scan --project` 可检查子项目、GitHub Actions 引用、Wrangler 配置和相关依赖。默认只读且不输出变量名、原值及密钥库地址。可单独[生成含字段名的配置草稿](docs/scan.md#生成配置草稿)，按需[推断 GitHub 与 Worker 的密钥映射](docs/scan.md#在草稿中推断部署目标)。同一项目可[限制 GitHub 仓库的密钥来源](docs/scan.md#限制-github-仓库的密钥来源)，也可[分别绑定开发、预发布和生产 Worker](docs/scan.md#分开配置多个-worker-环境)。多服务仓库可[按子目录指定每个 Worker 的配置和环境文件](docs/scan.md#为多个子项目分别选择-worker)，还可[绑定账号和脚本](docs/scan.md#绑定-worker-的账号和脚本)，防止同步到另一个同名服务。
- 普通项目的 Worker 共用根目录环境文件时，可用 [pull-update 的 --with-dev-vars](docs/vault-review.md#同步更新已有的-devvars) 同时更新主文件、已有的 .dev.vars 和可选的 .envrc。支持分步恢复和撤销，只写入已核对的 1Password 引用。
- [1Password 与 Bitwarden](docs/vault.md) 可从正式 shipkey.json 生成分环境的引用文件或字段清单，检查本地文件是否匹配，并脱敏显示官方 CLI 报告的状态。支持[按模板选择字段、逐行检查引用及核对 ShipKey 清单](docs/vault-review.md)。可用一份清单和已审查的摘要[同时准备环境文件和 .envrc](docs/vault-review.md#同时生成环境文件和-envrc)，中断后只补缺失文件。更换 1Password 库或条目位置时，可[一起更新两份生成文件并撤销](docs/vault-review.md#同时更新主文件和-envrc)。无 Wrangler 配置的项目可[补齐已有 .dev.vars 中的 1Password 引用并单独撤销](docs/vault-review.md#补齐已有的-devvars)。使用 direnv 时可[为选定变量生成静态引用](docs/vault-review.md#为-direnv-生成引用文件)，创建时会保留已有的 .envrc。迁移后可单独[更新已生成的 .envrc 并撤销](docs/vault-review.md#更新已生成的-envrc-并撤销)。这些映射和检查命令不从密钥库取回或同步实际值。
- [多份环境文件的来源检查](docs/push.md)可用 `devkey vault push-plan dev .env .env.development.local` 定位覆盖和冲突。支持生成独立的引用或字段清单，保留原文件，不会自动上传原值。
- [Bitwarden 跨笔记写入](docs/bw-many.md)支持在 Mac 上按顺序更新 2 至 8 条已有个人笔记，先核对全部目标，遇到异常即停。可只读核实并跳过已经匹配的条目。仅用虚构客户端测试。
- [Bitwarden 从文件新建笔记](docs/bw-create.md#从环境文件一次新建多个字段)可在 Mac 选择同一标题的 1 至 8 个字段，一次提交并逐项回读。结果不明时可只读核实。真实账号待验收。
- [Bitwarden 批量写入](docs/bw-push.md)可从一个私有环境文件选择 2 至 8 个字段，在 Mac 终端确认后提交到同一条个人笔记。保留原文件，支持中断后逐项核对，真实账号待验收。
- [Bitwarden 项目字段核对](docs/bw-list.md)支持用本人核实过的 bw 客户端检查一个专用文件夹。CLI 会返回条目值，报告只列统计和位置。限本机普通用户终端。
- [Bitwarden 单字段编辑](docs/bw-edit.md)支持在个人安全笔记中追加或替换一个隐藏字段，提交前复查内容和版本，中断后可只读核对。仅用虚构客户端测试。
- [Bitwarden 首次写入与中断恢复](docs/bw-create.md)可在 Mac 终端新建一条包含单个隐藏字段的个人安全笔记。提交结果不明时可核实原记录，禁止自动重发。仅用虚构客户端测试。
- 更名或迁移 1Password 条目后，可用 [`--refresh-refs` 更新指定的旧引用](docs/vault-review.md#更新已有的-1password-引用)，保留注释和未选字段，支持核对和撤销。
- [Mac 上核对 1Password 项目条目](docs/vault-review.md#在-mac-上核对-1password-项目条目)可按项目统计条目的匹配、缺失、归档、重名、大小写和类型差异。只查询元数据，真实账号待验收。
- [Mac 上的 1Password 首次写入](docs/op-create.md)支持检查账号与库，再由操作者在终端确认并输入一个新值。只创建一条新记录，同名即停止。也可[从私有文件批量新建](docs/op-create-many.md)，按服务商合并字段。[替换已有单字段条目](docs/op-replace.md)需指定条目 ID，并分别确认读取完整条目和覆盖目标字段。仅使用虚构客户端验证了写入流程，尚未在真实账号上验收。
- [1Password 批量写入](docs/op-push.md)支持在一次提交中新增或更新同一测试条目的 2 至 8 个字段，保留其他分区。可[一次审阅 2 至 8 个已有条目](docs/op-many.md)，逐条提交。也可在同一批中[新建和更新 1Password 条目](docs/op-mixed.md)，明确选择处理顺序。中断后可核对选定字段，未用真实账号验收。
- [Mac 上的多字段条目编辑](docs/op-fields.md)可向已有的 1Password 测试条目增加一个字段或更新一个已有值。其他环境需明确列出，提交完整条目后逐项回读。
- [可撤销的单文件引用迁移](docs/reference.md)支持先离线检查，再在 Mac 终端核对同一库中 1 至 8 个专用 1Password 条目，每个条目可选 1 至 8 个字段。原文件会保存在项目外的私有目录，仍含明文。
- [密钥轮换进度](docs/rotation.md) 可按字段找出 GitHub 和 Workers 中受影响的名称，记录分发进度、测试与撤销结果，支持中断后继续。可[复查本轮同步回执后一次登记目标进度](docs/rotation.md#用本轮同步回执登记目标)。实际生成、测试和撤销由使用者完成。
- [原版同步记录](docs/ledger-status.md) 用 `vault ledger-status` 离线核对 ShipKey 记录的时间、环境和目标位置。可[并排核对两份同步记录](docs/ledger-status.md#离线核对两份同步记录)，也可显式选择一个本地环境文件分别比较短指纹。Mac 上可用 [op-ledger-status](docs/ledger-status.md#直接比较-1password-中的当前值) 直接比较一个 1Password 条目的多个映射，也能用 [op-ledger-many](docs/ledger-status.md#一次核对多个-1password-条目) 一次核对多个条目，保留原位置编号并注明排除数。另有只读命令 [bw-ledger-status](docs/ledger-status.md#直接比较-bitwarden-中的当前值)，用 Bitwarden 当前值批量核对历史记录，限私人终端，不查询线上值。
- [项目状态报告](docs/project-status.md) 用 `vault project-status dev` 一次核对库字段、全部 GitHub 和 Worker 名称，按序号追踪别名受哪个缺项影响。添加 [--ledger 与可选的 --compare](docs/project-status.md#逐个目标核对同步记录)，可在同一位置核对 ShipKey 同步历史和本地测试文件。
- [GitHub Actions 和 Workers 目标检查](docs/destinations.md) 支持来源字段重命名，按名称清单定位缺项。不会修改目标或验证远程密钥值。另有 [Mac 单项同步](docs/github-sync.md)，可在两次确认后把专用 1Password 测试条目的隐藏字段提交到本人私有仓库，仅用隔离服务验过加密写入。还可[提交一个绑定到现有 Worker](docs/worker-sync.md)，会影响当前部署，仅在隔离服务中验过。另有 [Mac 分步同步](docs/sync-run.md)，用 [--single 保留单目标回执](docs/sync-run.md#单目标同步与历史)，也支持 2 到 8 个明确选择的名称位置，包括[同一 GitHub 私有仓库的多个别名](docs/sync-run.md#同一仓库的多个别名)和[同一 Worker 的多个绑定](docs/sync-run.md#同一-worker-的多个绑定)，结果不明时停止。可[汇总本地同步历史](docs/sync-run.md#汇总本地同步历史)，再[按任务编号查看归档并复查元数据变化](docs/sync-run.md#查看归档与核对变化)。
- [服务商模型列表](docs/catalog.md) 可单独启用。手机每批准一次，Mac 普通用户服务可以读取一次真实 OpenAI 或 Anthropic 模型 ID，凭据从默认钥匙串获取。可[在 Mac 终端离线新增、替换和移除测试密钥](docs/catalog.md#在-mac-管理模型密钥)。读取支持 CLI、Codex 和[单次本机 HTTP 请求](docs/catalog.md#让本机-http-客户端读取一次)。默认关闭，不支持通用转发。
- [一次性客户端登记码](deploy/grant/README.md#一次性登记码)支持自部署管理员在隔离测试池为指定账号登记新设备、查询或撤销，模型读取仍由 iPhone 单独批准。
- 独立站点可让指定用户[在 iPhone 查看并撤销自己账号的云端客户端](deploy/grant/README.md#在-iphone-管理本站全部云端客户端)，包括手工登记和邀请已归档的设备。此权限默认关闭，撤销覆盖该账号下该设备的全部路由。
- 独立站点可[批量批准和撤回首次注册](deploy/admin/README.md#批量批准和撤回首次注册)。每批最多 32 人，预览有效期为 120 秒。
- 管理员可[按账号核对设备清单并撤销单台云端客户端](deploy/admin/README.md#按账号核对和撤销云端客户端)，覆盖手工和邀请登记。保留其他账号、其他客户端和登录会话。
- [Cloudflare Worker](cloud/README.md) 支持独立部署、公钥注册、15 分钟登录会话及在 iPhone [管理其他会话](cloud/README.md#管理其他会话)。注册默认关闭，可用 [Rust 账号管理命令](deploy/admin/README.md)查询、限时批准、取消批准及停用单个账号，可[单独核对已注册账号与会话](deploy/admin/README.md#单独核对已注册账号)，还可[按名单核对注册批准并按摘要撤销](deploy/admin/README.md#批量核对注册批准)，或[检查站点和备份恢复结果](deploy/admin/README.md#站点检查与备份恢复)。还可以依照独立名单[逐个核对账号、停用状态及公钥](deploy/admin/README.md#逐个核对账号与公钥)。也可[在 D1 中逐个批准](cloud/PACKAGE.md#按账号批准注册)。iPhone 可离线复制本站账号 ID。注册和登录共享[边缘限流](cloud/README.md#注册和登录限流)，云端没有 Mac 执行权。它尚未实现设备同步或通知中继。

## 本地验证

安装稳定版 Rust，在仓库根目录运行

```sh
cargo test --locked --manifest-path devkey/Cargo.toml
cargo test --locked --manifest-path devkey/desktop/Cargo.toml --lib
cargo test --locked --manifest-path phone/Cargo.toml --lib
cargo test --locked --manifest-path cloud/Cargo.toml
cargo test --locked --manifest-path gateway/Cargo.toml
cargo test --locked --manifest-path xtask/Cargo.toml
cargo test --locked --offline --manifest-path deploy/Cargo.toml
cargo test --locked --manifest-path deploy/admin/Cargo.toml
cargo test --locked --manifest-path deploy/tunnel/Cargo.toml
```

测试使用隔离的模拟执行器，不需要管理员权限或 iPhone。若已安装 Codex CLI（CI 使用 0.177.3），可运行下列独立测试。它使用临时用户目录，通过 Codex app-server 的一次性线程启动 MCP 子进程，分别检查 Mac 权限服务的 18 个工具、测试网关的 7 个工具和部署查询的 1 个工具。覆盖一次本机网关校验、一次审批下的两次模拟重启与回执找回、三轮模拟 HTTPS 代理切换与旧恢复请求拒绝、外部模型列表的拒绝路径和 DNS、HTTP、HTTPS、SOCKS、VPN 各五种模拟场景，共 25 项，涵盖拒绝、执行后结束、执行中撤销、连续三轮和轮次间撤销。审批由临时密钥模拟，通过加密 HTTP 桥送达。测试检查未批准时拒绝执行、相同调用不重复执行、撤销后恢复模拟配置。全程不调用模型，不使用个人 Codex 会话。

```sh
cargo test --locked --manifest-path devkey/Cargo.toml --test codex -- --ignored --nocapture
```

已安装独立签名和公证的系统版后，可以先做[真实网络验收前的只读预检](docs/system-network.md#先做只读预检)。它会核对应用摘要、服务策略及目标初始状态，代理场景另检查同一服务的其他代理设置。此项不发起审批，不要求修改系统设置。

首次配对可先[让 iPhone 只拒绝一条申请](docs/paired.md#首次配对只拒绝一次)，核对 Mac 收到拒绝且模拟执行尝试为零。也可[在 Mac 锁屏后只拒绝一次](docs/paired.md#锁屏后只拒绝一次)，由本人解锁查看结果。

已配对真机时，可按[手机撤销与 Mac 唤醒联调](docs/paired.md)使用隔离的 Codex 配置分别验证手机撤销和睡眠后的自动恢复。两轮均只使用预览服务。服务检测到睡眠后会撤销原有授权，恢复成功后需重新申请。已在隔离 Mac 安装公证版并配对系统服务的测试人员，还可以运行[真实网络变更与恢复验收](docs/system-network.md)。

### 命令行预览

如果不使用桌面后台注册，可选择手动启动。先准备两个不同的 P-256 公钥（未压缩 SEC1 点，各自用标准 Base64 编码）。

```sh
cd devkey
cargo build --locked
./target/debug/devkey init MyProject 'READER_PUBLIC_KEY.APPROVER_PUBLIC_KEY'
./target/debug/devkey serve
```

在其他终端进入同一目录，分别运行 `./target/debug/devkey pairing`、`./target/debug/devkey bridge` 和 `cargo run --locked --manifest-path desktop/Cargo.toml`。桥接服务只监听本机的 `127.0.0.1:8791`，对外只需通过 HTTPS 转发 `POST /devkey/v2`。

在装有 Xcode 和 Native Shell 0.9 的 Mac 上，按 [Apple 构建与验收](docs/apple.md) 生成 Mac 应用和 iOS 测试包。真机安装前可先运行[本机签名预检](docs/apple.md#本机签名预检)，检查开发身份、描述文件和目标设备。需要在终端安装时，按[真机安装说明](docs/apple.md#从终端安装到指定-iphone)设置开发签名后运行 `cargo run --locked --manifest-path xtask/Cargo.toml -- ios-install`。核对设备后再确认，同标识应用可能被覆盖。已有配对时优先使用 [ios-upgrade 核对旧开发包后升级](docs/apple.md#核对旧开发包后升级)，提前检查钥匙串访问组是否一致。安装后[核对开发包编号](docs/apple.md#核对开发包编号)，尤其是安装回执丢失时。使用启用设备密码和生物识别的 iPhone，把「复制配对公钥」得到的整段文本作为上面 init 的第二个参数。手机输入桥接域名和 pairing 的完整输出，刷新后自动保存已验证的配对信息。详见[加密配对、Cloudflare Tunnel 和 v1 升级](docs/bridge.md)。

在 devkey 目录执行 `./target/debug/devkey codex-config`，将[绑定配置](docs/codex.md#绑定本机授权服务)合并到 ~/.codex/config.toml，选择[本地插件](docs/codex-plugin.md)或把[操作说明](devkey/codex/AGENTS.example.md)合并到测试项目中。一次申请等待 120 秒。单次许可须在 60 秒内开始。服务重启的会话许可最多 30 分钟或 10 次，网络多轮许可从批准起共用 300 秒。重复的调用编号返回原结果，失败也扣减次数。完成后[按申请编号结束任务](docs/codex.md#按编号结束任务)，核对结束回执。连接断开会清理该会话。执行 `devkey stop` 终止所有授权，需重启服务恢复。

## 部署边界

系统模式支持[受限网络测试](docs/network.md)，管理员可[离线更新目标并审查回滚差异](docs/install.md#单独更新系统网络目标)。系统模式也允许对管理员配置的一个 `devkey.test.*` 服务执行固定的 launchctl 操作，不接受任意 shell 命令。服务的二进制、配置、脚本和加载路径都必须由管理员控制。后台服务通过 SMAppService 注册。正式发布前仍需完成签名与公证、升级和卸载实测、实机权限验证和安全审计。macOS 自身要求的系统扩展、隐私及 VPN 授权仍需按系统提示完成。

独立部署可用 [Rust 离线工具](deploy/README.md#按设备生成配置)为一台或多台 Mac 分别生成隧道配置，按需加入账号 Worker 和 WAF 规则草案。管理员可从计划[生成账号站点链接或二维码](deploy/admin/README.md#离线分享站点地址)，iPhone 离线核对后仅填入域名。用同一组参数运行 check 可检查端口、主机、文件权限和配置变更。使用单桥私有套接字计划时，可用 [devkey-tunnel check --json](deploy/tunnel/README.md#离线排查凭据) 离线定位凭据和文件权限问题。工具配合验证包内的预编译账号服务使用，默认关闭注册，不会创建远程资源。

可直接使用[预编译账号服务包](cloud/README.md#直接使用预编译包)。从源码独立部署注册服务时，在 `cloud/` 内复制 `wrangler.example.toml` 为 `wrangler.toml`，配置独立 D1 数据库、HTTPS 域名及对应的 AUDIENCE，配置 AUTH_LIMIT 绑定，应用 [迁移](cloud/migrations) 并配置 Worker 自定义域名。使用 Rust wasm32-unknown-unknown 目标和 worker-build 构建。公开注册前应先配置限流、账号恢复和滥用防护。不要提交部署凭据、签名证书或个人配置。

[交付验证清单](docs/acceptance.md)记录实机验证、部署和 ShipKey 功能迁移的进度。
