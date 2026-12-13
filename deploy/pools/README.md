# 离线核验 ShipKey 密钥池

用 Rust 核验 ShipKey v1 签名配置并预演成员顺序。适用于迁移已有配置时检查签名、环境和排序规则。全程不访问网络、服务商、钥匙串或环境变量中的密钥，不会向 Worker 登记配置、分配额度、验证实际授权或切换线上密钥。请勿输入真实 API 凭据、sk1、私钥或在用的授权编号。

## 使用方法

在 DevKey 源码根目录构建。下面的 shell 变量应由管理员在可信本机环境预先准备。PUBLIC_KEY 为独立核实的池配置签发公钥，32 字节 Ed25519，无填充 Base64URL 编码。MINIMUM_AT_MS 为独立记录的最低可接受版本时间，使用正整数 Unix 毫秒。SIGNED_FILE 指向一份私有的原始签名信封 JSON。不要使用文件内自报的公钥或时间作为信任依据。

```sh
cargo build --locked --release --manifest-path deploy/pools/Cargo.toml
bin="${CARGO_TARGET_DIR:-deploy/pools/target}/release/devkey-pools"
"$bin" verify "$PUBLIC_KEY" openai test "$MINIMUM_AT_MS" < "$SIGNED_FILE"
```

- 服务商可以选 openai 或 anthropic，来源选 test 或 prod，必须有匹配的池。不自动改用其他池或单一密钥。实际服务端应从可信签发方策略取得来源。命令行选项只控制本机报告。
- 成功返回 provider、origin、at、members、paused、expired。暂停和过期分别计数，可能重叠。失败退出码为 1，只打印固定提示，不回显输入。报告不含成员名、账号、密钥绑定名或授权编号。
- 先按原始 `shipkey-pools:v1.` 域前缀与 doc 字符串严格验签，再解析正文。配置时间必须达到提供的下限、不得在未来且距今不足 24 小时。工具不会保存时间，请妥善维护已核实的最新版本及公钥。它无法检测同毫秒内的不同合法签名或签发密钥泄露。
- 信封最大 128 KiB。正文版本为 1。每组服务商及来源最多一池，每池 1 至 64 名成员，整个文档不能复用同一绑定名。拒绝重复键、未知字段、位置数组、非法日期和非赠送成员的到期日。只接收规范字段，不接受原版可忽略的 note、terms、credit、limit 和 window 等扩展。若配置不兼容，须由受信签发方重新生成，请勿编辑签名信封。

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

第二条需要 Node 24 和已核实的 [ShipKey 5f0f7d6](https://github.com/chekusu/shipkey/tree/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac)。脚本先校验 pools.ts 与 token.ts 摘要，再用原版签名、验签、选池、冷却和排序函数，配合临时密钥和虚构配置，对照四个服务商与来源组合、96 个候选顺序及四次命令拒绝。测试不包含真实配额、自动冷却、KV 存储、在线热更新或计费。
