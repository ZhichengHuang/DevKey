# 用 iPhone 批准一次云端读取

开发预览，默认停用。一个 Worker 固定一个主机、环境、服务商、D1 和限流配置。手机向已配对的 Mac 签署具体请求，Mac 在同一任务内经 HTTPS 提交一次。Worker 验证登记公钥，仅代读服务商第一页模型 ID。服务商密钥只保存在 Worker Secret。此模式不签发 sk1，不接受账户登录凭据，也不能执行 Mac 命令。

## 准备隔离实例

1. 按 README.md 校验独立包。运行 `node check-phone.cjs`，应通过 58 次本地请求。用 `wrangler deploy --dry-run --config wrangler.phone.example.toml` 检查绑定。这些步骤不部署。
2. 在受控测试账号准备未使用的专属主机和新的 D1。限制访问来源，关闭请求体、授权头、追踪及缓存记录。禁止复用账号服务、其他网关或生产数据库。复制 wrangler.phone.example.toml 为私有 wrangler.toml，替换名称、域名、环境、提供商、D1 名称和 ID、两个独立限流编号。只填写小写主机名。保留 disabled。不要配置 KV 或签发方公钥。
3. 核实账号和配置后，在新数据库执行 migrations/0001_phone.sql 一次，例如通过 Cloudflare D1 控制台。核对 phone_access 和 phone_used 均为空。复核 `wrangler deploy --dry-run --config wrangler.toml`，确认后用 `wrangler deploy --config wrangler.toml` 发布关闭状态实例。手动绑定专属域名，确认对规定路径请求返回 503。在控制台 Secret 中配置对应的一把受限测试密钥，OpenAI 使用 OPENAI_API_KEY，Anthropic 使用 ANTHROPIC_API_KEY。不要在命令行或文件中写密钥。

## 登记与测试

1. 仅限普通用户版 DevKey。先在手机与 Mac 对照配对公钥和设备，结束任务并停用预览服务。在受保护的 ~/.devkey/model-catalog.json 采用下例，换成刚刚配置的实际目标。只允许一个 provider。不要交给模型或不受信任的项目写入。

```json
{"allowExternalRead":true,"environment":"demo","providers":["openai"],"phoneGateway":"catalog.example.com"}
```

2. 离线运行 `/Applications/DevKey.app/Contents/Helpers/devkey catalog-binding`。检查 host 与 resource 完全符合预期，approver 必须与独立核实的手机批准公钥相同。binding 是本机标识、UID 和项目名的稳定摘要。将这三项视作敏感关联信息。不要将 CLI 输出原样拼接进 SQL，不要允许客户端自行登记。
3. 由管理员在 D1 的 phone_access 表界面增加一行，只复制 binding、approver、resource 三个字段，enabled 先为 0。binding 为 64 位小写十六进制，approver 为未压缩 P-256 公钥的标准 Base64。复核具体用户、手机与完整目标后将这行 enabled 改为 1。每个 binding 单独审批。账户注册和 Mac 本地授权均不会自动获得此权限。
4. 将私有配置 CATALOG_STATE 改为 phone，重新检查并部署。未配置正确签名的请求不得成功。重启 Mac 预览服务和桥接。执行 `devkey models openai "核对测试环境可见模型"`，先拒绝一次，确认无上游请求。重新申请，核对手机的「云端读取一次」、完整主机、服务商、环境和核对码后批准。检查服务商只记录一次 GET，Mac 只返回模型 ID。Codex 可在同一连接使用 provider_request_models、mac_status、provider_read_models。**从申请起共 60 秒**，超时、失败或撤销后需要新申请。全程使用准确系统时钟。
5. 对照 phone_used 与上游审计。占用编号表示获得一次尝试机会，不保证请求已送达。停用该用户后再次发起，确认无法读取。完成后在服务商撤销测试密钥。

## 安全边界与维护

- 唯一路径为 POST /v1/phone-models。手机签名覆盖请求编号、截止时间、绑定摘要、完整申请摘要和固定目标。Mac 使用原始申请验签。Worker 只核对摘要、期限、目标和已登记公钥，无法独立确认本地项目身份、实际理由、Face ID 或 Mac 是否已撤销。摘要可以关联，不能充当匿名化手段。签名在使用前泄漏可能被抢先提交，务必保护 Mac、手机与 TLS 终点。
- D1 条件写入再次检查公钥和期限，成功后才调用上游。响应前重新检查登记与期限。上游已收到的请求无法撤回。**本地暂停、撤销和换机不会同步修改 D1**。遗失手机时先禁用对应的 phone_access 行，再撤销本机配对并核对近期用量。不要立即恢复旧登记，旧签名可能仍有效。换机重做独立核验。紧急停用时撤销服务商密钥、阻断入口、将状态改为 disabled 并重新部署。
- 保留 phone_used 以防重放。可定期清理过期一天以上的记录，例如 `DELETE FROM phone_used WHERE deadline < unixepoch()-86400`。升级与回滚保留当前 D1，禁止恢复会丢失已使用编号或撤销信息的旧快照。卸载时停用实例和绑定，移除 Mac 配置并重启，按保留要求删除专用数据。移除整个配置可关闭读取。只移除 phoneGateway 字段会切换到 Mac 钥匙串模式。
