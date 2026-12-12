# 自托管账号服务

这个 Rust Worker 在 D1 登记公钥。每个部署使用独立数据库和 HTTPS 域名。iPhone 首次注册时在 Secure Enclave 中为该域名单独生成账号密钥，以生物识别确认签名。账号密钥与 Mac 读取、审批密钥分开。用户无需注册也可使用[手机与 Mac 直连](../docs/bridge.md)。

## 自动化验证

[账号服务工作流](https://github.com/ZhichengHuang/DevKey/actions/workflows/accounts.yml)在隔离的 Linux 运行器上先构建 Rust Worker，再用 Wrangler 本地 HTTPS 服务和临时 D1 执行迁移与注册测试。它验证两个不同密钥对应不同账号、重复注册的幂等性、禁用账号无法重新激活、关闭注册后现有账号仍可验证，以及错误签名、格式与请求大小限制。可以从 GitHub Actions 手动运行，无需 Cloudflare 凭据。测试不会部署到公网，不覆盖真实 DNS、WAF 或生产 D1。

## 本地验证

安装 Rust、worker-build 0.9.0 和 Wrangler 4。在 cloud 目录下执行以下命令。wrangler.local.toml 只用于本机回环地址，使用测试库和虚构的 D1 ID，不要部署它。

```sh
rustup target add wasm32-unknown-unknown
cargo install --locked worker-build --version 0.9.0
cargo test --locked
wrangler d1 migrations apply devkey-accounts-local --config wrangler.local.toml --local
wrangler dev --config wrangler.local.toml --local --local-protocol https --ip 127.0.0.1 --port 8989
```

另开终端进入 cloud 目录，生成只对这台本机开发服务有效的临时签名。下面的证书例外仅用于当前自签名的回环测试服务。

```sh
proof="$(cargo run --locked --quiet --example local-proof)"
curl --noproxy '*' --insecure --json "$proof" https://127.0.0.1:8989/v1/register
```

90 秒内重复提交同一份 proof，应得到同一个 account_id，数据库中只有一行。重新运行示例会生成新密钥。将本地配置的 REGISTRATION 改成 closed 后，已有账号仍可验证，新公钥返回 403。将测试库中相应账号的 disabled 改为 1 后，重复请求也不能重新启用它。测试完请还原本地配置。

## 独立部署

1. 选择账号专用域名，例如 accounts.example.com。不要与 Mac 的桥接域名混用。用自己的 Cloudflare 账户创建新的 D1 数据库。已有实例升级前先备份数据库。
2. 复制 wrangler.example.toml 为 wrangler.toml。填写 database_id，将 AUDIENCE 设置成精确 HTTPS 来源，例如 `https://accounts.example.com`，不带路径或尾部斜杠。按需修改 Worker 和数据库名称。保留 REGISTRATION 为 closed。
3. 在 wrangler.toml 顶部的第一个表之前设置独立自定义域名，例如 `routes = [{ pattern = "accounts.example.com", custom_domain = true }]`。确认域名归属、可用性和 DNS 变化。
4. 执行 `wrangler deploy --dry-run` 检查构建和绑定。上线时对选定的远程数据库运行 `wrangler d1 migrations apply devkey-accounts --remote` 后再执行 `wrangler deploy`。这些命令会修改你的云端资源。
5. 只允许 HTTPS POST /v1/register，为请求配置速率限制，禁用请求体日志、缓存和跳转。准备好停用账号、处理滥用和恢复数据的流程后，在需要接纳用户的时间段内将 REGISTRATION 改为 open 并重新部署。
6. 在 iPhone 的「独立部署账号」中输入域名，选择「注册或验证账号」。手机按本地公钥和部署来源独立计算账号 ID，拒绝不匹配的回复。

## 协议边界

请求体包含标准 Base64 编码的未压缩 P-256 公钥 public_key、Unix 秒 timestamp、Base64 编码的 DER 格式 ECDSA-SHA256 签名 signature。签名输入见 [message](src/lib.rs)。时间容差为 90 秒。请求体限制 2048 字节。相同签名在该窗口内只能重复确认同一条注册记录。

账号 ID 是标识符，不能用作访问令牌。此版本没有签发登录会话，不提供账号恢复、设备同步或云端审批。更换生物识别信息、设备或 Bundle ID 之前需注意本机密钥可能无法继续使用。公开运营前必须验证恢复和设备吊销流程。
