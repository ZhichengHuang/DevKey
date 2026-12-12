# 在 Mac 上验证 iPhone 审批与短期令牌

此流程用本机普通用户服务签发 ShipKey 格式的 sk1 令牌，并在同一进程的测试网关内核验。适合接入前测试审批、领取、续期、撤销和断开连接。还可独立启动只读状态服务，在另一个进程验证签名、撤销及故障拒绝。无需提供商 API 密钥、Cloudflare 账号或管理员密码。此流程未接入模型服务或云端签发。

Codex 用户可以按[独立授权配置](grant-mcp.md)使用 request_grant。iPhone 选择「允许本机校验一次」后，Mac 在预览服务内完成签发、验签、注销并核实再次校验被拒。它使用独立的签名内容和连接。下文的「签发测试令牌」与「允许续期」仅用于明确需要领取令牌的本地客户端。

## 无需真机的验证

在仓库根目录执行以下命令。第一条会启动真实的本地服务、命令行进程、加密桥和临时模拟手机。第二条推进测试时钟，验证续期轮换与期限上限。第三条验证 iPhone 应用的审批逻辑。第四条运行独立网关测试，包括真实 HTTP 回环、签名回复重放和超期检查。手机签名均使用临时 P-256 密钥。

```sh
cargo test --locked --manifest-path devkey/Cargo.toml --test preview local_grant_pipe_and_encrypted_phone_approval
cargo test --locked --manifest-path devkey/Cargo.toml --test manager renewable_grant_rotates_and_never_exceeds_signed_window
cargo test --locked --manifest-path phone/Cargo.toml --lib phone_distinguishes_gateway_tokens_from_mac_commands
cargo test --locked --manifest-path gateway/Cargo.toml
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

4. 在 120 秒内用手机刷新。核对终端打印的核对码、完整申请 ID、项目、Mac、用户、服务、环境、受众、理由与期限。选择「签发测试令牌 · 最长 5 分钟」。命令领取并提交给内置校验器，结束授权后只输出 `{"allowed":true,"finished":true,"pool":"test"}`。再次刷新，申请应已消失。用新申请测试拒绝、Face ID 取消、超时和紧急停止。旧版手机无法识别此类请求。此流程尚需实体设备验收。
5. 关闭该功能时，先停用预览服务，将 gateway.json 移到配置目录外，再启用。切换版本前结束所有授权。更换手机请先[撤销旧密钥](devices.md)。

## 验证独立网关的实时状态

先完成上面的预览签发器配置。两条命令分别用同一个普通用户在两个终端运行。状态查询和手机桥使用不同端口。下方的 8793 是状态端口，手机继续使用原来的配对地址。

在第一个终端开启只读查询并保持运行。默认监听 127.0.0.1:8793，不会自动注册后台任务。若指定其他端口，请在第二条命令末尾填入对应端口。

```sh
/Applications/DevKey.app/Contents/Helpers/devkey grant-status
```

在第二个终端发起申请并用已配对手机确认。若手机已离线或核对发现异常，请拒绝申请。

```sh
/Applications/DevKey.app/Contents/Helpers/devkey grant-test openai '核对令牌生效与结束后失效' 8793
```

命令从本机授权服务取得本次测试公钥并独立验签。领取令牌后先查询一次，结束授权后再查询一次。只有收到同一签发方分别签名的有效和失效结果才输出成功。下面是预期字段，顺序可能不同。

```json
{"allowed":true,"pool":"test","finished":true,"online":true,"retirementConfirmed":true}
```

- 在第一个终端按 Control+C，保持预览授权服务运行。第二个终端重新发起一条带端口的新申请。即便批准，校验也应失败。核对服务中该次申请随连接断开而清除。这个故障步骤只在隔离测试账户执行。
- 不带端口的 grant-test 保留本机进程内检查。带端口的自测只访问本机回环。要在另一个受控测试环境中使用独立的 `devkey-grant-check --online`，见[实时签名校验](../gateway/README.md#实时签名校验)。目前没有自动公网发布或自动下发公钥的流程。
- 状态服务单独启动，退出桌面应用或注销预览服务不会代为关闭这个终端进程。测试完成、换机、升级或卸载前请退出查询进程并撤除单独配置的通道。
- 该接口只接收令牌摘要和随机数。它不能发放令牌、接受审批或调用提供商。不要把它与手机桥合并或公开到无访问控制的公网。令牌摘要可以关联查询，禁止记录请求体。

## 客户端接口

本机受信任的客户端可通过子进程启动 `devkey grants`。标准输入与输出都必须是私有管道或套接字。每行写入一个 JSON 对象并读取一行回复，成功使用 result，失败使用 error。同一个子进程须保持连接。不要把令牌交给模型、填入命令参数、写到日志或传到第三方。Codex MCP 不提供领取接口。

| 请求 | 行为 |
| --- | --- |
| `{"action":"list"}` | 返回当前测试池、服务、环境、暂停标记 paused、受众和临时公钥 |
| `{"action":"request","provider":"openai","reason":"本机验证"}` | 返回 scope.id，等待手机决定。相同申请在本连接内复用 |
| `{"action":"status","id":"申请 ID"}` | 查看状态。只有 active 可以尝试领取或续期 |
| `{"action":"collect","id":"申请 ID"}` | 批准后 60 秒内领取一次。返回 token、expires、renewAfter、renewUntil，时间为 Unix 秒 |
| `{"action":"renew","id":"申请 ID"}` | 仅在明确允许续期时使用。达到 renewAfter 且尚未到 expires 时可轮换。renewAfter 为空则不能续期 |
| `{"action":"check","id":"申请 ID","provider":"openai","token":"当前令牌"}` | 在本地验证签名、受众、期限、环境、服务、连接、最新令牌编号和实时授权状态。不会发送外部请求 |
| `{"action":"finish"}` | 结束本连接的申请和令牌 |

## 暂停所有会话的授权

在[环境暂停说明](environments.md)中查看手机二次确认、Mac 本机控制、保存失败和停服恢复流程。暂停期间 grants 仍支持 list、status 和 finish，无法申请、领取、续期或通过校验。同环境的服务商模型列表也会暂停。

## 私有管道的权限和故障边界

- 一次签发从批准起最多 5 分钟。允许续期时每枚令牌最多 5 分钟，可在到期前最后 60 秒轮换，总期限从批准起最多 30 分钟。令牌有效时可多次校验。签名绑定操作和资源，服务重启或网络审批不能用于领令牌。
- 本地网关在签发新令牌时立即停用前一编号。若回复丢失，不能重新领取旧令牌，请结束连接重新申请。撤销、服务端检测到连接断开、手机被撤销、紧急停止、服务重启均使原授权失效。签发与续期依赖审计写入，审计失败时仍允许撤销。
- 签发私钥只在预览进程内生成并保留，重启后更换。令牌不进入 Mac 状态、手机收件箱或审计日志。运行相同用户身份的其他进程仍可提交新申请，项目名不是进程身份。预览服务无法防御已控制该用户账户的攻击者。
- 上游兼容范围是令牌格式和签名。普通快照校验不会自动获知本机撤销或断连。实时模式每次重新查询当前令牌状态，不会撤回既有操作或切断其他程序的长连接。**不要把临时公钥配置为生产网关的可信签发方**。跨机器部署仍需验证 HTTPS 传输、独立密钥保管、环境撤销同步和提供商请求过滤。
