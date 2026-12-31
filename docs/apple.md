# Apple 构建与验收

在 Apple Silicon Mac 上使用完整 Xcode 和稳定版 Rust。macOS 客户端最低目标为 macOS 14。iOS 打包使用 [Native Shell 0.9](https://github.com/longbridge/nsh/tree/v0.9.0)，请先确认 `nsh --version` 与项目版本一致。所有命令在仓库根目录、普通用户账户执行。

```sh
xcodebuild -version
rustup target add aarch64-apple-darwin aarch64-apple-ios aarch64-apple-ios-sim
cargo test --locked --manifest-path xtask/Cargo.toml
cargo run --locked --manifest-path xtask/Cargo.toml -- mac
```

## 按测试目标预检

预检适用于 Mac 本地源码构建。若使用完整预览包，请进入 DevKey/source。使用可信的 Xcode、Rust 和 PATH 中的工具。下面四条命令彼此独立，按目标选择一条。首次运行时 Cargo 会下载依赖并编译检查工具。若连 Rust 或 Xcode 基础工具都未装好，请先完成本文开头的准备。

```sh
cargo run --quiet --locked --manifest-path xtask/Cargo.toml -- preflight preview
cargo run --quiet --locked --manifest-path xtask/Cargo.toml -- preflight simulator
cargo run --quiet --locked --manifest-path xtask/Cargo.toml -- preflight iphone
cargo run --quiet --locked --manifest-path xtask/Cargo.toml -- preflight release
```

| 目标 | 除 Mac、Xcode、SDK 和 Rust 目标库之外的检查 | 通过后可选择的构建命令 |
| --- | --- | --- |
| preview | 无需 Apple 证书、手机或 Native Shell CLI | mac |
| simulator | Native Shell 0.9.0 及可用的 iPhone 模拟器。不要求已启动 | ios-simulator |
| iphone | Native Shell 0.9.0、开发签名、有效描述文件、团队及目标设备。用 Xcode 的 xcdevice 核实同一台真机可用 | ios |
| release | 核对团队、唯一有效的 Developer ID Application 身份、notarytool 和 stapler | mac-release |

- 命令输出 JSON。退出码 0 且 passed 为 true 时，next 给出后续命令名。退出码 2 表示有缺项，按各检查的 action 处理。命令不会自动启动下一步。返回 1 或 Cargo 自身报错时请先核对参数及工具链。
- 真机测试请按下文「iPhone 真机」设置全部五项环境变量，使用 Apple Development 身份并连接解锁手机。已有 ios-check 仍支持不指定设备的检查和分发签名。预检通过不代表已安装或 Face ID 可用。release 使用[正式发行指南](release.md)中的 DEVKEY_APPLE_TEAM_ID 和 DEVKEY_MAC_IDENTITY，仅检查公证工具的可用性，不登录公证服务，也不验证凭据或票据。
- 预检不签名，不安装或启动服务，不更改网络。报告仅列检查项、布尔结果、固定操作提示与构建命令名，不输出身份、路径、设备编号、设备名或原始工具输出。若分享诊断，只分享 JSON。不要分享环境变量、钥匙串内容、描述文件或终端历史。

## 锁屏期间预构建

当 Codex 只需要确认 **DevKey 能否编译和组装** 时，可以先运行预构建。普通构建用户必须已登录，Mac 需要保持唤醒。请用自己信任的源码和本机工具链。这里会实际编译，首次运行可能下载依赖、执行构建脚本并占用较多磁盘空间。第一次请在机器旁完成 Xcode 初始化和依赖准备。此功能不改变锁屏、钥匙串或睡眠策略。

按目标运行其中一条命令。在完整预览包中先进入 DevKey/source。

```sh
cargo run --locked --manifest-path xtask/Cargo.toml -- prebuild mac
cargo run --locked --manifest-path xtask/Cargo.toml -- prebuild iphone
```

| 目标 | 实际执行 | 本人准备签名时 |
| --- | --- | --- |
| mac | 用正式构建相同的 release 模式编译 ARM64 助手和桌面程序，组装临时应用并检查 plist、启动项和两份可执行文件架构 | 运行 `preflight release`，通过后按[发布指南](release.md)单独运行 `mac-release` |
| iphone | 用 Native Shell 0.9.0 编译真机目标，核对平台、Bundle ID、配对链接、Face ID 说明、ARM64 架构及无预置描述文件或开发包编号 | 开发测试时连接目标设备，运行 `preflight iphone`，通过后按[真机步骤](#iphone-真机)单独运行 `ios` |

预构建不需要签名身份、开发者团队、描述文件或连接真机。iPhone 默认使用 `dev.devkey.phone`，可以显式设置公开的 `DEVKEY_IOS_ID` 匹配日后打包的标识。xtask 不查找签名身份，不调用应用签名、安装、公证或上传步骤。Apple 链接器可能为二进制添加临时签名。xtask 启动编译及检查子进程时移除 `DEVKEY_*` 变量并关闭标准输入。其他环境变量仍可能被工具读取，请勿在构建环境存放密码。编译器和第三方工具的日志可能包含本地路径。

成功时退出码为 0，末行包含 `prebuild mac passed` 或 `prebuild iphone passed`。编译与结构检查使用独立临时目录，正常完成或返回错误时清理。强制终止、断电或目录被替换时可能残留 `devkey-prebuild-*` 目录，里面的文件不可安装或发布。预构建不产生 dist 交付包。Cargo 和 Native Shell 可保留编译缓存，正式构建时仍会在新目录中按当前源码和配置重新执行构建、签名检查与打包。请确保源码、缓存和构建工具均由受信任的用户管理。工具链、配置或源码变化时可能重新编译。

下面是一条给本机 Codex 的示例指令。

> 只在已核对的 DevKey 源码中运行 prebuild mac，报告编译和结构检查结果。遇到密码或钥匙串提示就停下，不要执行签名、安装、送审或桌面操作。

**锁屏实测**　先在保持唤醒且已登录的开发机执行一次预构建，再由本人锁屏，从已在运行的同一用户构建进程重复。记录命令、退出码和是否出现交互提示。保持锁屏时不要访问桌面或执行签名。恢复后确认没有新增 dist 包，再按需要核对[签名身份与控制台](#一次排查锁屏和打包中断)。CI 使用不可用的签名配置，不能证明特定 Mac 锁屏时的睡眠、网络和工具链行为。

## 检查其他 Xcode 工程

适合把「代码能否编译」与「能否用开发者身份签名」分开。开发机需为已登录、保持唤醒的 Apple Silicon Mac，使用系统选定的完整 Xcode。首次请在机器旁完成工具链初始化、包依赖准备与一次正常构建，核实共享 Scheme 确实包含要检查的目标。请勿用 sudo。

**只对受信任的工程执行。** Scheme、构建脚本、插件、宏和依赖仍能以构建用户身份执行代码、访问网络或调用其他签名与发布工具。先检查这些步骤，尤其是自定义的签名和上传脚本。工具没有沙箱，也无法保证没有系统交互。若工程仍需访问钥匙串，暂停任务并由本人处理。

核对独立 Apple Silicon 工具包后，在解压目录运行以下命令之一。使用实际的工程路径和 Scheme。若使用 CocoaPods 等工作区，请指向包含项目的 xcworkspace。

```sh
./devkey-xcode-check mac "$HOME/Projects/My App/My App.xcodeproj" "My App"
./devkey-xcode-check iphone "$HOME/Projects/Phone/Phone.xcworkspace" "Phone"
```

从源码运行时，在 DevKey 源码根目录执行以下命令。将最后三个参数换成自己的构建目标、工程和 Scheme。

```sh
cargo run --locked --manifest-path xtask/Cargo.toml --example devkey-xcode-check -- \
  mac "$HOME/Projects/My App/My App.xcodeproj" "My App"
```

工具直接运行 /usr/bin/xcodebuild，使用 Debug、arm64、通用 macOS 或通用 iOS 设备目标和 `CODE_SIGNING_ALLOWED=NO`，默认请求 build。无需连接 iPhone。工具不请求安装、运行、归档或导出，不修改正式签名设置，成功也不能证明签名、权限或界面可用。系统链接器仍可能产生临时签名。

- 每次使用新的私有 DerivedData 目录。正常退出和编译错误时清理，不保留可安装包。强制终止或文件异常时，临时目录可能残留 devkey-prebuild-*。工程自定义输出、Xcode 元数据和共享缓存可能写在目录之外。
- 子进程只继承 HOME、USER、LOGNAME 和 TMPDIR，使用固定系统 PATH，关闭标准输入与 Git 终端询问。不会传递 DEVKEY_*、XCODE_XCCONFIG_FILE 或自定义工具链环境。限制自动解析和更新包依赖，仍可能下载已固定的版本。依赖私有环境或自定义 PATH 的构建可能失败。
- 退出码 0 表示 Xcode 返回成功且临时目录已清理。1 表示参数、平台、用户或工程无效。2 表示构建失败。3 表示超过 30 分钟，已请求停止 xcodebuild，请核对是否还有独立构建进程。4 表示工具启动、进程管理或临时目录异常。不要自动重试或接续签名。
- 默认隐藏 Xcode 输出。需要排错时本人可在私有终端末尾加 `--show-log` 再运行一次。日志可能包含源码、证书名称或私有路径，不要粘贴到公共渠道。

### 锁屏时预编译测试目标

普通 build 可以跳过仅用于测试的代码。若 Codex 正在修改 XCTest 或 UI 测试，请先确认共享 Scheme 的 Test 动作已勾选预期目标，核实测试计划与脚本，再在实际构建机上执行一次。通过 A 的屏幕共享窗口操作 B 时，请暂停输入、截图和录制。可以用 B 上已登录用户的独立构建进程做这一步，无需操作锁屏窗口。

```sh
./devkey-xcode-check mac "$HOME/Projects/My App/My App.xcodeproj" "My App" --build-tests
./devkey-xcode-check iphone "$HOME/Projects/Phone/Phone.xcworkspace" "Phone" --build-tests
```

此选项只将 Xcode 动作改为 `build-for-testing`。不请求启动应用、运行测试或操作桌面。Debug、arm64 和关闭代码签名的设置保持不变。工程的自定义构建脚本仍会执行，请先审查。本人需要查看编译日志时，可在最后加 `--show-log`。

- 退出码 0 要求 Xcode 成功，并且本次临时 DerivedData/Build/Products 顶层至少有一份可识别的 .xctestrun 列出启用的 .xctest 目标。仅检查清单，不读取清单指向的路径。输出不包含目标名称。清理后不保留可执行的测试产物。
- 若 Xcode 成功但无法确认测试目标，返回 5。检查 Scheme、测试计划、默认构建位置和清单格式。只支持不超过 8 MiB 的普通单链接文件以及顶层目标或 TestConfigurations 格式。Xcode 自身报错仍返回 2。
- 即使返回 0，也要单独确认所需测试都在计划内。签名、测试通过与 UI 可用性均未验证。UI 测试需[本人恢复原会话并复查](remote-desktop.md#解锁后复查是否重锁)，再按原流程运行。使用真机、需要签名的扩展或自定义脚本可能仍需交互。

给本机 Codex 的示例指令如下。

> 仅在我已核对的工程和 Scheme 上运行一次 devkey-xcode-check，添加 --build-tests，使用默认日志设置。报告退出码和目标。不要重试、签名、安装、输入密码或启动应用。

真机验收时，先在桌面可用时基准测试，再由本人锁屏，用同一用户的后台任务重复。确认未触发签名或登录提示、没有输出待安装包，并单独验证原来的正式签名流程。用测试分支在仅用于测试的源码中临时加入一个编译错误，核实普通构建通过而 --build-tests 失败。恢复该文件后再复查。

## 解锁后归档其他 Xcode 工程

适合已能在 Xcode 中生成签名归档、且仅有一个主应用的 macOS 或 iPhone 项目。使用独立的 Apple Silicon 工具包中的 `devkey-xcode-archive`。**运行命令即同意 Xcode 按工程 Release 配置构建并签名一次**。如果桌面和文件已经可用，就会直接继续。仅需无签名预编译时使用上面的 `devkey-xcode-check`。

若日常签名使用构建账户的默认文件，可直接按[默认文件等候步骤](#使用默认文件等待本人解锁后签名)操作。下方示例使用单独指定的文件。

### 首次在场配置

1. 在已登录且保持唤醒的 Apple Silicon Mac 上，使用实际构建账户。审核共享 Scheme、Release 设置、依赖、插件和构建脚本，确认没有自动上传或安装步骤。这里只支持通用 macOS 或 iOS 设备目标，要求工程中已有 Release 配置。工程代码可访问当前账户的文件和网络。
2. 在 Xcode 核对实际归档证书的完整名称、主应用 Bundle ID、开发团队和描述文件。尤其注意归档证书与导出证书可能不同。使用 --wait-desktop 时按[独立签名钥匙串](#使用独立签名钥匙串)准备工程所在目录之外的私有文件。确保 Xcode 已可使用该身份。工具只检查这个文件，**不会更改 Xcode 的证书选择、钥匙串搜索列表或项目设置**。
3. 选择本用户拥有、组和其他用户不可写的现有输出目录，建议使用源码目录之外的私有目录。指定全新的绝对路径，已有文件、目录或符号链接都会被拒绝。下面以工具包目录为起点，替换示例路径和身份。不要在命令或环境变量里放密码。

```sh
mkdir -p -m 700 "$HOME/DevKeyArchives"
export DEVKEY_SIGNING_KEYCHAIN="$HOME/Library/Keychains/DevKeyBuild.keychain-db"

# macOS 项目
export DEVKEY_MAC_IDENTITY="Developer ID Application: Example (TEAM000001)"
./devkey-xcode-archive mac "$HOME/Projects/My App/My App.xcodeproj" \
  "My App" com.example.myapp "$HOME/DevKeyArchives/Mac-001.xcarchive" --wait-desktop

# iPhone 工作区
export DEVKEY_IOS_IDENTITY="Apple Development: Example (ABC1234567)"
./devkey-xcode-archive iphone "$HOME/Projects/Phone/Phone.xcworkspace" \
  "Phone" com.example.phone "$HOME/DevKeyArchives/Phone-001.xcarchive" --wait-desktop
```

从源码运行时，在 DevKey 源码根目录把上面的 `./devkey-xcode-archive` 换为 `cargo run --locked --manifest-path xtask/Cargo.toml --example devkey-xcode-archive --`，后面的参数不变。

### 等候、验签与恢复

- 最多等 120 秒。看到 `screen=locked`，先暂停 Agent 输入和截屏，使用[屏幕共享或 iPhone 上的 Screens](remote-desktop.md#从-devkey-打开-screens)回到原账户完成 macOS 认证。看到 `signingKeychain=locked`，在「钥匙串访问」解锁指定文件。保持远控连接以处理系统私钥提示。
- 两项连续至少 2 秒满足后查询一次唯一匹配的签名身份，再运行一次系统 `xcodebuild archive`。专用工具不先编译 Debug。归档最多 30 分钟，构建输出默认隐藏。沿用上方无签名检查的环境限制和依赖更新限制。工具没有 MCP 执行入口，不使用管理员权限，不主动导出、安装、公证或上传。
- 工具在私有临时目录中构建，监测原桌面和文件，每约 250 毫秒采样。观察到重锁、切换会话、文件替换、明显休眠或采样超时会停止，尝试终止当前直接子进程。短暂变化可能落在采样间隔内。已发生的签名无法撤销，独立脚本和其他 Xcode 进程可能继续。仅检查工程或工作区入口文件的标识和内容，其他源码、子项目、Scheme、缓存和依赖须由本人全程保持可信且独占。
- 保存前检查归档路径、主应用标识、平台、严格签名和主应用证书指纹。Xcode 自行选择签名身份，只有签名后才可确认结果。相同证书也可能存在于其他钥匙串。指纹匹配不能证明私钥来自哪一份文件。归档检查不替代授权项、嵌套组件身份、描述文件、导出或发布审核。
- 退出码 0 表示已保存并清理临时目录。1 表示参数、输入路径或运行条件无效。2 表示未确认完成。出现错误或中断，请先检查构建进程、输出位置和可能残留的 `devkey-prebuild-*` 目录。清理异常时归档可能已经保存。不要自动重试。单独在 Xcode Organizer 核对结果后再决定是否导出。

**真机验收**　用可信测试工程与独立测试钥匙串，分别保持其中一项锁定、解锁两项、处理中途私钥提示、签名时断开远控、创建同名输出。核对成功时的主应用签名和原工程设置，失败时确认无覆盖或重复提交。对开发身份、发布身份和有嵌套扩展的工程分别验证。

## 使用独立签名钥匙串

尚未指定独立文件时，可先[观察默认文件钥匙串和桌面](remote-desktop.md#打包时观察默认文件钥匙串)。按原流程打包，在另一个终端运行 `./devkey-lock-check watch-default 300`，对照两项读数与签名报错时间。

如果希望把构建身份和个人登录钥匙串分开，可在受信的构建账号中准备一个专用的本地文件钥匙串。只放入此次发布需要的证书与配套私钥，并通过「钥匙串访问」核对访问权限。仅对已审查的代码运行签名作业。不要把私钥导出到仓库，不要给所有应用开放私钥访问。此设置适用于 DevKey 的 xtask，其他项目和 Xcode 不会自动采用。

1. 选择真实的钥匙串文件，替换下面示例中的文件名。请用构建用户拥有、仅本人可读写、位于仓库外的普通文件绝对路径。不要使用符号链接或多重硬链接。不要设置密码环境变量。首次授权请本人在原 Mac 用户会话中完成。
2. 按目标配置已有的 Team ID、完整签名身份等变量。保持预检和构建在同一受信环境。按需执行对应预检。

```sh
export DEVKEY_SIGNING_KEYCHAIN="$HOME/Library/Keychains/DevKeyBuild.keychain-db"
cargo run --quiet --locked --manifest-path xtask/Cargo.toml -- signing-status
cargo run --quiet --locked --manifest-path xtask/Cargo.toml -- preflight release
```

iPhone 开发包将上方的 release 换为 iphone。只核对描述文件和身份时可运行 ios-check。通过预检后按下文构建 iPhone 包或按[发布步骤](release.md)运行 mac-release。

- 指定文件后，身份查询和 codesign 使用同一个路径，按完整名称选出唯一的有效证书指纹。文件不可用、身份缺失或重复时停止，不自动改用个人钥匙串。查询签名身份前后和每次签名前检查该文件是否解锁。若查询期间重新锁定且复查时仍锁定，会在打包前停止。在同一次构建中检查文件归属、权限、设备号和文件编号。安装确认时再次核对。它不能检测所有原地内容变更，仍需使用受信的构建目录和用户。
- 预检不会签名。找到身份无法证明锁屏时可无交互使用私钥。工具不解锁钥匙串，不修改默认钥匙串、搜索列表或访问控制。系统仍负责证书信任、私钥授权和时间戳服务。应用自身的钥匙串权限和公证配置保持独立。
- 这项设置适用于 mac-release、ios、ios-check、ios-install、ios-upgrade 和对应的签名预检。Mac 临时签名预览和模拟器不需要它。结束后运行 `unset DEVKEY_SIGNING_KEYCHAIN`，后续命令将使用系统原有的身份搜索范围。空字符串会按无效路径拒绝。

### 单独检查签名钥匙串状态

在构建用户的同一个终端运行上面的 signing-status。该命令仅检查 DEVKEY_SIGNING_KEYCHAIN 指定的本地文件，不需要提供 Team ID 或连接 iPhone。不会列出身份或条目，不要求输入密码。返回的 signingTested 固定为 false。

| signingKeychain | 退出码 | 怎么处理 |
| --- | --- | --- |
| unlocked | 0 | 文件报告已解锁。继续核对身份和描述文件。私钥仍可能单独要求授权 |
| locked | 2 | 在原构建用户的桌面打开「钥匙串访问」，核对并手动解锁该文件。重新运行预检 |
| unavailable | 2 | 无法确认状态或系统实际打开的文件。核对当前会话、文件格式和实际数据库路径 |
| invalid | 2 | 检查绝对路径、文件权限、归属和文件是否被替换 |
| notSelected | 2 | 未配置独立文件。此结果无法说明默认钥匙串的状态，不影响使用系统搜索列表构建 |

构建脚本应同时检查退出码和状态。其他非零退出码表示命令未能正常完成。不要将密码交给代理或写入环境变量。需要远程登录时按[屏幕共享说明](remote-desktop.md#连接并解锁)回到原会话。只解锁桌面可能仍需另外解锁独立文件。

指定独立文件后，preflight release 和 preflight iphone 会列出 signing-keychain。若失败，先处理此项，重新运行预检后再看开发者身份。xtask 查询身份前、编译后每次调用签名程序前均会重新检查，发现锁定、状态不明或文件变化时停止。检查与签名之间仍可能发生锁定。此机制仅覆盖由 DevKey 构建工具直接启动的签名步骤，不会接管其他项目的 Xcode 构建。

如果仅在桌面锁屏期间失败，可在打包用户的终端沿用相同的 DEVKEY_SIGNING_KEYCHAIN，用 [observe-signing 比较三个时点的文件状态](remote-desktop.md#比较锁屏前后的签名钥匙串)。此命令不查询证书，也不会使用私钥。

### 解锁指定钥匙串后自动继续打包

适合已经核对过签名配置、希望在 Mac 锁屏期间开始编译 DevKey 的用户。**启动这条命令即同意按配置签名打包。** 文件如果已经解锁，等待条件很快就会满足，桌面可以仍在锁屏。想先看状态或逐项确认，请使用上面的 `signing-status` 或 [prebuild](#锁屏期间预构建)。

在 Apple Silicon Mac 上使用可信的独立检出目录。先在本人在场时完成对应的签名预检，再在同一个构建账户中设置 [DEVKEY_SIGNING_KEYCHAIN](#使用独立签名钥匙串) 与目标的签名配置。iPhone 开发包需要 Apple Development 身份和匹配的描述文件。Mac 发布候选包需要 Developer ID Application 身份。等待期间不要让其他任务修改源码、配置、描述文件或编译缓存。工具不会把源码固定到某个提交。

在源码根目录按目标选一条执行。

```sh
# iPhone 开发或分发包，不安装
cargo run --locked --manifest-path xtask/Cargo.toml -- ios --wait-keychain

# Mac 发布候选包，不提交公证
cargo run --locked --manifest-path xtask/Cargo.toml -- mac-release --wait-keychain
```

1. 程序先记录指定文件的路径和文件标识，在私有临时目录中预构建，检查应用结构并清理临时包。这一步不使用开发者私钥。只保留常规编译缓存。
2. 看到 `Waiting up to 120s` 后，如文件锁定，请本人通过[屏幕共享回到原账户](remote-desktop.md#连接并解锁)，在「钥匙串访问」解锁指定文件。Mac 桌面与文件可能分别锁定。无需向 Codex 提供密码。想取消时在原终端按 Control-C。
3. 每约半秒检查一次，连续至少 2 秒报告解锁后，原命令继续执行常规签名配置与身份检查，在新目录从当前源码构建、签名并验包。系统仍可能要求本人确认私钥访问。以最终命令退出码和验包结果为准，不能将 `prebuild ... passed` 当作打包成功。

等待上限从预构建结束后开始计时，包含休眠。重新锁定会清零稳定时长。文件被替换、权限变化、采样间隔超过 2 秒、状态不可用或等待超时均停止，不会自动改用其他文件。尚未返回的系统调用可能延迟退出。恢复打包后的身份检查或签名前复查若发现重锁，按原有规则停止，不再进入等待。不会重试失败的签名、续接旧的失败任务、自动安装、上传或修改钥匙串设置。Mac 辅助程序与主应用各有一次独立签名。

**在场验收**　选用测试用独立文件，在本人可操作 Mac 时锁定该文件，运行一条命令。先确认等待阶段没有身份查询或签名，再本人解锁，检查新包和签名。另做一次保持锁定的超时演练，确认没有新签名包。测试中不要锁定正在用于其他任务的钥匙串。去掉 `--wait-keychain` 即恢复普通打包流程。

### 等候原桌面和钥匙串后打包

如果签名时可能弹出私钥确认框，使用 `--wait-desktop`。**启动即同意按当前配置打包和签名。** 两项条件已经满足时，无需再次授权就会继续。只想编译时请使用 [prebuild](#锁屏期间预构建)。不要将这条命令放入无人审核的 Agent 自动重试流程。

请在保持唤醒的 Apple Silicon Mac 上，用已登录本机桌面的普通构建账户运行。桌面可以锁定。按[独立签名钥匙串](#使用独立签名钥匙串)设置仓库外、仅本人读写的 `DEVKEY_SIGNING_KEYCHAIN`，配置相应证书及所需描述文件并完成预检。全程独占可信源码目录、配置和构建缓存。程序会重新读取它们，不会冻结启动时的源码。

在源码根目录选择一条命令。

```sh
# iPhone 包
cargo run --locked --manifest-path xtask/Cargo.toml -- ios --wait-desktop

# Mac 发布候选包
cargo run --locked --manifest-path xtask/Cargo.toml -- mac-release --wait-desktop
```

1. 程序记录原桌面会话和文件标识。预构建完成并清理临时包后，开始最多 120 秒的等候。按 Control-C 可取消。
2. 看到 `screen=locked` 时，暂停 Agent 的输入和截屏，在 Mac 前或[通过 Screens](remote-desktop.md#从-devkey-打开-screens)回到同一会话，由本人在 macOS 完成认证。看到 `signingKeychain=locked` 时，还要在「钥匙串访问」手动解锁指定文件。切勿把密码交给 DevKey 或 Agent。
3. 每约半秒检查一次。连续至少 2 秒同时报告 `screen=noLockSignal` 和 `signingKeychain=unlocked` 后，原命令自动检查身份、重新构建、签名并验包。请保持远控连接，直到处理完系统可能弹出的私钥提示并检查最终结果。命令不会安装、上传或提交公证。

等待时任一项重锁会重新计时。切换会话、检测到明显休眠、文件被替换、采样中断或等待超时会停止。系统调用可能延迟退出。继续打包后，工具会在身份查询与每次签名前后复查，并在查询和签名期间采样桌面。发现重锁即视为失败，未开始的下一步不会继续，已启动的工具可能运行到结束，已经发生的签名无法撤销。请丢弃失败产物，人工复核后再决定是否重跑。采样有间隔，无法保证发现所有瞬时变化，也不能证明私钥可访问或桌面可操作。

**在场验收**　用独立测试钥匙串，分别只解锁桌面、只解锁文件，确认均未开始签名。两项满足后检查签名和包。另测断开远控后重锁、切换用户和超时。Mac 辅助程序签名期间观察到桌面重锁时，应报告失败并停止主应用签名。若只有钥匙串需要等待，可改用上面的 `--wait-keychain`。--wait-keychain、--wait-desktop 和 --wait-default-desktop 三个选项互斥。

### 使用默认文件等待本人解锁后签名

适用于签名身份已经在构建账户默认文件钥匙串中的情况。可直接用现有文件，无需为 DevKey 另建钥匙串。默认文件通常是登录钥匙串，具体由构建用户的系统设置决定。先在实际构建机确认项目、证书和私钥，另请核对[归档前提](#首次在场配置)或 [DevKey 签名预检](#按测试目标预检)。数据保护钥匙串、默认文件之外的身份、无法独占读取的文件均不适用。

**运行归档或打包命令即同意执行本次构建和签名。** 桌面和文件已就绪时，程序会直接进入后续步骤。仅需检查身份时，只执行下方第一组命令。先在构建账户的专用终端操作，不要提交身份、密码或私钥到仓库。

```sh
# macOS 项目示例。请替换为实际的完整证书名称
unset DEVKEY_SIGNING_KEYCHAIN
export DEVKEY_MAC_IDENTITY="Developer ID Application: Example (TEAM000001)"
./devkey-signing-check diagnose mac --default-file
```

核对 `keychainSource=defaultFile` 和 `identity=visible`。iPhone 身份用 DEVKEY_IOS_IDENTITY，核对时目标写 ios。若身份只在其他文件中，请使用独立文件流程。即使 DEVKEY_SIGNING_KEYCHAIN 是空字符串也与此选项冲突。请勿更改系统默认文件、放宽访问控制或将密码交给 Agent。

**其他 Xcode 工程**　从 Apple Silicon 工具包目录运行。按工程实际情况替换路径、共享 Scheme、主应用 Bundle ID。输出必须是全新的归档路径，父目录需已存在且安全。工作区也可以使用 .xcworkspace，iPhone 目标写 iphone。

```sh
mkdir -p -m 700 "$HOME/DevKeyArchives"
./devkey-xcode-archive mac "$HOME/Projects/My App/My App.xcodeproj" \
  "My App" com.example.myapp "$HOME/DevKeyArchives/Mac-002.xcarchive" --wait-default-desktop
```

**DevKey 自身**　在源码根目录完成各自的团队、身份和描述文件配置后，选一条运行。iPhone 只打包，不安装或升级。Mac 只生成发布候选包。

```sh
cargo run --locked --manifest-path xtask/Cargo.toml -- ios --wait-default-desktop
cargo run --locked --manifest-path xtask/Cargo.toml -- mac-release --wait-default-desktop
```

1. 工具固定原控制台会话及系统报告的默认文件。文件须由当前用户独占、可读，位于源码目录之外，不能是符号链接或多重硬链接。只接受这一个文件。DevKey 自身先无签名预构建，外部工程直接开始等候。
2. 最多等 120 秒。看到 `screen=locked` 时，先暂停 Agent 键鼠、截屏和录制，[从 iPhone 或另一台 Mac 回到原桌面](remote-desktop.md#连接并解锁)。若 `signingKeychain=locked` 仍未消失，需本人在原账户处理钥匙串锁定。两项同时满足至少 2 秒后自动继续。保持远控连接直至确认构建结果，以便处理系统私钥提示。
3. 只在启动时选中的文件内核对完整身份。DevKey 自身签名显式指定此文件。外部工程沿用 Xcode 原签名配置，工具核对归档主应用的证书与身份是否匹配，无法证明 Xcode 使用了哪份私钥副本。
4. 检测到默认选择改变、文件替换或会话切换时停止。签名阶段发现重锁时按失败处理。DevKey 自身在身份查询与签名前后复查文件，外部工程在归档和验签中周期复查。采样间隔内短暂变化可能漏检。已发生的签名不能撤销，请人工复核失败产物和进程，不自动重试。

**真机验收**　先使用隔离测试账户和已授权的开发身份。分别测试只锁桌面、只锁默认文件、两者都锁、远程解锁后保留连接和断开后重锁。确认原账户、系统提示、最终签名和归档位置。工具不会替你解锁、保存密码、修改默认文件或更改私钥访问控制。

### 其他项目打包前检查

在 Apple Silicon Mac 上使用已核对的 devkey-lock-check，无需编译 DevKey 源码。把下面的检查放在自己的构建脚本中，按实际安装位置和独立钥匙串路径调整。紧邻签名步骤执行可缩短检查后再次锁定的时间窗口。

```sh
export DEVKEY_SIGNING_KEYCHAIN="$HOME/Library/Keychains/DevKeyBuild.keychain-db"
"$HOME/Tools/DevKey/devkey-lock-check" signing-status || exit 1
# 从这里继续项目已有的签名步骤
```

若希望在**尚未开始签名**时等候本人解锁，可把上述 `signing-status` 一行换成 `"$HOME/Tools/DevKey/devkey-lock-check" wait-signing 120 || exit 1`，下一行保留项目原先的签名命令。需要确认身份时改用[等候并核对身份](#等待解锁并核对签名身份)。这些检查不会接管已经启动的 Xcode 或恢复此前失败的签名。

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

若担心断开屏幕共享后再次锁定，可以使用 `./devkey-lock-check wait-signing-review 120 --recheck`，或给下方 Codex 调用加上 `"recheck":true`。[额外复查 15 秒](remote-desktop.md#断开远控时复查桌面和钥匙串)时遇到桌面或文件重锁会立即停止。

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

从源码独立编译可执行 `cargo build --locked --manifest-path xtask/Cargo.toml --example devkey-signing-check`，默认产物为 `xtask/target/debug/examples/devkey-signing-check`。安装时单独放到受信工具目录。升级前核对同提交构件及摘要并替换旧文件，卸载时移除该可执行文件和相关脚本调用即可，无后台服务或账号数据。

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

在源码根目录可用 `cargo build --locked --manifest-path xtask/Cargo.toml --example devkey-signing-trial` 构建。若未设置 `CARGO_TARGET_DIR`，将上面的命令路径改为 `./xtask/target/debug/examples/devkey-signing-trial`。独立预览工具包已包含此命令。

### 等待解锁并核对签名身份

打包遇到独立钥匙串锁定时，可让 Codex 等你在「钥匙串访问」解锁该文件。先按上一节在实际构建账户设置文件路径和目标的完整身份名称。停下失败的签名步骤，按目标运行其中一条。

```sh
./devkey-signing-check wait mac
./devkey-signing-check wait ios
```

工具在启动时固定文件和身份。即使文件已经解锁，也会每半秒检查一次，连续两秒均为已解锁才查询一次有效签名身份。再次锁定会重新计时，等待总限时仍为 120 秒。查询另有 30 秒限时，系统调用可能延迟或弹窗。查询前后都会复核文件。查询期间，`wait` 和对应的 Codex 工具也会约每 250 毫秒检查一次指定文件，不读取桌面。

如果查询期间发现文件重新锁定、文件身份发生变化或采样间隔超过两秒，即使查询完成时文件已经解锁，也会丢弃身份结果，报告 `wait=interrupted` 和 `identity=notChecked`。观察到重锁时，报告 `interruption=keychainRelocked`。查询结束时若再次确认文件仍锁定，报告 `signingKeychain=locked`。若只在中途观察到锁定，报告 `unavailable`，不能据此判断文件当前仍锁着。已启动的系统查询可能仍需等到结束。两次检查之间的短暂变化可能漏检。

| 结果 | 处理方式 |
| --- | --- |
| wait 为 stable 且 identity 为 visible | 唯一匹配，命令返回 0。本人核对构建上下文和私钥访问要求后再决定是否重试 |
| stable 且 identity 为 missing、ambiguous、interactionBlocked、cancelled、timedOut 或 unavailable | 文件满足等待条件，身份仍未确认。按上一节排查 |
| interrupted 或 timeout | 文件被替换、访问异常、采样中断超过两秒、查询期间文件重锁或等待超时。保持暂停并重新核实文件 |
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

**屏幕共享断开后又锁屏**　`wait-review` 和对应的 Codex 等候工具在查询身份时约每 250 毫秒检查一次钥匙串，并在读取前后核对原控制台。独立文件和 `--default-file` 都适用。发现桌面重锁会报告 `screenRelocked`，发现文件重锁会报告 `keychainRelocked`。即使随后解锁且系统查询成功，也会返回 `wait=interrupted` 和 `identity=notChecked`。原会话丢失、文件无法核实、采样间隔超过两秒或时钟异常也会丢弃结果。

已开始的查询可能仍需等它结束。请先暂停任务并[核实原桌面](remote-desktop.md#连接并解锁)，再由本人决定是否重新检查。短于采样间隔的变化可能漏检。`diagnose` 只做一次诊断，若要在查询期间持续观察，请使用上述等候命令。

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

离开打包机前，可选用[向 iPhone 共享锁屏和默认文件钥匙串状态](remote-desktop.md#在-iphone-区分锁屏和默认钥匙串锁定)辅助排查。如果指定了独立签名文件，可改用[向 iPhone 共享所选文件的锁定状态](remote-desktop.md#在-iphone-查看所选签名钥匙串状态)。请自行核对选择框中的文件与构建配置是否一致。以下本地命令仍需针对实际签名文件和构建会话运行。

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

### 从 Xcode 构建日志定位签名错误

如果只保留了 `xcodebuild` 文本日志，在本机用 [Apple Silicon 工具包](../.github/kit/MAC-TOOLS.md) 中的命令读取**一次**失败的构建。它不运行 Xcode、读取钥匙串、签名或联网。在私人终端执行，替换为已有日志的实际路径。不要为采集日志重新打包。

```sh
./devkey-signing-check explain-xcode < "$HOME/Library/Logs/MyBuild/xcodebuild.log"
```

结果中的 `findings` 按首次出现顺序列出已知分类。例如，下面表示第 284 行有一次签名失败，相关错误提示用户交互受限。同一错误类别共出现两次。行号从 1 开始，重复错误可能来自同一构建的不同目标。

```json
{"findings":[{"diagnostic":"interactionBlocked","firstLine":284,"occurrences":2,"message":"codesign requires user interaction or could not display it. Check the build user's keychain and private key access from the original Mac session."}],"screenChecked":false,"keychainChecked":false,"signingTested":false,"retryAllowed":false,"resumeAllowed":false}
```

| 报告类别 | 在本机查看对应行和附近的构建目标 |
| --- | --- |
| `interactionBlocked`、`authenticationFailed` | 核对构建用户、启动方式和私钥交互要求。结合[桌面、钥匙串和身份读数](#一次排查锁屏和打包中断)判断是否需要本人回到原会话 |
| `developmentTeam`、`signingCertificate` | 检查该目标和构建配置所选的开发团队、签名证书和私钥 |
| `provisioningProfile`、`entitlements` | 核对描述文件的有效期、设备、应用标识及权限声明。VPN 项目尤其要分别检查主应用和 Network Extension 目标 |
| `codeSignFailed` | 只定位到签名失败，未能可靠归类。回看该行附近的完整上下文 |
| 其他 `codesign` 类别 | 参阅[单次签名诊断表](#离线分析一次签名失败) |

- 输入为不超过 16 MiB 的 UTF-8 纯文本，支持 LF 和 CRLF。空白、非法编码、终端控制序列、超长输入或多余参数返回 1，不输出报告。不要传入二进制 xcresult、钥匙串或证书文件。
- 部分英文项目错误会直接定位到错误行。签名工具的分类定位到 `Command CodeSign failed with a nonzero exit code` 所在行，只关联前面以 `/usr/bin/codesign --` 开头、紧邻且可识别的诊断，最多 64 KiB。交错输出、折叠日志和本地化文本可能无法识别。工具不能验证日志来源或完整性。没有匹配时 `findings` 为空。
- 生成报告仍返回 2。请保留原构建的退出码，不要自动重试。工具没有检查桌面或钥匙串，无法从日志证明发生过锁屏。向 Codex 求助时只分享所需分类、次数和行号。原日志可能含路径、私钥名称和环境变量，请留在个人设备上。

### 离线分析一次签名失败

适用于自己的 Mac 或 iPhone 项目。若已有一次失败的 `/usr/bin/codesign` 调用的标准错误，可用 [Apple Silicon 工具包](../.github/kit/MAC-TOOLS.md) 中的 devkey-signing-check 在本地分析。无需指定钥匙串和身份，也不需要管理员权限。请使用已保存的原始诊断文件，不要为了采集日志重复签名。只向工具提供该次标准错误，勿输入密码、完整构建日志、证书、私钥文件或其他命令的输出。

```sh
./devkey-signing-check explain-failure < "$HOME/Library/Logs/MyBuild/codesign.stderr"
```

路径仅为示例。原始输出可能含个人姓名、证书标识和文件路径。请留在本人控制的私有目录，不要发送给 Agent 或上传。需要 Codex 协助时只提供脱敏后的 diagnostic 字段和检查目标。此命令只读标准输入，不向 MCP 暴露日志读取接口，不执行 Apple 工具、查询钥匙串、访问网络或自动重试。

- 输出一行 JSON。diagnostic 表示识别出的错误类别，message 是固定排查提示。keychainChecked、signingTested 和 retryAllowed 均为 false。**有报告仍返回 2**，避免脚本将失败误当成成功。缺少输入、直接在终端交互、参数错误、读取错误或超过 64 KiB 时返回 1，无报告。自动化应保留原签名退出码。
- 仅匹配已知英文完整消息和部分 Apple 错误码。文件名或证书名称中包含错误词不能单独作为依据。多条明确提示冲突会返回 conflicting。错误码 errSecInternalComponent 可与更具体的提示同时出现，此时优先显示具体类别。未知或损坏的文本可能返回 unknown。工具无法验证输入来源，调用者截断的日志也无法还原。

| diagnostic | 下一步 |
| --- | --- |
| interactionBlocked、authenticationFailed | 由本人回到原构建用户桌面。核对请求进程、私钥访问条件和待确认提示。不能据此断定锁屏或密码错误。 |
| cancelled | 核实上一次操作及取消原因，保持暂停。 |
| identityNotFound | [核对实际签名身份](#检查指定签名身份)、配套私钥、有效期和钥匙串选择。 |
| certificateTrust | 检查证书链、有效期和本机时钟。 |
| timestampUnavailable | 排查代理、VPN 与时间戳服务，不关闭发布签名要求。 |
| bundleMetadata | 检查待签副本中的资源分支或 Finder 附加信息，核对原始文件。 |
| internalComponent、conflicting、unknown | 在本机查看完整错误并[联合检查桌面、文件和身份](#一次排查锁屏和打包中断)。不要据此修改钥匙串权限。 |

### 签名期间记录锁屏变化

如果本人回来时桌面和钥匙串都已解锁，但打包在离开期间中断，可让 DevKey 的构建工具在每次调用 codesign 时观察原控制台。默认关闭。先用临时签名的 Mac 预览版熟悉输出。需要检查实际签名时，仅在原计划的构建命令前加 `DEVKEY_SIGNING_SCREEN=1`。预览版不访问开发者私钥。

```sh
# 在源码根目录用构建账户执行，任选一条
DEVKEY_SIGNING_SCREEN=1 cargo run --locked --manifest-path xtask/Cargo.toml -- mac
# 已完成 iPhone 真机预检后，只打包，不安装
DEVKEY_SIGNING_SCREEN=1 cargo run --locked --manifest-path xtask/Cargo.toml -- ios
```

同一开关也可用于 mac-release、ios-install 和 ios-upgrade。Mac 发布需要 Developer ID 签名，iPhone 安装和升级仍需单独确认。Mac 辅助程序和主应用按顺序分别签名，每次从头观察。预编译、查询身份、解析描述文件、验签、安装和公证期间没有这项观察。其他工程请使用[独立观察命令](#打包时观察签名钥匙串)。

下面是一条示例标准错误输出。此次签名期间，Mac 曾报告锁屏，随后锁屏信号消失，又出现过，最后一次采样未见锁屏信号。

```text
DevKey codesign screen (end): last=noLockSignal sawLock=true sawClearAfterLock=true sawRelock=true
```

- `waiting` 表示签名已持续约 15 秒且观察仍在进行。`end` 表示该次签名调用结束或出错，**签名结果以原命令和后续验签为准**。锁屏读数不会暂停、批准、重试签名或触发安装。
- `last=locked` 时先暂停自动输入和录制，由本人[连接原桌面](remote-desktop.md#连接并解锁)，检查私钥访问提示和打包进度。`sawLock=true` 且事后文件已解锁，仍不能判定文件当时是否锁定，也不能确定锁屏导致了失败。
- `notSampled` 表示尚未在签名进程运行时收到有效样本，快速签名可能出现。`unavailable` 表示无法可靠观察，例如切换用户、控制台不可用、时钟异常或采样间隔超过 2 秒。不要据此认定 Mac 没有锁屏。
- 约每 250 毫秒采样一次。短暂变化、启动前或最后一次采样后的变化可能漏掉。不会读取画面、键入内容或私钥，也不输出账号、会话编号和证书信息。启用后，锁屏历史可能保留在终端或构建日志里。仅在可信环境使用。去掉命令前缀即可关闭。

### 签名时卡住或失败

DevKey 自身的 Mac 和 iPhone 构建会在 codesign 失败后停止。当已选独立签名钥匙串时，xtask 还会用原文件检查一次当前状态。错误中保留独立的签名诊断和事后检查提示。was locked 或 was unlocked 只代表复查时的读数。文件被替换、权限变化或无法读取时不能判断锁定状态。没有显式选择文件时不读取默认钥匙串。工具不会因为事后状态变好就重试、归档或安装。若要查明打包期间是否曾锁定，可在下一次计划内构建前启动[只读观察](#打包时观察签名钥匙串)。

签名错误按上面的离线规则分类，标准错误超过 64 KiB 或未完整收齐时只报告一般性失败。

xtask 在查询签名身份、解析 iPhone 描述文件以及执行每次 codesign 签名时分别计时。每步持续约 15 秒会提示仍在等待。身份查询和描述文件解析各限 30 秒，每次实际签名限 5 分钟。超时会终止该次工具调用并停止流程，不自动重试。不要使用本轮的中间产物。编译、联网、公证和设备发现等步骤另有各自的行为，整个构建不受这一时限约束。

身份清单上限 1 MiB，身份查询的标准错误上限 128 KiB，解码后的描述文件上限 32 MiB。身份清单和诊断共用同一查询时限，超限时不使用已读取的部分清单。两个查询都要求正常退出且完整读完，超限或输出不完整时停止，不使用部分结果。查询不接受标准输入中的密码，不回显原始输出。系统仍可能单独显示提示。通过身份检查仅说明找到符合条件的身份，没有尝试签名。

查看预检 JSON 的失败项。signing-keychain 是查询开始前的文件读数，developer-id 或 development 的 action 会单独说明后续查询超时、复查时已锁定、输出超限或不完整。若第一项通过而后续复查报告锁定，先在原构建账户核对该钥匙串，再重新预检。状态读数无法覆盖两次检查之间的每一次变化。

| 现象 | 建议核对 |
| --- | --- |
| identity lookup could not use user interaction | 保持暂停。在构建账户的原桌面核对访问条件。即使钥匙串文件已解锁，当前进程也可能无法与用户交互 |
| identity lookup was cancelled | 不自动重试，等待本人确认是否需要重新预检 |
| identity lookup timed out | 核对构建用户原会话，查找待处理的钥匙串提示。使用独立钥匙串时重跑 signing-status，检查文件后再预检 |
| profile decoding timed out | 核对本地描述文件是否完整可读和系统工具是否可用。仅凭这一项无法判定钥匙串锁定 |
| query exceeded output limit 或 incomplete Apple signing query | 检查目标文件和证书查找范围，必要时选择独立签名钥匙串。不要截断清单继续签名 |
| requires user interaction | 在[原用户桌面](remote-desktop.md)检查是否有待确认的私钥访问请求。先核实请求程序、证书和目标。SSH 或后台进程可能无法显示提示 |
| cannot locate 或 no matching valid signing identity | 核对所选钥匙串、配套私钥、证书有效期和完整身份名称 |
| certificate trust 或 errSecInternalComponent | 检查证书链、时间和私钥权限。单凭 errSecInternalComponent 无法判断钥匙串是否锁定 |
| timestamp service 或 timed out | 先检查原桌面，再排查代理、VPN 和时间戳服务连通性。保留发布签名要求 |
| signing keychain changed | 确认构建期间是否更换了钥匙串文件，核实后从预检开始重建 |

先在机器旁用开发证书和低风险项目验证一次签名。记录同一用户、同一启动方式在锁屏前后的结果，核对失败时没有继续安装。不要为了测试而提交公证或分发。devkey-lock-check status 只报告默认文件钥匙串，不能代表此处另外选择的文件。

## Mac 预览

需要在开发机上首次安装时，可直接运行 `cargo run --quiet --locked --manifest-path xtask/Cargo.toml -- mac-preview-install`。它使用下面相同的预览构建和签名方式，写入个人应用目录并输出安装摘要。复核、拒绝覆盖与移除步骤见[从源码首次安装到个人目录](install.md#从源码首次安装到个人目录)。

mac 模式生成仅供本机测试的 ad hoc 签名 DevKey.app 和 DevKey.zip。每次构建写入新的 dist 子目录，失败时目录内可能有未签名的中间文件，仅使用成功退出时打印的路径。打包程序检查 plist、ARM64 架构、内嵌 CLI 和主应用签名。它不会安装守护进程，也不申请管理员权限。

将应用放在稳定目录并参照[安装与后台服务](install.md)进行桌面配对。若选择手动调试，可使用包内的 `Contents/Helpers/devkey` 启动进程。同一模式只能使用一种启动方式。

## iPhone

```sh
cargo run --locked --manifest-path xtask/Cargo.toml -- ios-simulator
```

也可从 [iPhone 模拟器构建](https://github.com/ZhichengHuang/DevKey/actions/workflows/phone.yml) 下载成功运行的归档。解开外层归档后，在含有 SHA256SUMS 的目录内执行以下命令。需要在 Xcode 的 Simulator 中先启动一台可用的 Apple Silicon iPhone 模拟器，建议使用空白测试设备。

```sh
shasum -a 256 --check SHA256SUMS
ditto -x -k DevKey-Simulator.zip Preview
xcrun simctl install booted Preview/DevKey.app
xcrun simctl launch booted dev.devkey.phone
```

自动化任务在临时模拟器上检查能否安装、启动并保持运行十秒，归档包含首次启动截图 DevKey-Simulator.png。[独立 XCTest 驱动](../phone/uitest/PairingTests.swift)用公开测试数据向已安装的应用投递链接，用 [Apple Vision 截图识别](../phone/uitest/Check.swift)核对域名和连接指纹，保存 DevKey-Pairing.png。测试驱动使用 XcodeGen 生成独立工程，只在模拟器验证时运行，不编入 Rust 应用。打包工具检查应用只注册 devkey-pair 自定义方案。为加快验证，任务关闭了 Rust runner 的优化和 LTO。模拟器包仅用于界面与启动验证，无法安装到 iPhone。移除测试应用时，先确认当前启动的模拟器与应用标识，再执行 `xcrun simctl uninstall booted dev.devkey.phone`。

可以在上述空白模拟器中复现核对页。以下地址使用保留的示例域名和公开测试数据，不能用于实际配对。若系统询问是否打开 DevKey，请确认应用名称再选择打开。只查看核对页面，点「取消扫码」。预期显示预览服务、mac.example.org、以 0001 结尾的 Mac ID 和连接指纹 `3216-B813-4776-254B-CA9E-062A`。

```sh
xcrun simctl openurl booted "devkey-pair://mac/v1/preview/mac.example.org/00000000-0000-4000-8000-000000000001.hSDwCYkwp1R0i33ctD73Wg2_Og0mOBr066SpjqqbTmo"
```

### iPhone 真机

在 Apple Silicon Mac 上使用自己的个人开发者团队签名。Secure Enclave、Face ID 和真实审批需在支持的 iPhone 验收。使用一个独立的测试 Bundle ID，首次安装前先确认不会覆盖同标识的其他应用。

1. 在 Apple Developer 的 Certificates, Identifiers & Profiles 中登记明确的 App ID，例如 `com.example.devkey.phone`。不要使用通配符 App ID。默认只需应用自己的钥匙串，无需开通推送、共享钥匙串或应用组。
2. 在 Xcode 的 Settings → Accounts 为该团队准备 Apple Development 签名身份。通过 USB 连接 iPhone，完成信任和配对。在 Window → Devices and Simulators 中核对手机的 Identifier。为开发安装按系统提示开启开发者模式。
3. 在 Apple Developer 登记测试设备，创建 iOS App Development 描述文件，选择上面的 App ID、开发证书和测试设备。下载到仓库外的私人目录。证书和私钥留在本机钥匙串。
4. 在本机运行 `security find-identity -v -p codesigning`，使用引号内的完整身份名。不要从身份名最后的括号推断 Team ID，个人开发证书的后缀可能不同。Team ID 从开发者账户 Membership details 核对。

#### 本机签名预检

在同一终端替换示例值。仅执行 ios-check 或 ios 时最后两个变量可选。使用 ios-install 或 ios-upgrade 时五项都要填写。设备号只在本机使用，避免把它写进共享脚本、提交或问题报告。

```sh
export DEVKEY_IOS_ID='com.example.devkey.phone'
export DEVKEY_IOS_IDENTITY='Apple Development: Your Name (XXXXXXXXXX)'
export DEVKEY_IOS_PROFILE="$HOME/Profiles/DevKey.mobileprovision"
export DEVKEY_APPLE_TEAM_ID='AAAAAAAAAA'
export DEVKEY_IOS_UDID='YOUR_DEVICE_IDENTIFIER'
cargo run --locked --manifest-path xtask/Cargo.toml -- ios-check
```

可选的[个人审批提醒](alerts.md)需要另行启用 Push Notifications 并更新描述文件。在同一终端为开发签名设置 `export DEVKEY_IOS_PUSH=development`，分发签名用 production，重新预检并核对 APNs entitlement。用 `unset DEVKEY_IOS_PUSH` 恢复默认签名。

预检只读取本地配置和签名身份，不打包、不安装，也不向 Apple 提交应用。请检查输出中的类型、到期时间和目标设备结果。开发安装应显示 `development`。未设置 DEVKEY_IOS_UDID 时仅确认描述文件中有注册设备，无法证明你的手机在名单中。未设置 DEVKEY_APPLE_TEAM_ID 时只检查描述文件内部团队一致性与证书匹配。

| 失败提示 | 本机处理 |
| --- | --- |
| no matching valid signing identity 或 ambiguous signing identity | 核对完整名称、有效期、本机私钥及同名证书。在 Xcode 中确认有效身份，勿将私钥发给他人 |
| selected signing certificate missing | 重新生成包含当前签名证书的描述文件，更新本地路径 |
| profile expired 或 not yet valid | 核对系统时间和描述文件有效期，按需重新下载 |
| profile team mismatch 或 explicit Bundle ID | 核对 Team ID 和明确的 App ID。不要把 App ID 前缀填入 Bundle ID |
| target device missing | 在开发者账户核对设备，更新描述文件并重新下载。不要仅清空设备号跳过检查 |

GitHub 的 Mac 测试用临时签名的 macOS 测试程序验证 codesign、ditto 和解包后的权限比对。其他自动化测试用构造的描述文件字段验证拒绝条件。公开构建不使用个人开发者证书或真实设备列表。

#### 从终端安装到指定 iPhone

想让工具完成编译、开发签名、检查和安装时，选择 `ios-install`。只需要生成 IPA 时直接使用下方的 `ios`。两个命令都从当前可信源码重新构建，任选一个即可。

**安装可能覆盖这部手机上的同 Bundle ID 应用。** 已有配对时，优先[核对旧开发包后升级](#核对旧开发包后升级)。普通 ios-install 仍允许在本人确认后覆盖，不检查旧版签名。 在独立的测试设备上使用专用的测试标识。升级前先结束所有未完成的任务并确认网络已恢复，记下原配对指纹。保持本机账户、源码和 dist 目录私密。使用 Apple Silicon Mac 的普通用户交互终端，连接并解锁手机，先按上文配置五个环境变量。此流程需要 Xcode 提供的 devicectl 和它支持的真机系统。若工具不可用，请改用下方的 Xcode 手动安装。

在源码根目录执行。整包用户进入 DevKey/source 目录。第一条只检查环境。确认 passed 为 true 后再执行第二条。

```sh
cargo run --quiet --locked --manifest-path xtask/Cargo.toml -- preflight iphone
cargo run --locked --manifest-path xtask/Cargo.toml -- ios-install
```

1. Rust 工具要求 Apple Development 身份、明确的团队和包含指定手机的描述文件。它在 xcdevice 核实该设备是可用的实体 iPhone，再用 devicectl 核对同一 UDID 仅匹配一台已配对设备。不会按名称或列表位置选择，不接收外部安装包、管道输入或免确认参数。
2. 生成并核验开发 IPA 后，终端显示 Bundle ID 和目标设备标识末六位。请在 Xcode 的 Devices and Simulators 核对完整的 Identifier、所属团队与要替换的应用。确认无误后 120 秒内输入 `INSTALL` 并回车。其他输入取消。不要在确认期间切换 Xcode、手机或描述文件。
3. 确认后工具复查签名身份、团队、描述文件、有效期、设备标识、应用签名和可执行文件的 SHA-256。检查均通过才用 devicectl 安装本次从 IPA 解包并复核的应用。只尝试一次。成功需要 Xcode 命令正常返回并在 JSON 回执中恰好列出一个符合预期的 Bundle ID。
4. **未确认结果时先[核对开发包编号](#核对开发包编号)和 Xcode 的 Installed Apps。** 超时、断线或 Xcode 回执格式变化时，应用可能已经安装。不要直接重复执行或删除旧应用。确认尚未安装后再排查签名和连接。若命令在提交前取消，已生成的开发包仍会留在本地。devicectl 报告在读取后清理，意外中断时请按私密数据对待 dist 目录。
5. 安装完成后在手机手动打开 DevKey，检查能否复制配对公钥。升级时先对照原指纹，按[更换手机](devices.md)处理任何不符。按[真机联调](paired.md)验证拒绝、批准、撤销和恢复。此命令不会自动启动应用、创建配对、开通推送或修改 Mac 网络。

自动化使用构造的开发身份、设备列表和回执检查拒绝路径。Mac 托管运行器只核对 devicectl 的帮助参数。仍需在实际开发者账户、Xcode 和 iPhone 上验证安装、覆盖升级与中断恢复。

#### 核对旧开发包后升级

开发者证书续期或重新生成描述文件时，即使 Bundle ID 未变，App ID 前缀也可能不同。若新版权限无法访问原来的钥匙串组，原配对密钥可能不可用。使用 `ios-upgrade` 可以在签名前发现这类差异。

1. 先结束未完成的申请并确认网络已恢复。打开目标 iPhone 上现有 DevKey，记下配对指纹，查看「连接设置」中的开发包编号。若没有编号，请保留旧应用，先在另一台测试设备上验证迁移。
2. 找到**这台手机当前版本**对应的旧构建目录。可以是 `ios`、`ios-install` 或 `ios-upgrade` 的输出，里面应有 `verify/Payload/DevKey.app`。只使用本人保存、仅本人可访问的原始目录。不要传 IPA、符号链接、下载的第三方应用或按时间猜测目录。缺少原件时请先找回可信备份。
3. 按[本机签名预检](#本机签名预检)配置新版本的五个变量。核对完整设备标识、开发团队及 Bundle ID。在可信源码根目录的交互终端执行，替换下面的旧目录名。

```sh
previous="dist/ios-install-上次时间戳"
cargo run --quiet --locked --manifest-path xtask/Cargo.toml -- preflight iphone
# 仅在预检通过、设备与旧构建已核对后执行
cargo run --locked --manifest-path xtask/Cargo.toml -- ios-upgrade "$previous"
```

4. 工具检查旧应用签名、团队、Bundle ID、应用标识及其唯一的钥匙串访问组。允许开发推送开关变化。旧包只作对比，工具会从当前源码重新构建并验证新包。出现确认提示后，120 秒内输入 `UPGRADE`、一个空格及**手机仍在显示的旧编号**。四组大写字符之间用连字符连接，换行处也要补一个连字符。不要输入终端刚生成的新编号，也不要输入密码。
5. 确认后工具重新检查旧包、设备、新包和签名配置，全部通过才尝试一次安装。完成后按[核对开发包编号](#核对开发包编号)比较新编号和原配对指纹，再用测试申请验证拒绝与批准。保留此次私有构建目录供下次升级。回执不明确时先检查设备，避免重复安装。

编号用于人工比对，工具无法自行读取手机当前安装的签名或确认本人输入来源。一致的权限也不能保证原密钥仍在或仍可用。若旧包校验失败、无法启动、指纹变化或配对失效，保持原有申请暂停，不要删除应用或直接改用覆盖安装。先核对原团队、App ID 前缀和原始备份，必要时按[更换手机](devices.md)撤销旧连接并重新配对。

#### 核对开发包编号

使用 Apple Development 身份执行 `ios`、`ios-install` 或 `ios-upgrade` 时，工具会在签名前生成随机的 128 位编号，写入本次应用的 Info.plist。解包并核验后，终端在 `Verified development IPA` 下方输出 `Development build ID`。每次重新打包都会更换编号，包括从同一提交再次构建。应用版本号和 Bundle ID 可以不变。

1. 在安装前记下四组各八位的编号。使用 `ios-install` 或 `ios-upgrade` 时，提交前会再次核对编号。出现断线、超时或回执错误时，保留本次 dist 输出，先不要重装。
2. 在目标 iPhone 上打开 DevKey。首次使用时看连接页面顶部，已有配对时点「连接设置」。按从左至右、从上到下的顺序比较「开发包编号」的四组字符，忽略中间的换行。
3. 四组一致说明正在运行的应用显示本次包的编号。仍需核对 Xcode 的 Installed Apps、设备和团队。若编号不同、缺失或应用无法启动，保持结果为未确认，先检查是否仍是旧版。不要据此删除应用或丢弃已有配对。
4. 若终端记录丢失，可用下面的只读命令检查本次私有输出目录。将示例路径替换为当时的目录，使用 `ios` 打包时目录名以 `ios-` 开头。不能确定是哪次构建时，不要按时间猜测。

```sh
build_dir="dist/ios-install-本次时间戳"
app="$build_dir/verify/Payload/DevKey.app"
/usr/bin/codesign --verify --deep --strict "$app" &&
  /usr/bin/plutil -extract DevKeyDevelopmentBuildID raw "$app/Info.plist"
```

编号是公开的构建标记，不包含设备号或凭据。它不能证明签名者身份、设备可信性、安装回执送达或审批有效。配对和更新后仍要独立核对手机公钥与 Mac 连接指纹。模拟器归档、分发包和旧版本没有本项标记。自动化额外给一份临时模拟器副本加入虚构编号，重新临时签名并在界面上核对，原始模拟器压缩包保持不变。

#### 在 Linux 复测安装流程

在普通 Linux 账户、可信源码根目录和可运行测试程序的临时目录中执行。需要 Python 3.10 以上及稳定版 Rust。第一行按锁文件准备依赖，之后的测试离线执行。

```sh
cargo fetch --locked --manifest-path xtask/Cargo.toml
python3 -I checks/ios-install.py
```

[安装流程测试](../checks/ios-install.py)在独立临时目录编译 Rust 安装模块的测试副本。用[虚构的外部工具响应](../checks/fixtures/iphone-tools.py)替换 Xcode、签名及打包命令，并用模拟读数替换系统钥匙串状态查询，直接调用安装流程，不调用正式的命令行入口。测试副本将查询超时缩短到 3 秒，等待提示和签名超时分别缩短到 4 秒和 6 秒。其中 18 个升级场景核对签名、App ID 前缀、访问组、额外权限、旧包编号、目录访问权限、确认期间更换文件与手机、推送开关变化和正常升级。另有 44 个场景检查签名期间锁屏后返回、再次锁屏、会话更换、观察线程卡住、签名超时、签名失败后重新锁定、状态丢失、文件替换、路径与超长错误干扰、交互受阻、查询取消、错误信息过长、路径误判、证书查询成功或失败时重新锁定、描述文件解析超时、身份查询超时、身份清单过大、长清单尾部重名、独立钥匙串选择、初始锁定、状态不明、打包后重新锁定、缺少身份、需要交互、签名前及确认期间换文件、开发包编号预置、归档后缺失、确认期间变化、操作顺序、申请取消、选错设备、确认期间换机或掉线、描述文件和应用被替换、回执不符、工具出错和脱敏。只有模拟提交已发生的场景才允许一次安装调用。测试不使用证书、手机或真实 IPA，不能证明特定 Xcode 版本会返回符合预期的设备和安装信息。

#### 打包与安装

以下方式只在 Mac 生成 IPA，之后由你在 Xcode 手动安装。

```sh
cargo run --locked --manifest-path xtask/Cargo.toml -- ios
```

打包会重复预检。Native Shell 在第一阶段生成未签名的真机应用，可能提示 unsigned。Rust 工具随后嵌入已检查的描述文件，用系统 codesign 签名。它默认只签入应用标识、团队、应用自己的钥匙串组和调试标志。商店包可附带描述文件允许的 beta 测试标志。其他组不会自动复制。只有显式选择推送且与描述文件和证书类型匹配时，工具才会签入 aps-environment。

工具解开候选 IPA，复核签名、权限、证书原始数据、嵌入的描述文件、Bundle ID、平台、ARM64 和 Face ID 用途。只使用命令成功退出并打印 `Verified development IPA` 的 DevKey.ipa。不要安装中间文件，整个 dist 输出目录应保持私密。开发 IPA 和描述文件都可能包含设备标识。

在 Xcode 的 Devices and Simulators 选择对应 iPhone，通过 Installed Apps 下的添加按钮安装开发 IPA。确认能启动和复制配对公钥，再按[加密配对](bridge.md)及[真实设备联调](paired.md)检查审批和撤销。遇到签名或安装报错时记录脱敏后的错误码，核对 Xcode、手机系统、证书和团队。不要关闭设备安全校验。更换 Bundle ID、钥匙串组或重置生物识别后，先[复核公钥并处理旧设备信任](devices.md)。

Apple Distribution 配合含设备名单的描述文件时显示 `ad hoc`。商店描述文件没有设备名单，须在单独的分发环境中使用，不能设置目标设备，输出为 `store distribution`。这种包不能直接安装到手机。通过预检和解包检查不代表 Apple 已接受上传或审核。

## 正式分发前

从 [Mac 正式版发布流程](release.md)开始。mac-release 需要 DEVKEY_APPLE_TEAM_ID 和本机 Developer ID Application 身份，生成 DevKey-candidate.zip。只有 mac-notarize 会把应用提交至 Apple。提交中断后用 [mac-notary-status](release.md#3-提交中断或装订失败) 按同一工作目录保存的编号向 Apple 查询状态。已被接受的原始候选应用可通过 mac-finalize 单独装订。完成后用 mac-verify 在另一台 Mac 上检查正式应用签名、票据与 Gatekeeper。安装后用 [mac-installed-check](release.md#5-核对已安装的正式版) 比对同一版本的内容摘要、安装目录及扩展 ACL。

iOS 正式分发另需 Apple Distribution 身份、匹配的描述文件、TestFlight 测试和隐私披露。

[交付验收记录](acceptance.md)区分本地模拟、构建检查和真实发布结果。
