# 核对 GitHub Actions 与 Cloudflare Workers 的字段名称

用于发布前核对 ShipKey 配置。先用 `vault target` 在本机检查一个目标的字段来源，再把官方 CLI 返回的**名称清单**传给 `vault audit`。两个命令都只读，不访问密钥库、不连接外部服务、不执行项目脚本，也不会创建、更新或删除远程配置。与 [vault refs](vault.md) 不同，这里无需生成任何文件。

**名称存在不能证明值已同步。** 清单不包含来源身份。输入来自哪个账号、仓库或 Worker，以及清单是否完整，需要在官方 CLI 端核实。结果不能用于自动授权、确认发布或替代审批。

要一次检查所有目的地和密钥库字段，可用[项目状态报告](project-status.md)。

## 用临时项目试跑

使用普通用户终端和已核实的 DevKey 辅助程序。整个例子不需要账号，字段名和目标均为虚构。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
(
  set -eu
  umask 077
  cd "$(mktemp -d)"
  cat >shipkey.json <<'JSON'
{
  "project": "demo",
  "vault": "Sample Vault",
  "providers": {"Example": {"fields": ["DEMO_ONE", "DEMO_TWO"]}},
  "targets": {
    "github": {"owner/repository": {"ALIAS_ONE": "DEMO_ONE", "DEMO_TWO": "DEMO_TWO"}},
    "cloudflare": {"demo-worker": ["DEMO_TWO", "DEMO_ONE"]}
  }
}
JSON
  "$helper" vault target dev github owner/repository
  printf '%s\n' '[{"name":"alias_one"},{"name":"DEMO_TWO"}]' |
    "$helper" vault audit dev github owner/repository
  printf '%s\n' '[{"name":"DEMO_TWO","type":"secret_text"},{"name":"DEMO_ONE","type":"secret_text"}]' |
    "$helper" vault audit dev cloudflare demo-worker
)
```

GitHub 的 renamed 应为 1，两个目标的 matchedNames 都应为 2。若 Workers 清单里只有 DEMO_ONE，检查会输出 missingPositions 为 [1] 并以非零退出。位置从 1 开始。数组按配置顺序编号，对象按目标字段名的 ASCII 升序编号，区分大小写排序。输出不包含密钥名、原值、来源引用或目标地址。

## 使用自己的清单

先按[密钥库映射规则](vault.md#兼容范围与复测)审查项目中的正式 shipkey.json。确认官方 CLI 来源、当前账号和网络环境，避免在不可信项目中运行会加载本地配置的命令。将示例的 dev 和目标名称分别换成已审查的来源环境与目标。不要将密码、密钥值、条目内容、会话令牌或整个密钥库导出传给 DevKey。

### GitHub Actions 仓库级配置

```sh
set -eo pipefail
helper=/Applications/DevKey.app/Contents/Helpers/devkey
repo=owner/repository
"$helper" vault target dev github "$repo"
gh secret list --repo "$repo" --app actions --json name |
  "$helper" vault audit dev github "$repo"
```

仅支持仓库级名称，不含组织、环境、Dependabot 或 Codespaces。名称比较忽略大小写。以 GITHUB_ 开头的目标字段和仅大小写不同的重复项都会被拒绝。

### Cloudflare Workers

```sh
set -eo pipefail
helper=/Applications/DevKey.app/Contents/Helpers/devkey
worker=demo-worker
"$helper" vault target dev cloudflare "$worker"
wrangler secret list --name "$worker" --format json |
  "$helper" vault audit dev cloudflare "$worker"
```

名称比较区分大小写。仅接受包含 name 与 type 的 secret_text 记录。不要提供含明文值的普通变量、Pages 配置或其他类型的绑定。dev 仅选择密钥库来源环境，不会切换 Wrangler 的账号或 Worker。

配置 [devkeyGitHubSources](scan.md#限制-github-仓库的密钥来源) 后，GitHub 的 target 和 audit 会先检查密钥库环境。选择错误时会在读取名称清单前停止。成功时 environmentBound 为 true 表示已绑定，false 表示该仓库仍未绑定。没有配置此表时不显示该字段。

采用[命名环境草稿](scan.md#分开配置多个-worker-环境)后，DevKey 按 shipkey.json 中的 devkeyWorkerEnvironments 核对来源。只要配置了此表，Worker 的 target 和 audit 会额外返回 environmentBound。true 表示此目标已绑定到本次选择的密钥库环境，false 表示它仍沿用未绑定规则。已绑定但环境不匹配时会在接收名称清单前停止。没有绑定表的旧配置不返回这个字段。即使绑定正确，仍需独立检查 Wrangler 使用的账号与目标。

如果已[绑定 Worker 的账号和脚本](scan.md#绑定-worker-的账号和脚本)，在上述 target 或 audit 命令末尾加 `--worker-pin "$cf_account" "$script_tag"`，可在接受清单前对照本地记录。workerIdentityBound 表示是否已有绑定。只有显式比较并通过时才返回 workerPinMatched。此结果不证明清单来源或远端身份。不要把 Cloudflare API Token 作为参数。

## 判读与限制

- 数组按原名称解析，对象以键为目标名称，值为配置中的来源字段。1Password 对象还支持与已配置的密钥库、条目、项目、环境和字段完全一致的 op:// 引用。Bitwarden 不支持内联地址。
- 目标名称必须与配置完全一致。拒绝空列表、重复目标名称、未配置的字段、跨环境引用和含糊的仓库选择。与 [ShipKey 的同步逻辑](https://github.com/chekusu/shipkey/blob/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/src/commands/sync.ts)相比，DevKey 不会在来源名拼错后改用同名字段，也不会解析任意外部引用。
- requiredNames 表示目标需要的名称数。sourceFields 为去重后的来源字段数。directReferences 统计直接引用。additionalNames 仅表示输入中另有其他名称，不会删除或修改。
- audit 只接收一个 JSON 数组，最多 1024 条和 128 KiB。缺项时返回非零及完整缺项位置。空输入、无法解析、重复名称、未知字段或上游返回了其他结构时，检查失败且不输出部分报告。请同时核对上游退出码、分页和权限范围。上游自己的错误信息可能含账号信息。
- sourceIdentityVerified、valuesVerified 和 changed 在两个命令中始终为 false。这两个命令不执行远程同步，无法判定远程值是否过期。Mac 可另行[向个人私有测试仓库提交一个字段](github-sync.md)。

## 分批处理单个字段

只更换一个字段时，可用 [vault rotation](rotation.md) 检查受影响的目标，按步骤记录进度。目标步骤只核对本次受影响的名称。完整性检查仍可使用本页的 vault audit。

## 复测

在可信源码根目录用普通用户运行。默认只使用虚构清单。

```sh
cargo test --locked --manifest-path devkey/Cargo.toml --test vault
cargo build --locked --manifest-path devkey/Cargo.toml --bin devkey
python3 -I checks/destination.py "${CARGO_TARGET_DIR:-devkey/target}/debug/devkey"
```

[复测程序](../checks/destination.py)还支持传入两个已核实的 CLI 路径。在隔离目录以虚构账号配置连接回环测试服务，要求安装 Node.js 和支持 -addext 的 OpenSSL。GitHub 测试临时证书仅供该测试子进程使用，不改系统信任设置。已在 Linux 使用 Wrangler 4.173.1 和 GitHub CLI 2.46.0 验证。未对真实站点执行。

```sh
python3 -I checks/destination.py "${CARGO_TARGET_DIR:-devkey/target}/debug/devkey" "$(command -v wrangler)" "$(command -v gh)"
```

## 与 ShipKey 同步范围对照

[对照程序](../checks/sync-selection.py)调用 [ShipKey 5f0f7d6 的 readDestinationSecrets](https://github.com/chekusu/shipkey/blob/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/src/commands/sync.ts)，用只返回字段名的虚构客户端代替密钥库，核对 Rust 助手生成的目标报告和缺项位置。覆盖 dev、prod、staging，GitHub 和 Cloudflare，1Password 和 Bitwarden。

| 样本 | DevKey 行为 |
| --- | --- |
| 42 组完整来源 | 核对目标字段数、来源去重数、别名、直接引用数、完整清单和逐一缺项的位置。包含对调别名和一对多映射 |
| 42 组上游报告至少一项失败 | 整个目标拒绝生成报告，即使还存在其他有效来源 |
| 12 组来源拼错但目标名本身是有效字段 | ShipKey 会退回同名字段，DevKey 拒绝。这时请明确更正右侧来源名 |
| 12 组其他项目或环境的直接引用 | 上游会交给 1Password 读取，DevKey 拒绝。请核实项目和环境，避免误用生产配置 |

默认回归只用本地合成样本。若需重做上游对照，准备可信且依赖已就绪的固定版本检出目录。最后一条命令会在本机执行该目录中的上游代码。两种验证均不执行远程同步，不能证明值相同或已送达。

```sh
helper="${CARGO_TARGET_DIR:-devkey/target}/debug/devkey"
python3 -I checks/sync-selection.py "$helper"
python3 -I checks/sync-selection.py "$helper" "$(command -v bun)" /path/to/trusted/shipkey
```

## 原版 Workers 写入行为对照

[独立实验](../checks/shipkey-worker.py)在普通 Linux 用户的临时目录中运行固定版本的 ShipKey CloudflareTarget.sync 与 Wrangler 4.173.1。只使用虚构字段、临时 HOME、无访问权的测试令牌和本机 HTTP 服务。需要 Python 3、Node.js、Bun、已核实的原版 ShipKey 5f0f7d6 源码和官方 Wrangler。请将以下三个参数换成已核实的绝对路径。

```sh
python3 -I checks/shipkey-worker.py /path/to/bun /path/to/shipkey /path/to/node_modules/.bin/wrangler
```

| 回环服务响应 | 提交密钥的请求数 | 提交 Worker 脚本的请求数 |
| --- | --- | --- |
| 目标存在 | 1 | 0 |
| 无权限 | 1 | 0 |
| 首次返回目标不存在，错误码 10007 | 2 | 1 |

目标不存在时，此版本的 Wrangler 在非交互模式下会尝试创建草稿脚本，然后再次提交。拼错目标可能带来额外的云资源变更。DevKey 的[单项同步](worker-sync.md)会先核实已存在的脚本与部署，并单独确认发布影响。它不调用 Wrangler，也没有创建脚本的路径。上述实验没有接入 Cloudflare 账号。同一字段的多个目标可[分步同步](sync-run.md)。
