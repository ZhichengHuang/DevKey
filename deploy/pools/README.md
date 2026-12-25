# 离线核验 ShipKey 密钥池

用 Rust 核验 ShipKey v1 签名配置并预演成员顺序。适用于迁移已有配置时检查签名、环境和排序规则。全程不访问网络、服务商、钥匙串或环境变量中的密钥，不会向 Worker 登记配置、分配额度、验证实际授权或切换线上密钥。请勿输入真实 API 凭据、sk1、私钥或在用的授权编号。

## 使用方法

在 DevKey 源码根目录构建。下面的 shell 变量应由管理员在可信本机环境预先准备。PUBLIC_KEY 为独立核实的池配置签发公钥，32 字节 Ed25519，无填充 Base64URL 编码。MINIMUM_AT_MS 为独立记录的最低可接受版本时间，使用正整数 Unix 毫秒。SIGNED_FILE 指向一份私有的原始签名信封 JSON。不要使用文件内自报的公钥或时间作为信任依据。

```sh
cargo build --locked --release --manifest-path deploy/pools/Cargo.toml
bin="${CARGO_TARGET_DIR:-deploy/pools/target}/release/devkey-pools"
"$bin" verify "$PUBLIC_KEY" openai test "$MINIMUM_AT_MS" < "$SIGNED_FILE"
```

- 服务商可以选 openai、anthropic、xai、deepseek、openrouter、gemini、elevenlabs、ark 或 fish，来源选 test 或 prod，必须有匹配的池。不自动改用其他池或单一密钥。实际服务端应从可信签发方策略取得来源。命令行选项只控制本机报告。
- 成功返回 provider、origin、at、members、paused、expired。暂停和过期分别计数，可能重叠。失败退出码为 1，只打印固定提示，不回显输入。报告不含成员名、账号、密钥绑定名或授权编号。
- 先按原始 `shipkey-pools:v1.` 域前缀与 doc 字符串严格验签，再解析正文。配置时间必须达到提供的下限、不得在未来且距今不足 24 小时。工具不会保存时间，请妥善维护已核实的最新版本及公钥。它无法检测同毫秒内的不同合法签名或签发密钥泄露。
- 信封最大 128 KiB。正文版本为 1。每组服务商及来源最多一池，每池 1 至 64 名成员，整个文档不能复用同一绑定名。拒绝重复键、未知字段、位置数组、非法日期和非赠送成员的到期日。只接收规范字段，不接受原版可忽略的 note、terms、credit、limit 和 window 等扩展。若配置不兼容，须由受信签发方重新生成，请勿编辑签名信封。

## 为只读 Worker 核对部署摘要

```sh
"$bin" pin "$PUBLIC_KEY" openai test "$MINIMUM_AT_MS" < "$SIGNED_FILE"
shasum -a 256 "$SIGNED_FILE"
```

pin 复用[只读密钥池 Worker](../../edge/POOL.md)的绑定名检查。它先执行 verify 的全部检查，再要求目标池每个绑定都符合 `DEVKEY_OPENAI_TEST_SLOT_1` 至 `DEVKEY_OPENAI_TEST_SLOT_8` 的规则。切换服务商或来源时前缀也随之变化。即使成员已暂停，也不能指向其他服务商、其他来源或通用配置。verify 能核验范围更宽的原始文档，迁移时请另行运行 pin。

成功输出中还包含 POOL_DOCUMENT_SHA256。与 shasum 及独立发布记录逐项核对，确保写入 KV 的完整信封逐字节相同，包括末尾的换行。此命令不核验实际 Worker 绑定、账号归属、可用性或额度，不能用来确认真实成员可用。后续按网关包的 POOL.md 操作。默认排除 paid 成员，预演时需要从 available 中移除这些位置来匹配默认设置。

## 预演排序

preview 的标准输入由两段组成。第一行必须是完整的一行签名信封，后面是最多 4096 字节的模拟条件 JSON。单行信封末尾有无换行均可使用以下示例。成员位置从 1 开始，相对于选定池内原始 members 数组。示例假设该池至少有三名成员。

```sh
(
  set -eu
  cat "$SIGNED_FILE"
  printf '\n%s\n' '{"gid":"demo-01","available":[1,2,3],"cooling":[2]}'
) | "$bin" preview "$PUBLIC_KEY" openai test "$MINIMUM_AT_MS"
```

available 只列假设有可用密钥的位置，cooling 列出假设仍在冷却的位置。两份清单内均不得重复或越界。gid 是虚构的分配标识，允许 1 至 128 个 ASCII 字母、数字、点、短横线或下划线。输出 order 仅列候选位置 position 和类型 kind。空数组表示没有可用成员。

1. 排除暂停、不可用、冷却和已过期的成员。赠送额度在标注的 UTC 日期当日仍有效。
2. 套餐 plan 优先，其次为赠送 credit，按过期日从近到远排列，无日期的排在后面，最后为付费 paid。
3. 同一级别依照原版对标识和成员名执行 SHA-256 加权排序。同一份配置和条件可重复计算。排序结果不能证明账户真实可用，也不能作为允许付费的依据。

## 对照与限制

```sh
cargo test --locked --manifest-path deploy/pools/Cargo.toml
node checks/shipkey-pools.cjs /path/to/trusted/shipkey "$bin"
```

第二条需要 Node 24 和已核实的 [ShipKey 5f0f7d6](https://github.com/chekusu/shipkey/tree/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac)。脚本先校验 pools.ts 与 token.ts 摘要，再用原版签名、验签、选池、冷却和排序函数，配合临时密钥和虚构配置，对照四个服务商与来源组合、96 个候选顺序及四次命令拒绝。该离线测试不包含真实配额、自动冷却、KV 存储、在线热更新或计费。两种 Worker 的实际冷却检查请看[网关对照说明](../../docs/edge-compatibility.md#后续请求跳过冷却成员)。


可再传入经核实的独立网关解压目录，在本地 workerd 中对照真实打包后的 Wasm。按 [edge/README.md](../../edge/README.md#独立包校验) 准备 NODE_PATH 和 Node 24 后在源码根目录执行。

```sh
node checks/shipkey-pools.cjs /path/to/trusted/shipkey "$bin" /path/to/unpacked/edge
```

同一轮先复核原有 96 个离线顺序，再为九家服务商各生成 prod 与 test 两份独立的临时签名信封，用 CLI 输出的摘要固定到实例。72 次模拟调用同时核对原版排序、Rust 预演和发送至本地模拟服务商的请求头。Worker 每次最多转发一次，不会执行离线报告给出的整条候选序列。

## D1 配置发布与永久停用

仅用于 [D1 热更新模式](../../edge/REGISTRY.md)。以下命令只生成文件，不访问 Cloudflare。管理员用受信配置创建一行私有 JSON，保存为 profile.json。字段对应 Worker 上的部署配置。issuer 与 signer 为不同的专用 Ed25519 公钥，registry 为独立部署随机标识。示例中的占位符必须替换。minimumAt 使用真实已核验的时间下限，JSON 中为整数，Worker 中为相同数字的字符串。

```json
{"host":"registry.example.com","environment":"demo","provider":"openai","origin":"test","issuer":"GRANT_PUBLIC_KEY","signer":"POOL_PUBLIC_KEY","paid":false,"registry":"RANDOM_64_LOWERCASE_HEX","minimumAt":1790000000000}
```

```sh
umask 077
"$bin" scope < profile.json
```

首次记录输出，交叉核查实际部署参数，将可信指纹作为 SCOPE。它涵盖除 minimumAt 外所有字段，允许独立提高恢复下限。把前一条已确认的摘要作为 PREVIOUS，只有空库才用 initial。NEW_DIGEST 由独立审批流程确认，使用 pin 和 shasum 核对后再发布。不要把待审核的输入直接当成可信来源。

```sh
set -eu
set -o pipefail
set -C
umask 077
{ printf '%s\n' "$(cat profile.json)" && cat "$SIGNED_FILE"; } |
  "$bin" activate "$SCOPE" "$PREVIOUS" "$NEW_DIGEST" > activate.sql
```

标准输入为单行配置、一个 LF、完整原始签名信封。profile 最大 4096 字节，信封最大 49152 字节。SQL 内含可还原的信封和内部成员资料，按私有配置保管，避免进入项目或 CI 日志。发布前核对数据库、scope 和摘要。仅执行已批准的单条语句。可先在隔离副本上验证。

```sh
wrangler d1 execute POOL_DB --local --config "$PRIVATE_CONFIG" --file activate.sql
```

本地执行不会传播到真实实例。向真实 D1 发布时，先核实 Cloudflare 账号和目标数据库，再将命令中的 --local 改为 --remote。切勿复用示例数据库 ID。提交后查回最新记录，保留时间、scope 和摘要的独立审计副本。如果请求超时，先查回，禁止自动重试。旧摘要、重复版本、回退或已停用的历史会被拒绝。

确定永久退役此历史时，令 CURRENT 为当前最新已核实的非空摘要。以下命令只生成终止记录。执行前检查目标，按同一流程审核和提交 retire.sql。停用不要求签名信封仍在有效期内。

```sh
umask 077
set -C
"$bin" retire "$SCOPE" "$CURRENT" < profile.json > retire.sql
```

三条命令都不检查数据库现状和真实服务商凭据。D1 触发器负责检查前一版本和单调时间。拥有完整数据库管理权限的人可改表，恢复时须遵循 REGISTRY.md 的新部署要求。
