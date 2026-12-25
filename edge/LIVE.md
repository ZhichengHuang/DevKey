# 在网关逐次核对 iPhone 批准的模型读取

仅用于隔离测试环境。静态池用 account-pool，热更新池用 account-registry。两者都要求账号服务的 catalog-test、test 来源、POOL_ALLOW_PAID=false、固定环境和单个服务商。短期 sk1 只能读取该网关的完整模型列表地址，服务商仍可能收费。每次读取都会访问 D1，需评估耗时、费用和限流。

## 调用与撤销

1. 公网网关先校验签名、完整受众、唯一服务商和最长 60 秒有效期，然后通过 Cloudflare Service Binding 调用私有状态 Worker。后者只有账号 D1 绑定和公开配置。在一次成功读取中，网关在准入、调用服务商之前、交付模型 ID 之前分别核实一次。
2. 每次查询仅含票据摘要、资源摘要、签发和到期时间、32 字节新随机数。不会向状态服务传递用户的会话令牌、sk1 或服务商密钥。状态服务在一条 D1 主库查询内核实唯一票据、匹配的已领取记录、批准会话、账号、客户端和有效期。每个回复绑定本次请求，禁止缓存。身份信任来自受控的服务绑定，摘要用于关联请求，不能认证恶意服务。请限制两端代码和绑定的变更权限。
3. 手机退出批准会话、从会话列表撤销该会话、停用账号或撤销客户端，在 D1 提交后进行的下一次主库检查会拒绝访问。撤销只针对相关会话和设备。服务商已经收到的请求仍可能计费。最后一次检查通过之后的撤销无法收回已放行的数据。实时检查只约束使用该模式的部署。
4. 单次状态查询超时 2.5 秒。状态缺失、重复票据、未领取、期限不匹配或已撤销时拒绝。服务超时、绑定损坏、索引缺失、重定向和旧回执均停止读取，不使用 KV 快照或其他成员重试。关闭签发本身不会使已发令牌失效。紧急时先关闭网关。
5. 这两种模式无需 REVOCATIONS。旧 pool-catalog、pool-registry、普通读取、流式与实时文本仍按各自规则使用 KV，不会自动升级。请勿跨模式复用签发密钥，避免旧路径继续接受令牌。

## 独立部署

请从已核实的网关 ZIP 解压到新目录并校验 SHA256SUMS，保留原模板。以站点为单位准备独立的 Worker、域名、D1、密钥池和公钥。建议首次部署在无真实客户数据的专用账号。示例模板全部关闭，无公网路由。下列命令仅做离线预检或写入本地测试库。

1. 在账号包完成 0001 至 0004 的 D1 迁移。保持注册和签发关闭。先备份并测试恢复。确认没有在用的旧客户端，恢复时清理历史授权。为同一个账号库额外执行一次 account-ticket.sql。它只建立查询索引，不替换账号包迁移。核实索引名为 devkey_live_ticket，列为 ticket。在已使用本地账号包配置迁移的目录执行，沿用同一个本地持久化目录。

```bash
wrangler d1 execute DB --local --config "$ACCOUNT_CONFIG" --file "$EDGE_DIR/account-ticket.sql"
```

2. 为私有服务复制 wrangler.status.example.toml。把 ACCOUNT_DB 指向上述账号库，核实名称及完整 UUID。**禁止配置 routes、workers.dev、预览域名或公开自定义域名。** 只允许受信的专用网关绑定。状态服务的 SQL 只有读取操作，Cloudflare D1 绑定本身可写，必须保护其发布权限。该 Worker 不绑定服务商密钥、签发种子、池数据库或任何 KV。
3. 为公网网关复制 wrangler.live.example.toml 或 wrangler.live-registry.example.toml。核对 GRANT_STATUS 的 service 与私有 Worker 的 name 完全一致。公网网关不绑定账号 D1。按 [POOL.md](POOL.md) 准备静态池，或按 [REGISTRY.md](REGISTRY.md) 建立独立的 POOL_DB 和签名历史。仅沿用对应的池配置、凭据管理和限流步骤，保留本节模板的模式与服务绑定。为环境分配独立限流编号。账号库绝不能用作池数据库。
4. 两份配置的 ACCOUNT_SITE、GATEWAY_HOST、ENVIRONMENT、PROVIDER、POOL_ISSUER_ED25519 必须一致。分别填账号 HTTPS 来源（无路径）、网关域名、环境、服务商和已核实的独立签发公钥。热更新时还要修改状态模板的 GATEWAY_HOST。池配置签名用另一把密钥。按账号包说明设置签发站点，使用该模式时将账号指南的 KV 撤销步骤替换为上述私有服务。客户端配置要与这三个 Worker 一致。

```bash
wrangler deploy --dry-run --config "$STATUS_CONFIG"
wrangler deploy --dry-run --config "$GATEWAY_CONFIG"
```

5. 只有获准写入目标测试站点后才能变更远程资源。先核对远程账号库备份和索引，在无公开入口的私有 Worker 设置 CATALOG_STATE 为 grant-status 并部署，再部署默认关闭的网关。核对绑定和权限后启用相应的 account-pool 或 account-registry。公网入口只允许指定 HTTPS GET、完整路径及无查询字符串，禁缓存、重定向和敏感日志。最后启用账号签发。用两个独立账号逐一验证读取、退出、设备撤销、停用、关闭状态服务与恢复。
6. 升级前先关闭公网入口与签发。回滚时保持关闭直至所有历史授权过期，核实新旧绑定和签发密钥隔离。撤除服务时先撤销设备及会话，移除公网入口与网关绑定，再删除私有服务。确认无其他部署依赖后，管理员可在备份后移除附加索引，保留账号库。

## 复测

已校验来源的网关包中使用 Node 24 及 miniflare@5.20261208.1，按 README.md 设置 NODE_PATH 后执行 `node check-live.cjs`。脚本隔离运行两个 Worker，用临时 D1 表和模拟服务商，对两种池及两种服务商执行 140 次网关请求。覆盖延迟、错站、旧回复、缺失索引及服务商处理期间撤销。另用有效的内部查询逐一附加四种不应出现的服务商凭据头，检查状态服务拒绝并且不返回有效回执。这些直接探测单独计数。另运行 `node check-live.cjs --providers` 验证 xAI、DeepSeek、OpenRouter、Gemini、ElevenLabs、火山方舟 Ark 和 Fish Audio 两种池共 574 次请求，覆盖固定上游地址、凭据头、跨服务商票据、回显密钥和错误结构。尚需 Cloudflare 实际绑定、真实 iPhone、跨地区时延和服务商计费验证。
