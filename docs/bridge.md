# iPhone 与 Mac 配对

DevKey v2 只转发加密消息。Mac 服务保存本机私钥，手机保存 Mac 公钥和域名。HTTP 桥、反向代理和注册 Worker 都不需要保存手机或 Mac 私钥。注册服务与手机桥可以独立使用。

## 新设备

1. 在启用设备密码和 Face ID 的 iPhone 上选择「复制配对公钥」。通过你信任的本地途径将两把公钥传给 Mac，核实内容未被替换。不要使用网页或聊天机器人提供的配对码。
2. 在 Mac 上运行首页的 init 和 serve。第一次启动会在配置目录生成仅所有者可读写的 bridge.key，丢失或更换此文件后手机需要重新配对。
3. 在另一个终端运行 `devkey pairing`，把整行复制给手机。这一行由 Mac ID 和公钥组成，用点分隔。沿用已有配置时也要重新获取这行内容，旧版只输入 Mac ID 的方法已停用。
4. 在 Mac 上运行 `devkey bridge`。预览监听 127.0.0.1:8791，系统模式使用 `devkey --system bridge` 监听 127.0.0.1:8792，可用 `bridge 端口号` 改端口。手机输入 HTTPS 主机名和上一步的配对码，选择「刷新申请」。验证通过后保存在 iPhone 钥匙串。
5. 用测试项目发起模拟申请。在手机上核对 Mac、模式、目标、会话和申请理由。分别验证拒绝、批准一次、重复请求拒绝与撤销。再在 Mac 上检查 status 和 audit.jsonl。

## Cloudflare Tunnel 部署示例

在自己控制的 Cloudflare 账户和域名下，使用独立的命名隧道，配置一条主机和路径均匹配的规则，将其余请求交给 404 规则。以下为预览模式下本地管理的 cloudflared 配置片段，系统模式需改用 8792 和对应的配对码。请替换域名、隧道 UUID 和凭据路径。凭据文件放在仓库外。

```yaml
tunnel: YOUR_TUNNEL_UUID
credentials-file: /absolute/private/path/YOUR_TUNNEL_UUID.json
ingress:
  - hostname: mac.example.com
    path: ^/devkey/v2$
    service: http://127.0.0.1:8791
  - service: http_status:404
```

使用 `cloudflared tunnel ingress validate` 检查规则。只放行该域名下的 HTTPS POST 请求，禁用缓存、请求体日志和重定向，配置频率限制。手机端不支持交互式网页登录。不要转发 Unix 控制套接字、MCP 或任意本地端口。建议先在私有测试网络验证，不要在主力网络上尝试远程切换。

## 安全边界

- 每次请求和回复组成独立的 Noise_NK_25519_ChaChaPoly_BLAKE2s 握手，使用 snow 实现。手机事先固定 Mac 静态公钥。密文外仍可见时间、大小、目的域名和连接信息。中转方也可以阻断交付。
- Mac 在解密后验证读取签名、时间和随机数，或验证针对特定申请的审批签名。只有后者能改变授权状态。新连接的回复不能用于完成另一次握手。
- 首条消息依赖 Mac 长期密钥。若密钥泄漏，先前截获的首条请求不具备前向保密性。密钥文件不得上传。审批有效性仍受申请状态、会话和时间限制。
- 手机的「清除本机连接信息」只删除域名和配对码。手机丢失时，在 Mac 上立即停止授权并停用隧道。重新登记新的手机公钥，核对恢复状态，再重新开放访问。
- v1 明文路径已移除。请同时升级 Mac 和 iPhone，调整反向代理规则，不要保留旧的桥接进程。服务仍处于开发验证阶段。
