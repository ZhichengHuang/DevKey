# Mac 正式版签名、公证与安装前检查

面向 Apple Silicon Mac 上的发布者和测试人员。使用 macOS 14 或更高版本、完整 Xcode 和稳定版 Rust。命令在**与待验收版本一致的可信源码**根目录运行，使用普通用户账户。验证工具不安装应用、不注册后台服务、不改变网络配置。只有 `mac-notarize` 会提交应用给 Apple。Developer ID 签名的安全时间戳、公证票据下载和系统信任评估也可能需要联网。

| 模式 | 输入 | 输出或检查 |
| --- | --- | --- |
| `mac` | 本地源码 | ad hoc 预览包，只含两个当前用户服务 |
| `mac-preview-check` | 解压后的预览应用 | 检查文件、两个 ARM64 可执行文件、ad hoc 签名和预览服务 |
| [`prebuild mac`](apple.md#锁屏期间预构建) | 受信任的源码、Xcode 和 Rust | 先编译 release 目标并检查布局，清理临时应用，不需要 Developer ID |
| `mac-release` | 发布身份、Team ID、源码 | 生成已签名的候选应用和 DevKey-candidate.zip，未公证 |
| `mac-candidate-check` | Team ID、未装订的候选应用 | 校验发行签名、时间戳、Hardened Runtime、服务及附带文件 |
| `mac-notarize` | 候选应用、Team ID 和钥匙串配置名称 | 向 Apple 送审，保存编号，等待接受，装订，在最终 ZIP 上复验 |
| `mac-notary-status` | 同一候选应用、原工作目录、Team ID 和钥匙串配置名称 | 只读查询 Apple 记录，只有原编号获接受才成功 |
| `mac-finalize` | 已获 Apple 接受的原始候选应用、Team ID | 重新获取票据并完成打包，不重复送审 |
| `mac-verify` | 最终应用、Team ID | 检查正式签名、公证票据与 Gatekeeper 评估，输出应用内容摘要 |
| `mac-installed-check` | 固定位置的正式版、Team ID，可指定已核实的应用内容摘要 | 复验签名和公证，检查安装路径、所有权、权限与 ACL |

每次构建或装订都会创建新的 dist 子目录。只有命令成功结束并输出对应路径后才可使用产物。工具不会把预览版转成正式版。旧版 CLI 的签名标识可能不同，旧版应用应使用它对应的源码验收。

## 1. 确认发布身份

使用个人 Apple Developer Program 团队。请在 Apple 开发者账户中独立核对十位 Team ID。不要从待验证应用提取一个 Team ID 再把它当作信任依据。签名需要带私钥的 Developer ID Application 证书。用钥匙串管理私钥，不在仓库、构建输出、聊天或环境变量中放置私钥、Apple 密码或令牌。

```sh
xcodebuild -version
xcrun --find notarytool
xcrun --find stapler
security find-identity -v -p codesigning
rustup target add aarch64-apple-darwin
cargo test --manifest-path xtask/Cargo.toml --locked
```

若使用[独立签名钥匙串](apple.md#使用独立签名钥匙串)，先在当前构建环境设置 DEVKEY_SIGNING_KEYCHAIN。可用[signing-status](apple.md#单独检查签名钥匙串状态)单独检查锁定状态。mac-release 与预检都要求按完整名称找到唯一有效身份，签名时使用选中证书的指纹。公证仍使用单独配置的凭据。

下列 Team ID 和姓名仅作示例，必须替换为可信团队和本机列出的完整身份。

```sh
export DEVKEY_APPLE_TEAM_ID='A1B2C3D4E5'
export DEVKEY_MAC_IDENTITY='Developer ID Application: Your Name (A1B2C3D4E5)'
cargo run --manifest-path xtask/Cargo.toml --locked -- mac-release
```

记录源码提交、构建环境和成功输出的 DevKey.app 路径。把下一条命令中的路径替换为本次构建的绝对路径。后续步骤在同一终端中进行。

```sh
candidate='/absolute/path/to/dist/mac-release-123/DevKey.app'
cargo run --manifest-path xtask/Cargo.toml --locked -- mac-candidate-check "$candidate"
```

检查器要求主程序签名标识为 dev.devkey.control，内嵌工具为 dev.devkey.helper。两个签名都要通过 Apple Developer ID 证书链要求及对应团队校验，含安全时间戳和 Hardened Runtime。当前 Mac 程序不申请额外 entitlements。若将来功能需要新增权限，需重新审查并同步修改验证策略。

检查器还会比对 Info.plist、许可证、两个预览任务、系统桥和系统授权服务配置。每个配置文件必须与当前源码逐字节一致。预览包不得携带系统任务。工具拒绝额外文件、链接、组或其他用户可写的内容以及带 setuid 或 setgid 位的文件。不要往应用中放入开发者描述文件、个人配置、凭据或日志。候选应用和下载副本不检查安装位置、所有权与 ACL。安装后的检查见下文。

## 2. 对选定候选应用提交公证

仅发布者在确认送审后执行。首次使用 `notarytool` 的交互流程，将公证凭据保存到本机钥匙串。已经有可用配置的发布者直接使用现有配置名称。

```sh
xcrun notarytool store-credentials "DevKey-Notary"
```

以下命令会将候选应用复制到新的输出目录，复验签名并向 Apple 提交新建的 submission.zip。只将钥匙串配置名传给工具。

```sh
export DEVKEY_NOTARY_PROFILE='DevKey-Notary'
cargo run --manifest-path xtask/Cargo.toml --locked -- mac-notarize "$candidate"
```

先保存 `mac-candidate-check` 打印的 `candidate-sha256`。提交前工具核对副本与候选应用的文件内容，按该摘要创建私有目录 `dist/.notary-<candidate-sha256>/`。同一工作目录下，即使同时执行两次或更换候选应用路径，相同内容也只允许尝试一次。这个保护依赖保留原目录，不跨工作区、机器或清理过的 dist 生效。请固定一处发布工作区，保留提交记录，切勿通过删除记录重试。

工具取得提交编号后立即打印并保存，再等待处理结果。文件 `submission.json` 仅保存候选摘要和提交编号，不包含钥匙串配置或 Apple 原始响应。请在本人拥有、其他用户不可写的 dist 目录下操作。提交记录目录的权限为 0700，记录文件为 0600，不要发布或同步这些文件。

等待结束后工具再向 Apple 查询同一编号，只有命令成功且编号匹配、状态为 Accepted 时才继续。随后在副本上装订，执行 stapler validate 和 spctl，核对除公证票据外的所有文件内容，再解压最终归档复验全部文件。成功时打印最终 DevKey.zip 的路径，并在同目录写入 SHA256SUMS。候选 ZIP、submission.zip、verify.zip 和未完成目录均不可作为发行包。

## 3. 提交中断或装订失败

在原工作目录，使用原始未装订的候选应用和原来的 `DEVKEY_APPLE_TEAM_ID`、`DEVKEY_NOTARY_PROFILE`。以下命令会核验候选签名，读取本地记录并向 Apple 查询对应编号。不会上传、装订、创建新目录或更新记录。

```sh
cargo run --manifest-path xtask/Cargo.toml --locked -- mac-notary-status "$candidate"
```

若显示 In Progress，稍后再次查询。若在收到编号前中断、没有可信记录、响应异常或编号不匹配，停止发布，保留原件并在 Apple 历史中核实。即使本机没有写入编号，Apple 也可能已经收件。以下命令中的示例编号必须替换为真实提交号。诊断输出可能包含个人路径和开发者元数据，应保存在私有位置。

```sh
xcrun notarytool history --keychain-profile "$DEVKEY_NOTARY_PROFILE"
submission='00000000-0000-4000-8000-000000000001'
xcrun notarytool info "$submission" --keychain-profile "$DEVKEY_NOTARY_PROFILE"
xcrun notarytool log "$submission" --keychain-profile "$DEVKEY_NOTARY_PROFILE"
```

仍在处理中时等待结果。无效或拒绝时按 Apple 日志修复并重新构建。已经确认 Accepted 且仅装订或组包失败时，保留未改动的原候选应用，使用以下命令。它不提交新申请，也不需要将原候选应用重新签名。

```sh
cargo run --manifest-path xtask/Cargo.toml --locked -- mac-finalize "$candidate"
```

## 4. 在另一台 Mac 上验证最终下载包

在独立测试 Mac 上，用可信的校验值和本次发布对应的源码。先在仅包含发行 ZIP 和 SHA256SUMS 的新目录验证，再回到源码根目录执行验证工具。不要清除隔离属性、关闭 Gatekeeper 或绕过系统提示。

```sh
release_dir='/absolute/path/to/download'
(cd "$release_dir" && shasum -a 256 -c SHA256SUMS)
unpack="$(mktemp -d)"
ditto -x -k "$release_dir/DevKey.zip" "$unpack"
export DEVKEY_APPLE_TEAM_ID='A1B2C3D4E5'
cargo run --manifest-path xtask/Cargo.toml --locked -- mac-verify "$unpack/DevKey.app"
```

成功后记录最后一行 `bundle-sha256` 对应的 64 位小写十六进制值。它对包内的文件路径和内容计算摘要，包含签名和装订票据。复制时变化的用户、时间戳和权限不会改变这个值。它与压缩包、配置策略的摘要用途不同，请分开保管。

## 5. 核对已安装的正式版

首次安装、升级或回滚时，先在可信来源的解压副本完成第 4 步。由管理员确认应用放在 `/Applications/DevKey.app`，在启动新版、运行内部工具、批准后台服务前，用对应源码和普通登录用户验证。不要从待检查的已安装应用取摘要作为期望值。

```sh
export DEVKEY_BUNDLE_SHA256='替换为第 4 步独立核实的 bundle-sha256'
cargo run --manifest-path xtask/Cargo.toml --locked -- mac-installed-check
```

验证器会单独捕获 codesign、stapler 和 spctl 的输出。成功时标准输出只包含安装位置、应用摘要和比对状态三行。任一检查失败都会中止。请依据退出状态和完整结果判断，不要仅搜索一段成功提示。

- 只有命令成功且输出 `reviewed-digest matched` 才确认两份内容一致。未提供变量时会检查安装权限、签名和公证，并明确输出 `reviewed-digest not supplied`，无法据此确认是否装对版本。变量为空、格式错误或不匹配均会停止。
- 工具只核对固定路径，不接受其他路径。检查根目录、Applications、应用本身和包内各项是否归 root 所有，禁止其他用户写入。仅 Applications 目录可由系统 admin 组（GID 80）写入。检查会拒绝额外文件和链接，并在验签前后核对包内文件身份和内容。
- 通过已打开文件描述符读取 macOS 扩展 ACL。工具接受无 ACL 或仅包含拒绝项的 ACL。任何允许项（包括只读）或读取失败都会停止。此保守检查不会计算组织的实际组成员或管理策略。遇到例外由管理员独立调查，勿直接清空 ACL 或放宽保护。
- 验证不会运行应用内的工具、请求 sudo 或修改系统服务。检查只能反映当时状态。若在检查期间安装内容发生变化，先停止并核实来源。此命令未检查 `/Library/DevKey` 的策略目录、后台服务状态或网络恢复情况。更换版本后请使用对应版本的可信摘要，避免沿用旧环境变量。

验证成功后，继续[安装、升级与卸载验收](install.md)。还需验证已安装应用归管理员控制、SMAppService 首次批准、普通用户访问限制、真实网络恢复、旧版回滚及卸载。记录下载包 SHA-256、源码版本、系统版本和各步骤的实际结果。CI 仅验证预览签名和拒绝路径，模拟签名输出、模拟公证回执和预览应用启动均不能证明正式签名、公证或实机安装已成功。
