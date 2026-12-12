# Apple 构建与验收

在 Apple Silicon Mac 上使用完整 Xcode 和稳定版 Rust。macOS 客户端最低目标为 macOS 14。iOS 打包使用 [Native Shell 0.9](https://github.com/longbridge/nsh/tree/v0.9.0)，请先确认 `nsh --version` 与项目版本一致。所有命令在仓库根目录、普通用户账户执行。

```sh
xcodebuild -version
rustup target add aarch64-apple-darwin aarch64-apple-ios aarch64-apple-ios-sim
cargo test --locked --manifest-path xtask/Cargo.toml
cargo run --locked --manifest-path xtask/Cargo.toml -- mac
```

## Mac 预览

mac 模式生成仅供本机测试的 ad hoc 签名 DevKey.app 和 DevKey.zip。每次构建写入新的 dist 子目录，失败时目录内可能有未签名的中间文件，仅使用成功退出时打印的路径。打包程序检查 plist、ARM64 架构、内嵌 CLI 和主应用签名。它不会安装守护进程，也不申请管理员权限。

将应用放在稳定目录并参照[安装与后台服务](install.md)进行桌面配对。若选择手动调试，可使用包内的 `Contents/Helpers/devkey` 启动进程。同一模式只能使用一种启动方式。

## iPhone

```sh
cargo run --locked --manifest-path xtask/Cargo.toml -- ios-simulator
```

模拟器用于布局验证。Secure Enclave、Face ID 和真实审批只在支持的真机验收。使用个人开发者团队在 Apple Developer 中注册独立 Bundle ID，将设备加入开发描述文件，把对应的 Apple Development 证书及私钥保留在钥匙串。用 `security find-identity -v -p codesigning` 查询本机身份。

```sh
export DEVKEY_IOS_ID='com.example.devkey.phone'
export DEVKEY_IOS_IDENTITY='Apple Development: Your Name (TEAMID)'
export DEVKEY_IOS_PROFILE="$HOME/Profiles/DevKey.mobileprovision"
cargo run --locked --manifest-path xtask/Cargo.toml -- ios
```

请使用自己的值。脚本通过 nsh package 生成 IPA，解包校验签名及 Face ID 用途文字。用 Xcode 的 Devices and Simulators 安装对应开发包。切勿上传开发 IPA、描述文件、私钥或包含设备标识的输出目录。更换 Bundle ID 或重置生物识别后需重新核对配对密钥。

## 正式分发前

mac-release 要求把 DEVKEY_MAC_IDENTITY 设置为钥匙串里的完整 Developer ID Application 身份。此模式开启 Hardened Runtime 与时间戳，依次签名内嵌 CLI 和应用，校验签名。生成 ZIP 不代表已通过公证。发行包包含系统级 LaunchDaemon 及当前用户的系统桥，需在已公证版本中实测管理员批准、升级、回滚与卸载。

对候选应用先用 `codesign -d --verbose=4` 确认 TeamIdentifier 和 runtime 标志并检查 entitlements。经发布者确认后才向 Apple 提交公证，接受后用 stapler 装订并验证，再重新制作 ZIP。在不同 Mac 上用 `spctl --assess --type execute --verbose=4` 验证下载后的应用。iOS 正式分发还需要 Apple Distribution 身份、匹配的描述文件、TestFlight 测试和隐私披露。

[交付验收记录](acceptance.md)区分本地模拟、构建检查和真实发布结果。
