# 在自己的 Mac 上发送 iPhone 审批提醒

默认关闭。已有配对和[前台等待](bridge.md#在前台等待申请)都不依赖推送。需要锁屏提醒时，可用个人开发者团队签名的 iPhone 应用，在自己的 Mac 上启动普通用户进程，直接连接 Apple 推送通知服务（APNs）。开发预览只验证了本地模拟流程和协议，尚待真机验收。

**通知只有一句「有待核对的申请。请打开 DevKey 并刷新。」** 点击后仍须选对 Mac、刷新并核对完整申请。通知没有批准按钮，收到或点开都不会执行操作、延长审批时间或证明任务还有效。

## 一次性准备

仅为自己控制的设备设置。各独立部署者使用自己的开发者团队和密钥。切勿为开放注册把团队推送密钥分发给用户。当前没有多租户推送中继，Cloudflare 账号注册与提醒相互独立。

1. 按 [iPhone 真机签名](apple.md#iphone-真机)准备明确的 App ID、证书和测试设备。在 Apple Developer 为此 App ID 启用 Push Notifications，重新生成并下载匹配的描述文件，更新本机 DEVKEY_IOS_PROFILE。模拟器包不能用来完成以下验收。
2. 在同一个终端配置[签名预检变量](apple.md#本机签名预检)，再运行下列命令。开发证书使用 development。Ad Hoc 和 TestFlight 分发使用 production，并按对应分发流程安装。签名工具会核对证书类型和描述文件内的 aps-environment。未设置 DEVKEY_IOS_PUSH 时不会签入推送权限。

```sh
export DEVKEY_IOS_PUSH=development
cargo run --locked --manifest-path xtask/Cargo.toml -- ios-check
cargo run --locked --manifest-path xtask/Cargo.toml -- ios
```

3. 为此应用准备 Apple Push Notifications service 的令牌签名密钥，优先限定为当前 App ID 和环境。核对 Team ID 和 Key ID，各为 10 位大写字母或数字。妥善保管只可下载一次的 .p8。请勿将私钥、设备令牌、个人描述文件发到聊天、仓库、CI 或问题报告。
4. 在 Mac 的「钥匙串访问」中选本机「登录」钥匙串，新建通用密码。项目名称填 `dev.devkey.apns.v1`，账户名填 `TEAM_ID.KEY_ID`，例如 `TEAM000001.KEY0000001`。密码填原始 PKCS#8 PEM 全文，保留换行和 BEGIN PRIVATE KEY、END PRIVATE KEY 两行。避免同步剪贴板和剪贴板历史，不用命令行参数或环境变量传私钥。限制钥匙串访问，核对取用密钥的程序和签名，不要允许所有应用访问。
5. 在自己的 Mac 上使用审核过的本机构建或已验证发布者的构建。按[安装说明](install.md)启动预览服务和手机桥，完成[配对和加密刷新](bridge.md)。检查 Mac 与手机的自动校时，登记签名只容许 30 秒偏差。服务升级时先停止旧发送进程。

## 开启和停用

在目前登录的普通用户终端运行。以下是预览路径示例，请替换路径、两个标识和应用 Bundle ID。即使在预览模式下，启用此功能也会向 Apple 发送真实请求。

```sh
helper="$HOME/Applications/DevKey.app/Contents/Helpers/devkey"
"$helper" notify development TEAM000001 KEY0000001 com.example.devkey.phone
```

只有按[系统模式准入条件](install.md#系统模式的准入条件)完成安装时，才可使用 /Applications/DevKey.app 内的辅助程序，在 notify 前加 `--system`。发送进程在两种模式下都用普通用户运行，禁止 sudo。推送环境取决于 iPhone 签名，与 Mac 的服务模式无关。

1. 看到 Sender ready 后保留终端。每个服务只允许一个发送进程。它约每 3 秒查询一次本地服务，首次连接只证明服务可用。
2. 在 iPhone 验证过的连接中，进入「连接设置 → 审批提醒 → 查询提醒状态」。确认发送进程在线，选择「开启提醒 · 最长 8 小时」。允许 iOS 通知，完成生物识别。若系统询问耗时过长或确认中断，先查询提醒状态，再决定是否重试。
3. 由 Codex [提交一次预览申请](codex.md)，保留原连接。即使未收到通知，也可手动刷新。申请只等待 120 秒，多个申请或理由更新可能合并为一条提醒。
4. 结束后，在原连接中点「关闭此 Mac 的提醒」，完成生物识别并查询状态。回到终端按 Ctrl-C。断开发送进程约 30 秒后，服务会清除登记。服务重启、紧急停止、撤销手机或登记满 8 小时也会使登记失效。重新启用需手动登记，已发出的通知仍可能到达。
5. 移除手机连接前先关闭该连接的提醒。切换连接、关闭窗口、移除连接、退出账号或禁用系统通知均不能替代在 Mac 上撤销信任。手机遗失时立即停止发送并[撤销手机](devices.md)。卸载时单独清理钥匙串项目，确认专用密钥没有其他用途后在 Apple Developer 撤销。换密钥也应先停止旧进程。

## 数据和失败处理

- iPhone 只在主动开启时申请通知权限并注册设备令牌。服务通过加密收件箱提供一次性随机数、Bundle ID 和推送环境。开启和关闭都由手机审批密钥签名，绑定这些字段、Mac ID、时间和设备令牌或关闭标记。成功后更换随机数。手机会核对 Bundle ID，实际签名环境仍需部署者核对。
- 设备令牌随加密消息到达本地授权服务。服务只在内存中保留登记，通过本机 Unix socket 把令牌和截止时间交给匹配的发送进程。状态、MCP 和审计记录不含设备令牌。审计记录开关事件及随机数。同一 UID 的程序也能访问本机服务，随机进程标识只能区分登记实例。只在信任当前用户及其进程的 Mac 上启用。
- 普通用户发送进程从钥匙串加载 .p8，用 ES256 签发有效使用时间最多 45 分钟的提供方令牌。它通过 TLS 和 HTTP/2 连接 api.sandbox.push.apple.com 或 api.push.apple.com 的 443 端口。Apple 可见提供方令牌、应用标识、设备令牌、发送时间和固定通知正文。请求不附带 Mac ID、申请编号、核对码、项目、网络配置或申请理由。私钥不会随请求发送。
- 同一次登记中，相同待审批申请的相同理由版本只领取一次。多条合并，每 10 秒最多领取一次，剩余不超过 5 秒的申请跳过。各连接共用通知折叠标识。APNs 过期头为 0，设备离线时不要求排队补发。系统专注模式、网络和应用前台状态都可能影响显示。
- APNs 返回 200 仅表示受理。其他 HTTP 状态会终止发送进程，核对签名、密钥范围、应用标识、环境和设备登记。网络错误或 8 秒发送超时会提示结果未确认，旧提醒不自动重试。遇到令牌变更、重装或服务重启，请重新核对配对并手动开启。收到过期提醒以刷新后的状态为准。

## 真机验收

先用不改变网络的预览操作，在个人测试设备上记录版本、签名环境、时间、脱敏结果与失败步骤。不要发布锁屏截图里的私人信息。

| 检查 | 预期结果 |
| --- | --- |
| 默认签名、环境不符、通知权限拒绝、取消生物识别 | 默认包不含推送权限。选择错误环境时打包失败。拒绝或取消首次登记后无推送，仍能手动刷新 |
| 手机锁屏，用蜂窝网络接收申请 | 分别记录发送端受理、手机显示、点击打开、手动刷新及最终授权。锁屏没有敏感内容，点击不执行申请 |
| 同时发起两项、修改一项理由 | 允许合并提醒。刷新后逐项核对，旧理由的签名无效，截止时间不变 |
| Mac 或手机断网、超时后恢复 | 没有提醒也不自动批准，过期后不能执行。可重新提交并手动查询 |
| 关闭、终止进程、撤销设备、重启、满 8 小时 | 分别创建新申请，旧登记都不能再发送。复查另一台 Mac 的登记独立 |
| 移除和升级 | 服务停止后复核终端已退出，原有钥匙串项目不会随应用自动删除。升级后核对新签名和访问控制，按需重新登记 |

## 本地回归

在源码根目录运行。测试使用临时密钥、模拟设备令牌、加密连接、实际本地套接字和内存 HTTP/2 对端。不会访问 Apple，也无法验证真实的系统权限提示、签名安装和送达。

```sh
cargo test --locked --manifest-path devkey/Cargo.toml --test manager alerts::
cargo test --locked --manifest-path devkey/Cargo.toml --test preview alert_sender
cargo test --locked --manifest-path devkey/Cargo.toml --bin devkey notify::tests
cargo test --locked --manifest-path phone/Cargo.toml --lib encrypted_alert
cargo test --locked --manifest-path xtask/Cargo.toml push_requires
```
