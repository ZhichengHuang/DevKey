# 在 Mac 上验证 iPhone 审批与短期令牌

此流程用本机普通用户服务签发 ShipKey 格式的 sk1 令牌，并在同一进程的测试网关内核验。适合接入前测试审批、领取、续期、撤销和断开连接。无需提供商 API 密钥、Cloudflare 账号或管理员密码。未接入模型服务、外部网关或云端签发。

## 无需真机的验证

在仓库根目录执行以下命令。第一条会启动真实的本地服务、命令行进程、加密桥和临时模拟手机。第二条推进测试时钟，验证续期轮换与期限上限。第三条验证 iPhone 应用的审批逻辑。手机签名均使用临时 P-256 密钥。

```sh
cargo test --locked --manifest-path devkey/Cargo.toml --test preview local_grant_pipe_and_encrypted_phone_approval
cargo test --locked --manifest-path devkey/Cargo.toml --test manager renewable_grant_rotates_and_never_exceeds_signed_window
cargo test --locked --manifest-path phone/Cargo.toml --lib phone_distinguishes_gateway_tokens_from_mac_commands
```

## 本人设备联调

1. 按[安装说明](install.md)初始化普通用户预览，在启用服务前放入[网关示例配置](../devkey/macos/gateway.example.json)。已有后台服务的用户，先确认网络测试结束并正常停用。以下命令在仓库根目录执行，不覆盖已有配置。

```sh
cp -n devkey/macos/gateway.example.json "$HOME/.devkey/gateway.json"
```

2. 核对 environment、host、providers。示例中环境为 demo，可选服务为 openai 和 anthropic。host 是令牌受众的主机名，用于生成 `https://gateway.example.com`。它不参与网络访问，与手机桥域名和账号域名独立。配置只允许小写 ASCII 字母、数字和内部短横线，主机名包含点。上限为 16 个服务。配置缺失时不启用签发，损坏时预览服务拒绝启动。系统模式忽略此文件。
3. 启用预览和 HTTPS 桥，按[配对说明](bridge.md)连接同版本的已签名 iPhone 真机应用。使用已安装 Mac 应用内的 CLI。根据实际安装路径调整命令。

```sh
/Applications/DevKey.app/Contents/Helpers/devkey grant-test openai '核对本机测试网关授权'
```

4. 在 120 秒内用手机刷新。核对终端打印的完整申请 ID、项目、Mac、用户、服务、环境、受众、理由与期限。选择「签发测试令牌 · 最长 5 分钟」。命令领取并提交给内置校验器，结束授权后只输出 `{"allowed":true,"finished":true,"pool":"test"}`。再次刷新，申请应已消失。用新申请测试拒绝、Face ID 取消、超时和紧急停止。旧版手机无法识别此类请求。此流程尚需实体设备验收。
5. 关闭该功能时，先停用预览服务，将 gateway.json 移到配置目录外，再启用。切换版本前结束所有授权。更换手机请先[撤销旧密钥](devices.md)。

## 客户端接口

本机受信任的客户端可通过子进程启动 `devkey grants`。标准输入与输出都必须是私有管道或套接字。每行写入一个 JSON 对象并读取一行回复，成功使用 result，失败使用 error。同一个子进程须保持连接。不要把令牌交给模型、填入命令参数、写到日志或传到第三方。Codex MCP 不提供领取接口。

| 请求 | 行为 |
| --- | --- |
| `{"action":"list"}` | 返回当前测试池、服务、环境、受众和临时公钥 |
| `{"action":"request","provider":"openai","reason":"本机验证"}` | 返回 scope.id，等待手机决定。相同申请在本连接内复用 |
| `{"action":"status","id":"申请 ID"}` | 查看状态。只有 active 可以尝试领取或续期 |
| `{"action":"collect","id":"申请 ID"}` | 批准后 60 秒内领取一次。返回 token、expires、renewAfter、renewUntil，时间为 Unix 秒 |
| `{"action":"renew","id":"申请 ID"}` | 仅在明确允许续期时使用。达到 renewAfter 且尚未到 expires 时可轮换。renewAfter 为空则不能续期 |
| `{"action":"check","id":"申请 ID","provider":"openai","token":"当前令牌"}` | 在本地验证签名、受众、期限、环境、服务、连接、最新令牌编号和实时授权状态。不会发送外部请求 |
| `{"action":"finish"}` | 结束本连接的申请和令牌 |

## 权限和故障边界

- 一次签发从批准起最多 5 分钟。允许续期时每枚令牌最多 5 分钟，可在到期前最后 60 秒轮换，总期限从批准起最多 30 分钟。令牌有效时可多次校验。签名绑定操作和资源，服务重启或网络审批不能用于领令牌。
- 本地网关在签发新令牌时立即停用前一编号。若回复丢失，不能重新领取旧令牌，请结束连接重新申请。撤销、服务端检测到连接断开、手机被撤销、紧急停止、服务重启均使原授权失效。签发与续期依赖审计写入，审计失败时仍允许撤销。
- 签发私钥只在预览进程内生成并保留，重启后更换。令牌不进入 Mac 状态、手机收件箱或审计日志。运行相同用户身份的其他进程仍可提交新申请，项目名不是进程身份。预览服务无法防御已控制该用户账户的攻击者。
- 上游兼容范围是令牌格式和签名。外部网关无法自动获知本机撤销或断连，**不要把临时公钥配置为外部网关的可信签发方**。跨机器部署还需可信撤销同步、独立密钥保管和提供商请求过滤。
