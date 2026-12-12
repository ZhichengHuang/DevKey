# 正式交付验证清单

用可复现测试和实机证据区分开发预览与可发布版本。编译检查、模拟执行和真机验收分开记录。上游参考版本为 [ShipKey 5f0f7d6](https://github.com/chekusu/shipkey/tree/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac)。

| 范围 | 当前证据 | 正式交付前还需验证或实现 |
| --- | --- | --- |
| Codex 和 Mac 授权 | Codex CLI 工具发现、进程级 MCP、HTTP 桥、签名和撤销测试 | Codex 实际任务、账户隔离、安装后最小权限验证 |
| 网络与服务 | 预览、故障恢复和 macOS 输出解析测试 | 隔离 Apple Silicon Mac 验证每种操作、睡眠恢复、崩溃重启和卸载前恢复 |
| iPhone | Rust iOS 目标检查、界面与签名协议测试 | 签名安装、Face ID 取消与重录、扫码配对、多设备、推送、丢失设备撤销 |
| 独立部署与注册 | iPhone 独立账号密钥、Worker/D1 本地注册与停用测试 | 限流、登录与恢复、租户隔离、设备管理、备份、迁移及独立域名演练 |
| 远程连接 | Noise 双向加密、固定 Mac 公钥、跨请求替换和篡改拒绝测试 | 独立协议审查、跨公网真机测试、离线恢复和超时验证 |
| 发行 | 只读 CI、Rust 打包工具、后台注册流程模拟和 macOS 目录布局测试 | Apple 签名、公证、完整性、升级、回滚和卸载验证 |

## ShipKey 迁移

以下功能尚未达到上游可替代水平。迁移以 Rust 实现及独立兼容测试为准。

- issuer 和 gateway 的短期令牌、提供商权限、续期与环境撤销，含撤销服务故障时拒绝请求。
- HTTP、流式响应及 WebSocket 请求转发与凭据隔离，Cloudflare 和自托管节点两种运行方式。
- GitHub OIDC 与逐提交部署审批、受限的 Cloudflare 临时权限和资源配置。
- 1Password、Bitwarden、设备密钥和 .env 引用迁移，含可逆迁移和日志脱敏。
- 手机和网页审批、Passkey、通知、CLI 与多代理接入。
