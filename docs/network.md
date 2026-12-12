# 网络测试与恢复

默认不开放网络操作。管理员在 Mac 本机选定测试对象，Codex 只能传已登记的操作名及理由。手机签名覆盖机器、用户、项目、连接、请求编号、操作、完整目标、测试期限、理由和申请截止时间。手机独立检查目标格式并标明预览或系统模式。任何网络操作只允许单次执行。

## 先做一次可重复验证

在普通用户下运行以下测试。它使用临时目录、临时 P-256 密钥和随机回环端口，实际启动服务、MCP 子进程及 HTTP 桥，模拟手机签名和系统设置。不要求 Cloudflare、Apple 签名或管理员密码。

```sh
cargo test --locked --manifest-path devkey/Cargo.toml --test preview -- --nocapture
```

手机联调时，按[首页](../README.md)完成 init，启动 serve 前把 [network.example.json](../devkey/macos/network.example.json) 拷贝到预览目录下的 network.json，默认目录是 ~/.devkey。样例 UUID 是占位符。在预览模式下不会调用 macOS 网络工具。用可信的 HTTPS 通道将单个 POST 路由转到 Mac 的本地桥。手机输入域名和 [Mac 配对码](bridge.md)，在 Codex 发起申请后手动刷新。

| 操作 | 管理员预先指定 | 开始前必须满足 | 恢复行为 |
| --- | --- | --- | --- |
| network.dns | 网络服务名 | 使用自动 DNS，且已在本机运行可信的测试解析器 | 清除本次设置的 127.0.0.1，恢复自动 DNS |
| network.socks | 服务名及 1024 至 65535 的端口 | 已配置、未启用、无认证的 127.0.0.1 SOCKS 代理 | 关闭该代理，保留地址和端口 |
| network.vpn | 已有 VPN 的服务 UUID | scutil 可管理，状态为 Disconnected | 断开本次连接 |

每种操作最多登记一个目标。网络服务名只接受字母、数字、空格、点、下划线和短横线，首字符必须是英文字母或数字。系统模式读取 /Library/DevKey/network.json，由 root 所有，组和其他用户均不可写。配置重启后生效。只登记隔离测试环境，不要把测试端口交给不受信任的进程。

## Codex 测试流程

1. 调用 mac_list_operations，检查 project、preview 和 network 中的目标。没有匹配项就停止。
2. 调用 mac_request_network，例如 `{"operation":"network.socks","reason":"验证测试应用能否通过本机代理联网"}`。不要提供端口、命令或凭据。
3. 手机核对目标并批准一次。120 秒内未批准则申请过期。调用 mac_status 查询同一个 id。
4. 状态变为 active 后，60 秒内调用 mac_perform，传 id 和唯一 callId。执行结果必须同时核对 ok、preview 与 state。相同 callId 返回原始执行回执，当前状态另查 mac_status。
5. 状态为 applied 时进行测试。完成后立即调用 mac_finish。iPhone 也可以刷新并撤销。不要等待计时器作为正常收尾方式。

## 恢复与限制

全机同时只允许一个 DevKey 网络测试。写入设置前先同步恢复记录 pending-network.json。服务每秒检查到期时间，执行开始约 300 秒后尝试恢复。连接断开、mac_finish、撤销、紧急停止或检测到时钟回拨也会尝试恢复。服务异常退出时，下次启动取得独占锁后再读取恢复记录。设备休眠、服务未运行、系统命令阻塞或操作系统拒绝时无法保证精确恢复时间。

若用户更改了目标、命令输出无法识别或恢复失败，DevKey 会保留恢复记录、停止接受新操作，并在 status 中显示 recoveryRequired 和 pendingNetwork。先在系统设置核对当前值，手动恢复到表中初始状态，再调用对应模式下的 devkey stop 重试核验。确认 recoveryRequired 为 false 后重启服务。不要直接删除恢复记录。相同值的外部改动无法区分，测试期间请不要同时修改同一网络服务。

系统模式尚待实测。DevKey 不校验本地解析器或代理进程身份，启用前需独立确认它们的运行状态和可信性。网络切换可能切断远程通道，应保留 Mac 本地操作能力。VPN 仅覆盖 scutil 支持的既有连接，不安装系统扩展，不接受密码，不绕过系统授权。没有经过实机验收前，请勿用于主力网络。
