# DevKey 网关 · Cloudflare Worker

开发预览，提供十一个互斥的网关模式和一个独立的私有状态服务。六种模型列表模式仅支持读取，其中[签名密钥池](POOL.md)在独立实例内按短期授权选择一个成员。[D1 热更新模式](REGISTRY.md)允许管理员在同一部署下轮换已登记的成员。[账号实时检查](LIVE.md)可将两种测试池接入手机审批会话，退出后由网关直接核查 D1，无需轮询发布 KV。可选的[文本生成流](STREAM.md)可选 OpenAI、xAI、DeepSeek 或 OpenRouter。[实时文本 WebSocket](REALTIME.md)仅支持 OpenAI。两类请求都会向服务商发送输入并可能产生费用，使用独立主机、签发方和密钥。使用 Mac 和 iPhone 时请按 [手机签名与 D1 单次读取](PHONE.md) 操作。下文为使用单一服务商密钥的 sk1 模式。每个 Worker 只绑定一个独立签发方、一把 Ed25519 公钥、一个环境和一个服务商。只返回模型 ID。默认关闭，不公开 workers.dev 或预览地址。启用后，持有有效授权的客户端可重复读取，服务商会收到真实 HTTPS 请求和专用 API 凭据。不要接入生产密钥。

此 Worker 使用 Rust 实现，复用 DevKey 的 sk1 校验器。它不签发授权，不接受账号 Worker 的会话，不提供手机配对或 Mac 管理权限。需要独立管理的兼容签发方和专用撤销源。**请勿信任 DevKey 本地预览服务的公钥。** sk1 没有独立的测试池标志。把测试公钥配置到这里会把它提升为受信签发方。

## 接口

| PROVIDER | 客户端 HTTPS 请求 | 客户端提供的短期授权 | Worker 使用的唯一密钥及目标 |
| --- | --- | --- | --- |
| openai | GET /openai/v1/models | Authorization 中的 Bearer 令牌 | OPENAI_API_KEY 用于 https://api.openai.com/v1/models |
| anthropic | GET /anthropic/v1/models | x-api-key 或 Authorization 中的 Bearer 令牌，二选一 | ANTHROPIC_API_KEY 用于 https://api.anthropic.com/v1/models，版本 2023-06-01 |
| xai | GET /xai/v1/models | Bearer | XAI_API_KEY 用于 https://api.x.ai/v1/models |
| deepseek | GET /deepseek/v1/models | Bearer | DEEPSEEK_API_KEY 用于 https://api.deepseek.com/v1/models |
| openrouter | GET /openrouter/v1/models | Bearer | OPENROUTER_API_KEY 用于 https://openrouter.ai/api/v1/models |
| gemini | GET /gemini/v1beta/models | Bearer | GEMINI_API_KEY 用于 https://generativelanguage.googleapis.com/v1beta/models |

六条路径也用于静态池、D1 池和账号实时审批。每个实例只启用表中一行，池模式使用专用槽位。客户端用 Authorization 头，Gemini 的 x-goog-api-key 仅由网关向上游添加。独立 P-256 单次读取模式仍限 OpenAI 和 Anthropic。新增服务商不会启用付费生成。

- 只用配置的确切 HTTPS 主机名和路径。拒绝查询参数、Cookie、Origin、其他支持的凭据头、方法覆盖、升级请求和请求正文。客户端应禁止重定向、自动重试和请求日志。令牌不得放入 URL、命令行、项目文件或聊天。
- Worker 用全新的请求访问固定服务商，不复制来访请求头或请求体，不跟随跳转。平台仍可能附加网络元数据。调用上限 12 秒，默认限制响应 512 KiB、512 项，OpenRouter 允许包含较多元数据的响应，限制为 8 MiB、2048 项。每项 ID 为 1 到 128 个受限 ASCII 字符。只接受未压缩的 JSON 成功响应，过滤掉额外字段和上游响应头。精确匹配密钥或看起来像 sk1 或 sk- 密钥的 ID 会使整个响应失败。这不能防止服务商故意编码泄露数据。
- 成功示例为 `{"data":[{"id":"demo-model.v1"}]}`。OpenRouter 保留 org/model 与冒号后缀。Gemini 从 models 数组读取 name，保留 models/ 前缀。只返回第一页，未实现完整 SDK 分页、生成、流式或 WebSocket 调用。模型名来自外部，不能当作指令。
- 返回 400 或 404 时检查接口和请求头，403 时核对签名、时间、权限和撤销状态，429 时停止并检查限额，502 或 503 时检查上游、配置与撤销源。即使收到错误，请求也可能已到达服务商。不要自动重试或回退到直连。
- 入口按站点、服务商和来源地址摘要限制每分钟 60 次，IPv6 按前 64 位分组。另对通过首次授权的请求共用每分钟 30 次的计数。限流依赖 Cloudflare 提供的 CF-Connecting-IP，缺失时拒绝。限额在各位置分别生效，不提供全局计费保证。请另行限制访问来源与提供商用量。

### 公开的测试网关状态

仅当 POOL_ORIGIN 为 test 且已启用 pool-catalog、pool-registry、account-pool 或 account-registry 时提供精确路径 `GET https://GATEWAY_HOST/healthz`。部署这些模式即允许无凭据访客查询服务标记。成功响应固定为 `{"service":"devkey-gateway","version":1}`，禁止缓存。站点按路径路由时，如需从公网测试，单独核对该路径是否交给同一 Worker。

该接口使用已有入口限流，不调用账号状态服务、密钥池存储或上游服务商。不接受授权头、API 密钥、Cookie、查询参数或请求体。成功不保证配置的目标服务可用，也不证明已取得授权。其余模式和默认停用模板不提供这项检查。

## 独立包校验

从 GitHub Actions 的 DevKey gateway 成功任务下载构件，确认仓库、main 提交、工作流和外层摘要。先在新的私有目录解开 GitHub 的外层归档，核实其中的 SHA256SUMS 后将 DevKey-edge.zip 解压到另一个空目录。直接取得内层 ZIP 时，先用独立取得的 SHA-256 核对。进入内层目录，检查 REVISION 和预期完整提交一致。

```sh
shasum -a 256 -c SHA256SUMS
cat REVISION
```

独立包已包含 build/index.js、build/index_bg.wasm 和 build/package.json，无需在部署时执行 Rust 编译。check.cjs 是本地测试程序，不会作为 Worker 入口执行。下列命令在独立包根目录或完成构建的源码 edge 目录运行。使用 Node 24、可信的空测试环境和独立工具目录。不需要登录 Cloudflare 或提供密钥。

```sh
tools="$(mktemp -d)"
npm install --prefix "$tools" --no-audit --no-fund wrangler@4.173.1 miniflare@5.20261208.1
export NODE_PATH="$tools/node_modules"
export PATH="$NODE_PATH/.bin:$PATH"
export WRANGLER_SEND_METRICS=false
node check-pool.cjs &&
  wrangler deploy --dry-run --config wrangler.pool.example.toml --outdir "$tools/dry-pool" &&
  node check-realtime.cjs &&
  wrangler deploy --dry-run --config wrangler.realtime.example.toml --outdir "$tools/dry-realtime" &&
  node check-stream.cjs &&
  wrangler deploy --dry-run --config wrangler.stream.example.toml --outdir "$tools/dry-stream" &&
  node check-phone.cjs &&
  wrangler deploy --dry-run --config wrangler.phone.example.toml --outdir "$tools/dry-phone" &&
  node check.cjs &&
  wrangler deploy --dry-run --config wrangler.example.toml --outdir "$tools/dry"
```

测试使用临时签名密钥、内存 KV 和 workerd，所有服务商请求由本地接收程序处理。100 次请求覆盖两种认证、跨环境和服务商拒绝、请求前和请求中撤销、令牌中途过期、撤销源过期或不可用、时间倒退、跳转、回显、超限、错误结果、缺少专用密钥和默认关闭。模拟不包含真实 Cloudflare 传播延迟。

## 源码构建与上游对照

在干净的 Linux 仓库 edge 目录，先按上节准备 Node 工具并导出 PATH 和 NODE_PATH。需要 Linux x86_64、Rust 1.100.1、rustfmt、Info-ZIP 3.0、unzip 和 GNU coreutils。脚本会生成独立包，在临时目录解包后复测，打印 ZIP 摘要和输出路径。脚本不部署。

```sh
rustup toolchain install 1.100.1 --profile minimal --component rustfmt
export RUSTUP_TOOLCHAIN=1.100.1
rustup target add wasm32-unknown-unknown
cargo install --locked worker-build --version 0.9.0
bash package.sh
```

打包在仓库外的新临时目录构建，不会更新源码旁的 build/。请用本次解压的独立包测试和部署。要单独复编，在已核实的同一版本源码的 edge 目录执行以下命令。可使用整包中的 source/edge，无需 Git 元数据。unpacked 指向经过核验的独立包解压目录。

```sh
(
  set -eu
  unpacked=/absolute/path/to/unpacked/edge
  work=$(mktemp -d)
  bash rebuild.sh "$work/compare"
  for file in index.js index_bg.wasm package.json; do
    cmp "$unpacked/build/$file" "$work/compare/edge/build/$file"
  done
)
```

rebuild.sh 将三个 Rust 包的源码和清单复制到新的临时工作区，以 edge/Cargo.lock 约束依赖，将 Cargo 缓存前缀统一为 /cargo。使用未自定义 Cargo 配置的构建环境，CARGO_HOME 必须是无空白和等号的绝对路径。每次使用新的目标目录。GitHub 归档前也会用第二次全新编译逐字节比较三个文件。若比较失败，请保留两个摘要和工具版本排查，不应直接发布。完整 ZIP 比较另需相同提交、相同打包工具和元数据，GitHub 外层传输包不在比较范围。

可选的直接对照需要可信的 ShipKey 源码，固定到 [5f0f7d6](https://github.com/chekusu/shipkey/tree/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac)。在已构建的 edge 目录或独立包目录运行。测试程序先检查 crypto.ts 和 revoked-store.ts 的 SHA-256，再用其中的 signGatewayToken 和 publishRevoked 生成临时签名和撤销记录。这个过程不启动真实签发服务。

```sh
node check.cjs /path/to/trusted/shipkey
```

## 隔离部署与撤销

1. 使用独立测试账号、独立主机名、独立 KV 和没有其他流量的新 Worker。先在 Cloudflare 设置仅允许可信测试来源的访问限制。关闭可能记录凭据、模型 ID 和完整 URL 的日志，检查追踪、代理和缓存规则。不要接管已有路由。两个服务商要各自部署，分配不同的名称、主机名和限流命名空间编号。
2. 复制 wrangler.example.toml 为私有 wrangler.toml。替换 name、GATEWAY_HOST（小写纯主机名）、ENVIRONMENT、PROVIDER 和 KV 标识，两个限流编号须在自己的账号中独立分配。ISSUER_ED25519 填经独立渠道核实的 32 字节公钥，使用无填充 Base64URL。CATALOG_STATE 保留 disabled。自定义域名在控制台单独绑定，模板没有 routes。直接使用独立包时切勿把配置写回公开仓库。
3. 签发方使用自己的 Ed25519 私钥和授权策略，签发 v 为 1、gid 以 cg- 开头、env 与环境相符、p 包含当前服务商的 sk1。aud 必须包含完整的 https://主机名，末尾没有斜杠，iat 和 exp 为 Unix 秒，最长 300 秒。令牌持有者在有效期内可以重复请求。验签不能证明签发方已经做过 Face ID 或其他审批，请独立审核签发策略。
4. 专用 KV 的固定键为 revoked，内容使用 ShipKey 格式 `{"at":时间戳毫秒,"revoked":["已撤销的授权编号"]}`，另可包含 environments 字符串数组。仅允许可信签发方根据真实授权记录发布完整快照。至少每分钟刷新，撤销时立即重发，保留已撤销 ID 直到相关授权全部到期。不要仅更新时间。缺失、异常、超过 1 MiB、未来时间或超过 120 秒都会拒绝。不要复用共享命名空间，KV 绑定能读写，Worker 代码只读。
5. 在核实账号、目标、源码版本和私有配置后，才用以下命令创建关闭状态的独立测试实例。第二条会修改线上资源，禁止在自动化测试中执行。

```sh
wrangler deploy --dry-run --config wrangler.toml
wrangler deploy --config wrangler.toml
```

6. 确认只绑定了预期的隔离域名，关闭状态下读取应返回 503。通过 Cloudflare 控制台的 Secret 输入框，仅为当前服务商设置表中的一把受限测试密钥。切勿把密钥保存在 vars、TOML 或 shell 参数中。先核对签发方的最新快照，再将私有配置中的 CATALOG_STATE 改为 enabled，重新审查并部署。用测试客户端按接口表分别核对无授权、错误环境、一次有效读取和撤销后的行为。单独核对提供商审计，检查有无额外请求。
7. 请求之前和返回前均检查快照与授权。同一请求内快照发布时间倒退时丢弃结果。**Workers KV 最终一致，撤销不会即时覆盖所有节点。** 本地读取仍可能得到旧快照。已发出的上游请求无法撤回。需要立即停用时先在服务商撤销该专用密钥并阻断入口，再关闭实例和确认各位置已生效。不要依赖修改时间戳或重新发布旧快照。
8. 升级前停用旧实例，核对新包、兼容规则与最新撤销数据，再按上述流程验证。回滚时保留最新撤销源和当前信任边界，禁止恢复旧凭据。卸载时先停用和撤销，核对服务商用量，移除专用域名和 Worker，最后按保留要求处理仅供本实例使用的 KV。确认签发方已停止向该受众签发权限。

另有默认停用的[手机单次审批私有网关](STREAM.md#手机审批的一次性私有实例)。仅供受控计费测试，需独立的签发方、服务绑定、D1 已用票据表及限额凭据。切勿在只读实例开启。
