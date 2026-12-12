# DevKey 账号服务预编译包

这是为独立部署者准备的 Cloudflare Worker 和两份 D1 迁移。只需要 Node.js 24、npm 与 Wrangler。Worker 已从 Rust 编译为 WebAssembly，模板已去掉构建步骤。此包不含 Mac 服务、手机应用、Cloudflare 凭据或用户数据。账号登录不授予 Mac 权限。

## 验证与预演

1. 从可信的 GitHub Actions 运行获取 ZIP 与外部 SHA256SUMS。核对运行对应的提交和 ZIP 摘要。解压到新的空目录。
2. 在解压目录执行以下命令。macOS 可用 `shasum -a 256 -c SHA256SUMS`，Linux 可用 `sha256sum --check SHA256SUMS`。REVISION 对应 [GitHub 仓库](https://github.com/ZhichengHuang/DevKey) 的提交。
3. 复制配置，保持注册关闭。以下命令不发布 Worker，也不连接生产 D1。

```sh
shasum -a 256 -c SHA256SUMS
cat REVISION
cp -n wrangler.example.toml wrangler.toml
npx wrangler@4.173.1 deploy --dry-run --config wrangler.toml
```

## 首次上线

以下操作会使用你自己的 Cloudflare 账户并修改云资源。请先确认账号、域名和数据库归属，在预发布域名演练。每个实例使用独立的数据库。不要将账号域名指向 Mac 的桥接服务。

1. 用 `npx wrangler@4.173.1 login` 登录，执行 `npx wrangler@4.173.1 whoami` 核对账号。在控制台创建空 D1 数据库 devkey-accounts，记录数据库 ID。
2. 在 wrangler.toml 填写 database_id，按需修改 Worker 名称和数据库名称。将 AUDIENCE 设为专用 HTTPS 来源，例如 `https://accounts.example.com`，不带路径、端口或尾部斜杠。在文件顶部第一个表之前添加 `routes = [{ pattern = "accounts.example.com", custom_domain = true }]`，替换为你自己的同一域名。保留 REGISTRATION 为 closed，保持 workers_dev 和 preview_urls 关闭。
3. 重新运行 dry-run，核对绑定。先迁移远程数据库，再部署 Worker。如果更改了数据库名称，下面的命令需同步替换名称。

```sh
npx wrangler@4.173.1 d1 migrations apply devkey-accounts --remote --config wrangler.toml
npx wrangler@4.173.1 deploy --config wrangler.toml
```

4. 核对 HTTPS 和自定义域名。向 `/v1/session` 发送空 JSON 对象的 POST 请求，预期为 400 并带 Cache-Control: no-store。活动路径只有 `/v1/register`、`/v1/session`、`/v1/me`、`/v1/logout`、`/v1/logout-all`。为这些路径禁用重定向和缓存，限制请求频率，不记录请求体、Authorization 头或完整转储。
5. 只在受控试用期间设置 REGISTRATION 为 open 并重新部署。用不同 iPhone 注册测试账号，核实独立会话、退出、停用。改回 closed 并重新部署后检查新账号无法注册、旧账号仍可登录。会话最长 15 分钟。尚未提供账号找回和跨设备同步，真机验收和生产限流演练尚未完成。

## 升级、回滚与停用

- 将新版解压到新目录并校验，保留原始模板之外单独保存的 wrangler.toml、原站点 AUDIENCE、迁移历史和数据库。升级前备份 D1 并验证恢复。在预发布环境先迁移再更新 Worker。升级到会话版本时须先应用 0002。部署失败时暂停流量、吊销会话，再回滚到已验证的旧 Worker，保留向后兼容的表。
- 在 D1 控制台将指定 accounts 行的 disabled 设为 1，会自动撤销该用户的现有会话。恢复备份时先隔离流量，核对停用记录并执行 `UPDATE sessions SET revoked=1`，再恢复访问。账号退出和停用不会撤销 Mac 端手机配对。丢失手机时还需在各台 Mac 撤销配对。
- 下线时先禁用访问并撤销所有会话，确认备份和保留期限，再从该部署移除自定义域名和 Worker。D1 单独保留，删除数据库会导致数据丢失。不要把 wrangler.toml 或个人凭据加入分发包。

可在 REVISION 对应的仓库版本中查阅 cloud/README.md、docs/devices.md 和 docs/acceptance.md。
