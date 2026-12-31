# 在 iPhone 离线审批账号服务发布包

适用于自己维护 DevKey 账号 Worker 的管理员。Rust 工具在一台可信的发布机上管理审批，手机在 Native Shell 的「离线发布审批」中用专用密钥决定是否允许导出一次指定的 DevKey-accounts.zip。传递申请和签名需要已有的可信渠道。可以异地操作，无需把发布机暴露到公网，无需账号登录、Mac 配对或管理员密码。

**开发预览**。本页的导出模式只控制本工具导出的副本。原 ZIP 仍可读取，有 Cloudflare 凭据的人仍可直接部署。默认流程只核对手机决定。可选用[手机审批加 GitHub Actions OIDC](OIDC.md)校验同一提交的手动导出任务，需独立目录和专属 HTTPS 回调。这三种导出模式均不签发云令牌、修改站点或验证部署结果。另有独立的 [init-stage 候选版本流程](OIDC.md#上传单个-worker-的候选版本)，使用不同的签名、专属目录和临时权限写入指定 Cloudflare Worker。升级、停机和卸载前请执行 [stage-pending](OIDC.md#找回未回收的临时令牌) 并核实云端状态。请在隔离测试站点演练，不要将这里的状态接入自动上线流程。已有 ShipKey 签发站点的 [check_deploy](../../docs/deploy-status.md) 另行运行，不接收这里的编号或签名。

可选择[在发布机核对 GitHub 来源](#在发布机核对-github-来源)，以免手填运行、提交和内部包摘要。此模式需联网，使用独立目录。原有离线流程保持可用。

## 离线核对 ShipKey 发布权限

运维者可用 `devkey-review shipkey-rules` 检查 ShipKey 的一份已签名发布规则，或按时间顺序对比两份。适用于迁移前核对 Cloudflare 权限。比如某次修改给测试和生产 Worker 都增加了容器发布权限，报告会指出两条规则各自新增的**整个账号的写权限**。

先用随源码分发的公开样本演练。在仓库根目录运行。使用独立 Mac 工具包时，把 review 改为包内 devkey-review 的绝对路径，把 samples 指向同版源码的 deploy/review/tests/rules。

```sh
cargo build --locked --manifest-path deploy/review/Cargo.toml
review="${CARGO_TARGET_DIR:-deploy/review/target}/debug/devkey-review"
samples=deploy/review/tests/rules
"$review" shipkey-rules "$samples/signer.pub" "$samples/routes.txt"
status=0
"$review" shipkey-rules "$samples/signer.pub" "$samples/routes.txt" "$samples/account.txt" || status=$?
printf '对比退出码 %s\n' "$status"
```

第一条命令应返回 0。第二条应返回 2，`changes.changed` 和 `current.accountWideWrites` 都应列出 p-sample 与 p-sample-stage。将 `previous.rules` 和 `current.rules` 中的同名项对照查看。区域 ID 调序不算变化，申请编号、仓库来源、Worker ID、区域、分支、检查项或权限变化都会列出。新增和删除分别见 added 与 removed。按同名规则核对 changes.accountWritesAdded 和 changes.accountWritesRemoved 中的具体账号权限。即使早已能写 D1，新增容器写权限也会单列。移除规则不能证明旧令牌已失效。

| 退出码 | 处理 |
| --- | --- |
| 0 | 当前清单未声明 D1 或容器账号级写权限。仍需核对各规则的 Worker、区域和来源 |
| 2 | 验签及解析通过，当前清单有账号级写权限。即使上次也有，仍返回 2。逐项复核 D1 Write 或 Containers Write 与 Cloudchamber Write |
| 1 | 核验未完成。检查原始文件、公钥、支持的字段、时钟及版本顺序，不使用任何输出作决定 |

### 核对自托管站点的文件

- 从独立可信的管理渠道核实签发端配置的 **一把** DEPLOY_RULES_KEYS 公钥。文件只有 32 字节 Ed25519 公钥的无填充 Base64URL 表示，可有一个末尾换行。不要用样本公钥、iPhone 审批密钥、私钥或 API 令牌。不要从待查文件本身取得信任依据。
- 由站点管理员提供 DEPLOY_RULES_STORE 中原始的已签名 JSON 封装（默认键 deploy-rules），保留 doc 和 sig。使用本地普通文件。以上命令中替换公钥、旧清单和新清单路径。输入和报告含仓库、区域及资源 ID，请留在可信管理机上。
- 签名按 [ShipKey 发布端](https://github.com/chekusu/shipkey/blob/b4feafbdbfd12dae6bea7d4a829f1b000541f70b/packages/provisioner/src/deploy.ts) 的 v1 原文验证。keySha256 对应解码后的公钥，documentSha256 对应解码后的文档原文。atMs 是签名中的 Unix 毫秒数。两份文件须用同一把公钥，时间须递增或文档完全相同。未来时间、重复规则名、重复区域、未知字段和格式错误都会使整批失败。单份不超过 512 KiB、256 条规则，每条最多 5 个区域。仅处理原版 deployEntries 的完整条目，含请求号、产品和 Worker 名，支持默认 GitHub 和 git.chekusu.com 两种来源及 main/deploy、stage/deploy-stage 组合。不能导入自定义来源或手写简化条目。
- 单份文件可能过时。工具未访问线上 KV，也无法检查站点是否有同名 CI_RULES 覆盖、已轮换公钥或已撤销凭据。provisionedDefaults 显示[原签发端推导的默认约束](https://github.com/chekusu/shipkey/blob/b4feafbdbfd12dae6bea7d4a829f1b000541f70b/packages/issuer/src/provisioned.ts)，并不证明已经过 Passkey 审批。livePolicyChecked 和 deploymentAuthorized 始终为 false。命令不会写入审批状态、申请令牌或触发部署。

### 复测规则兼容性

常规测试 `cargo test --locked --manifest-path deploy/review/Cargo.toml --test provisioned` 只用本地数据。两个签名样本来自下方脚本的 github.com 组合 1 和 7，仅保存公钥和签名清单。另可在隔离环境用 Node.js 24、esbuild 0.28.2 和经过核实的干净 ShipKey 检出执行下方交叉验证。指定 Node.js 可找到 esbuild 的目录。此步骤会运行上游代码，不要在有部署凭据的终端执行。

```sh
NODE_PATH=/absolute/tools/node_modules node deploy/review/tests/shipkey-rules.cjs \
  /absolute/shipkey-b4feafb "$review"
```

脚本锁定 b4feafbdbfd12dae6bea7d4a829f1b000541f70b，使用临时测试密钥与虚构资源，分别比较 16 份清单、32 条规则的分支、检查项、来源、审批模式和 Cloudflare 权限。未连接真实站点。

## 一次准备独立账号站点

首次部署时，可用 `devkey-review prepare-accounts` 把已核实的账号发布包、四份 D1 迁移和指定站点计划一起写入**新的私有目录**。复查用 `check-accounts`。两者均离线运行，不需要账号、手机、发布审批密钥或 Wrangler。复查不签发部署批准，也不检查 D1 归属和线上状态。若团队采用发布审批制度，按原流程另行审批。

### 用虚构参数预演

从可信的 GitHub Actions 运行独立核对预览套件的来源和 SHA-256，再解压到新目录。下面使用 Bash，在含 BUILDS 的 DevKey 目录执行。请使用同版 Apple Silicon 工具包里的 devkey-review 并修改路径，或先运行 `cargo build --locked --manifest-path source/deploy/review/Cargo.toml --target-dir "$HOME/.cache/devkey-site"`，并把 review 设为该目录下 debug/devkey-review 的绝对路径。

```bash
review="$HOME/Tools/DevKey/devkey-review"
shasum -a 256 -c SHA256SUMS >/dev/null || exit 1
revision=$(awk '$1=="DevKey-accounts.zip"{print $2}' BUILDS)
checksum=$(awk '$2=="./DevKey-accounts.zip"{print $1}' SHA256SUMS)
pinned=("$revision" "$checksum" "$PWD/DevKey-accounts.zip")
drill="$(mktemp -d)" || exit 1
plan=(example.org "$drill/plan" --accounts devkey-test devkey-test-db
  5af7c798-bbdc-4a71-9a11-d3c2e1b81bd2 29101 --subdomain join)
"$review" prepare-accounts "${pinned[@]}" "${plan[@]}" &&
  "$review" check-accounts "${pinned[@]}" "${plan[@]}"
```

- 预期两次均报告 host 为 join.example.org、registration 为 closed、packageFiles 为 12。第一次 prepared 为 true，第二次为 false。databaseChecked、deploymentAuthorized、cloudChanged 均为 false。失败时不要部署。输出错误或文件系统同步失败时，新目录可能已经存在，保留现场并单独复查。
- 提交号取自账号组件的构建记录，可能早于预览套件提交。摘要对应**内层 DevKey-accounts.zip**。不要使用 BUILDS 最后一列的外层摘要，也不要单独根据待验证的 ZIP 自行确定可信摘要。
- 程序只使用固定文件名。发布包模板和迁移必须与当前工具一致。文件权限为 0600，目录为 0700。在目标目录旁写完、回读并通过校验后才一次移入。即使目标目录为空也不覆盖。使用自己独占的本地父目录，核实 ACL，停止其他写入。文件系统不支持独占移动时停止。
- 复查会比对原始 ZIP 的文件内容和完整计划，检查额外的文件、链接及权限。允许 Wrangler 4.173.1 的空 .wrangler/tmp 和 .wrangler/cache/cf.json 常规缓存文件，不检查缓存内容。拒绝额外的 .env、替代配置、脚本、迁移、Wrangler 重定向以及混入本地 D1 状态的目录。原来手动解压且权限不同的目录请保留，用新目录预演。检查不覆盖父目录环境变量、并发修改或外部工具。
- 安装可信的 Wrangler 4.173.1 后可执行 `wrangler deploy --dry-run --config "$drill/plan/accounts/wrangler.toml"`，然后用同一组参数复查。不要将示例配置上传到云端。

### 在新目录生成升级或回滚计划

使用同一组已核实的 `review`、`pinned` 和 `plan`。下面用同一发布包将前面的 closed 示例切换为 approved，再生成一份回退计划。两次都只写新目录。每次都要明确指定目标策略，当前计划若采用 approved 则保留原来的 `--registration approved`。closed 禁止新账号注册，即使已有待用的注册批准也不能注册。已有账号仍可登录。

```bash
(
  set -eu
  next=("${pinned[@]}")
  upgraded=("${plan[@]}")
  upgraded[1]="$drill/upgraded"
  upgraded+=(--registration approved)
  "$review" revise-accounts "${pinned[@]}" "${next[@]}" "${upgraded[1]}"     --next-registration approved "${plan[@]}"
  "$review" check-accounts "${next[@]}" "${upgraded[@]}"
  rollback=("${plan[@]}")
  rollback[1]="$drill/rollback"
  "$review" revise-accounts "${next[@]}" "${pinned[@]}" "${rollback[1]}"     --next-registration closed "${upgraded[@]}"
  "$review" check-accounts "${pinned[@]}" "${rollback[@]}"
)
```

- 跨版本时，先[对比两个账号发布包](#离线对比两个账号服务版本)，把 `next` 改为候选包的三项可信参数。检查 previousRevision、revision、changedFiles、workerChanged 和前后注册策略。注册策略属于生成的配置，单独切换时 changedFiles 为空。相同提交要求 ZIP 摘要完全相同。两版模板和迁移都须匹配当前工具。
- 站点、数据库、限流命名空间、桥接和隧道配置均沿用原参数。工具会核验现有文件，拒绝在原计划内部生成新目录。保留原始 ZIP 和部署记录，使用独占父目录并停止并发写入。工具不会判断版本先后、复制数据库或切换线上流量。回退也不会恢复旧会话或撤销后续的数据写入。
- 真正切换前，按[升级和回滚步骤](../../cloud/PACKAGE.md#升级回滚与停用)核实线上版本、D1 归属、备份、迁移和发布审批。恢复 approved 之前先检查待用的批准，撤销不再需要的批准。

### 在本地演练升级和回滚

在同一个 Bash 会话中，准备 Node.js 24、Python 3、稳定版 Rust 和 PATH 上的 Wrangler 4.173.1。只在可信的测试机运行，保持本机 8989 端口空闲。以下脚本使用独立的临时目录、临时账号和本地 D1，不修改前面生成的计划。第一次构建和安装依赖可能联网。

```bash
(
  set -eu
  target="$drill/tools"
  cargo build --locked --manifest-path source/deploy/review/Cargo.toml --target-dir "$target"
  cargo build --locked --manifest-path source/deploy/admin/Cargo.toml --target-dir "$target"
  cargo build --locked --manifest-path source/cloud/Cargo.toml --target-dir "$target" --example local-proof
  python3 -I source/checks/site-drill.py "$target/debug" "${pinned[@]}"
)
```

脚本对新建的 approved 计划运行 dry-run、复查发布包并迁移本地数据库。仅在本次 Wrangler 本地运行中关闭按自定义域名推断请求来源，使用与测试签名一致的 https://127.0.0.1:8989。只向该回环地址发送临时凭据，允许本地自签名证书。不要将这些测试参数用于线上部署。脚本核对未获批的第二个账号无法注册，分别批准后都可以登录，第一个账号退出全部会话后，第二个仍可访问自己的会话。随后接入同一个临时 D1，在 closed 下验证第二个账号可以重新登录，已撤销会话保持无效。第三个账号已有批准但无法注册，切回 approved 后才可以注册。

默认演练同一包的配置变更。要跨版本，在上述 Python 命令的候选包三项参数之后追加旧版的提交、摘要和 ZIP 路径。脚本依次运行旧版、候选版和旧版，仅用于两套都经过独立核实、信任且协议兼容的发布包。发布验证使用从同一提交源码独立重建、文件内容与归档核对一致的 Worker。

### 准备正式参数

为实际站点单独选择全新的私有目录，替换区域、主机标签、Worker 名、数据库名、D1 UUID 和独立的限流命名空间。可同时指定[桥接计划](../README.md#多台-mac-和独立注册)。首次上线用默认 closed。核实云账号、域名、备份和迁移后再按[首次上线](../../cloud/PACKAGE.md#首次上线)操作。准备小范围注册时，另建新目录并在计划参数末尾加 `--registration approved`，复查和重新部署后使用[账号管理工具](../admin/README.md#远程管理)按账号批准。切回 closed 也要重新部署，保留原库和已有账号。计划与预演都不会修改云端。

## 离线对比两个账号服务版本

适用于升级或回滚前的人工核对。准备正在使用的原始发布包与待评估的包。先从可信的 GitHub 运行记录核实各自的来源和外层构件 SHA-256。不要根据待检查文件自行填写预期摘要。以下命令无需手机、发布审批目录或云凭据，不联网、不解压到磁盘、不执行包内代码，也不更改部署。

使用两个已验证的完整预览包时，将解压后的两个 DevKey 目录分别放在 current 和 candidate 下。先确认 current 的账号组件确实对应现网记录。使用可信的新版 devkey-review 工具，在这两个目录的上一级运行以下命令。脚本读取 BUILDS 的**第二列**作为组件提交，读取外部 SHA256SUMS 的对应条目作为内层 ZIP 摘要。BUILDS 的最后一列是 GitHub 外层构件的摘要，不能用于内层文件。

```sh
(
  set -eu
  for dir in current/DevKey candidate/DevKey; do
    (cd "$dir" && shasum -a 256 -c SHA256SUMS >/dev/null)
  done
  revision() { awk '$1=="DevKey-accounts.zip"{print $2}' "$1/BUILDS"; }
  checksum() { awk '$2=="./DevKey-accounts.zip"{print $1}' "$1/SHA256SUMS"; }
  ./devkey-review compare-accounts \
    "$(revision current/DevKey)" "$(checksum current/DevKey)" current/DevKey/DevKey-accounts.zip \
    "$(revision candidate/DevKey)" "$(checksum candidate/DevKey)" candidate/DevKey/DevKey-accounts.zip
)
```

若分别使用两个独立的账号构件，只解开最外层，按同样顺序传入每一版的工作流提交、外部 SHA256SUMS 中的摘要和 DevKey-accounts.zip 路径。提交为 40 位小写十六进制，摘要为 64 位。两包均须符合当前包含 0001 至 0004 的发布格式，单包最多 8 MiB。

| 退出码 | 处理 |
| --- | --- |
| 0 | 检查 JSON 中的 changedFiles。workerChanged 表示 JS 或 WASM 变化，templateChanged 指模板变化，buildMetadataChanged 指 build/package.json 变化。即使列表为空，也要另外核对现网站点、版本方向和 D1 |
| 1 | 无有效报告。检查参数、来源、摘要、文件类型和格式。更早的三份迁移包需要单独人工核对，不能重打包使检查通过 |
| 2 | 停止升级。查看 current 和 candidate 各自的 migrationMismatches，以及 revisionConflict。两包包含同样被改写的 SQL，或同一提交包含不同文件内容，都会触发此项 |

changedFiles 比较除内部清单外的文件内容，忽略 ZIP 时间戳。migrationsChanged 只比较两包差异，另将每一包与编译进本工具的四份 SQL 逐一比对。stop 仅反映以上冲突。工具不验证 Git 提交先后或在线来源，不读取生产配置和数据库，也不影响任何独立发布命令。databaseChecked 和 deploymentAuthorized 均为 false。继续前按[升级和回滚步骤](../../cloud/PACKAGE.md#升级回滚与停用)完成备份、预演和实际站点核对。

## 先运行本地联调

从可信来源取得开发验证包，在解压后的 DevKey 目录使用稳定版 Rust。首次编译要下载依赖。Linux 的写入中断测试还需要 util-linux 中的 prlimit。此段使用临时目录、Native Shell 无界面测试和固定测试密钥。仓库、运行编号和站点是演示值，提交与 ZIP 来自验证包。它会把两个测试站点的申请编入清单，在手机界面选择第二个站点，确认另一个站点无法登记这份决定。随后批准一次，确认第二次导出被拒，再针对同一提交重新申请并拒绝，检查之后无法再申请。没有真实生物识别，也不执行包内代码。

```sh
(
  set -eu
  shasum -a 256 -c SHA256SUMS
  build="$HOME/.cache/devkey-review"
  cargo build --locked --target-dir "$build" --manifest-path source/deploy/review/Cargo.toml
  cargo test --locked --target-dir "$build" --manifest-path source/deploy/review/Cargo.toml
  export DEVKEY_REVIEW_BIN="$build/debug/devkey-review"
  export DEVKEY_REVIEW_ZIP="$(pwd -P)/DevKey-accounts.zip"
  DEVKEY_REVIEW_SHA=$(awk '$1=="DevKey-accounts.zip"{print $2}' BUILDS)
  export DEVKEY_REVIEW_SHA
  work=$(mktemp -d)
  DEVKEY_REVIEW_DIR="$(cd "$work" && pwd -P)/gate"
  export DEVKEY_REVIEW_DIR
  cargo test --locked --target-dir "$build" --manifest-path source/phone/Cargo.toml --lib offline_review_with_cli -- --ignored --nocapture
  cmp "$DEVKEY_REVIEW_DIR"/*.zip "$DEVKEY_REVIEW_ZIP"
)
```

确认输出有 `test release::tests::offline_review_with_cli ... ok`，仅见 0 项通过不能算完成。测试目录和公钥不得转作正式用途。

## 在可信发布机上建立规则

下方 init、request 和 export 用于完全离线的方式。若选择 GitHub 核验，请只完成设备和公钥准备，然后按后文 init-github 建立规则。

1. 使用本人控制的 macOS 或 Linux 普通用户和本地磁盘。保持系统时间同步。目录及其上级由可信管理员控制，和 Codex 工作区、CI 任务、同步盘及公开仓库隔离。不要让运行待审代码的进程接触该用户、发布机配置、剪贴板或密钥。每个站点只保留一个活动目录。
2. 按[签名安装说明](../../docs/apple.md)准备真机。点「离线发布审批」→「复制专用发布公钥」。首次使用时在 Secure Enclave 创建独立密钥，和 Mac 配对、账号登录使用不同的钥匙串项目。通过可信渠道将公钥送到发布机的剪贴板。手机只显示公钥指纹。不要使用测试密钥或用 Mac 配对公钥代替。
3. 在验证包根目录执行。将示例仓库、域名和 Worker 名替换成实际值，和[站点配置](../README.md#按设备生成配置)逐项核对。示例用 macOS 的 pbpaste。Linux 可从可信文件重定向标准输入。公钥和决定都是单行，末尾可以有一个换行。不得给公钥加引号或空格。

```sh
umask 077
build="$HOME/.cache/devkey-review"
cargo build --locked --target-dir "$build" --manifest-path source/deploy/review/Cargo.toml
tool="$build/debug/devkey-review"
gate="$(cd "$HOME" && pwd -P)/accounts-staging-review"
pbpaste | "$tool" init "$gate" owner/project devkey-accounts.example.org staging-worker
```

4. 用另一条可信渠道逐位核对工具输出与手机上的公钥指纹。指纹为整个 dk-review-1 公钥字符串的 SHA-256。任何不一致都应停止。init 拒绝覆盖，规则固定 GitHub main 分支、.github/workflows/accounts.yml、一个仓库、目标域名、Worker 与审批人。域名和 Worker 使用小写 ASCII，不支持国际化域名。申请时不允许换规则。

## 申请与签名

在独立可信的 GitHub 页面查验成功的账号构建。对照仓库、分支、完整提交、工作流文件、运行 ID、运行尝试次数和构件来源。使用 BUILDS 内 DevKey-accounts.zip 对应行，勿用组包提交或外层构件的 SHA-256。确认 GitHub 原构件下载后内部 ZIP 的 SHA-256 与手机显示一致，并检查该提交的工作流、代码差异及部署计划。仅信任包内清单不能证明来源。示例从 BUILDS 读取完整提交和运行 ID，尝试次数请从原构建页面填写。

```sh
zip="$(pwd -P)/DevKey-accounts.zip"
sha=$(awk '$1=="DevKey-accounts.zip"{print $2}' BUILDS)
run=$(awk '$1=="DevKey-accounts.zip"{print $3}' BUILDS)
run=${run##*/}
printf 'GitHub run attempt > '
read -r attempt
shasum -a 256 "$zip"
"$tool" request "$gate" "$sha" "$run" "$attempt" "$zip" | pbcopy
"$tool" open "$gate"
```

- 在终端核对状态 pending，另记下完整的 ca- 编号。request 的标准输出只有一行申请，摘要另送到标准错误。若管道失败，先查 open。它只列出仍可处理的记录，pending 行的 request 是可恢复的原申请。传递该字段时不带 JSON 引号。不要重复发起申请。
- 经可信渠道将这行申请传到 iPhone 剪贴板。点击「离线发布审批」→「粘贴发布申请」，只核对本人发起且已从独立来源确认的任务。**手机没有验证申请来源**。任何人都可以构造一行待核对的内容。请按屏幕逐项核对，包括站点、构件摘要、运行尝试次数和完整编号。切走前台会清空待签内容。
- 点「签名批准此构件」或「签名拒绝此提交」，由本人完成生物识别。出现复制成功提示后，将决定完整送到发布机剪贴板。申请和签名都含敏感元数据，签名可被持有人原样提交，应避开聊天机器人、共享剪贴板和公共日志。若有疑问，在发布机取消，勿签署互相冲突的决定。

## 汇总多个站点的待审申请

若同一位管理员用同一把专用发布公钥维护多个站点，可用 `inbox` 把一台可信发布机上的待审申请汇成清单。清单只用于选择一笔申请。每次仍要核对完整内容、本人签名并把这一份签名交回原站点。

1. 先对每个目录分别运行 `"$tool" open "$gate"`，核实来源、申请编号、各站点待审数量、构件和操作类型。只选择自己管理、已独立核实的站点。支持 1 至 8 个不同域名的发布目录，合计 1 至 8 条 pending 申请。每个目录原有的 5 条活动申请限制不变。
2. 在 macOS 发布机的私人终端执行下例。把两个路径改为实际目录的规范绝对路径。只有命令完整成功后才复制。请按前文设置 tool，使用可信传输渠道，避免把内容写入历史、共享日志或公共剪贴板。

```sh
(
  set -eu
  first="$HOME/DevKeyReview/test"
  second="$HOME/DevKeyReview/preview"
  list=$("$tool" inbox "$first" "$second")
  printf '%s' "$list" | /usr/bin/pbcopy
)
```

3. 将清单完整传到 iPhone，点「离线发布审批」→「粘贴待审清单」。核对站点数、总数、导出和候选版本数量。列表里逐项显示 Worker、域名、运行编号、尝试次数和申请编号。清单头的数量与 SHA-256 可发现复制错误。**任何人都可以构造清单，必须从可信渠道另行核对来源和内容。**
4. 点选一项，独立核对提交、完整 ZIP 摘要和目标。若是[上传候选版本](OIDC.md#上传单个-worker-的候选版本)，还要核对 Cloudflare 账号、脚本、数据库和限流范围，再点「已核对账号和脚本，继续」。返回清单会重置这项确认。导出与上传的签名不能互用。
5. 对选中项签名，复制成功后按屏幕上的域名和完整编号交回对应的发布目录，按下节执行 record 并确认状态。申请可能已经在发布端被取消或处理。请先核对，避免重复签署。下一项需在发布机重新生成清单。

**清单何时清空**。申请自创建起 15 分钟内可核对，切换页面不会续期。浏览清单时，任一项到期即清空整份列表。已打开的详情按本条申请期限处理，返回清单会重新核对所有条目。点「清空待审清单」「取消核对」、尝试签名、退出离线页或把应用切到后台都会清空手机内存中的待审内容。应用不会清空系统剪贴板。手机不保存决定副本，也不会自动提交。

**无法生成或粘贴时**。确认各目录未被其他发布操作占用、公钥相同、站点不重复且至少有一笔 pending。已批准、拒绝、取消、消耗或过期的项目不收入清单。超过上限时分开选择目录。没有完整结果时命令返回非零，之前的剪贴板内容可能仍在，请勿继续粘贴。运行 inbox 不联网、不创建申请或消耗批准，会像 open 一样记录已观察到的时间以检查时钟回拨。手机只接受完整的 `dk-review-list-1` 清单，普通单行申请仍点「粘贴发布申请」。若线上状态有变化，先刷新发布机状态。

### 真机检查待审清单

使用两个隔离测试域名和两份待审申请。用真机选择第二个站点，取消一次生物识别，检查无新签名。重新取得清单，在两个站点间来回切换，检查没有沿用上一次的确认。拒绝其中一项并只交回对应目录，检查另一项仍为 pending。再生成一次清单，核对只剩一项。另测一次切后台和过期。若测试涉及候选版本，只核对详情后取消，无需向 Cloudflare 提交。自动化使用测试密钥与模拟服务，真机结果需单独记录。

## 登记和导出

```sh
printf '完整申请 ID > '
read -r id
pbpaste | "$tool" record "$gate"
"$tool" status "$gate" "$id"
```

核对 ID、状态、域名、Worker、完整 SHA、运行及 artifactSha256。record 从签名找出原申请，先到的有效决定生效。只在预期编号显示 approved 且仍在期限内时执行导出。输出固定在私有目录，原件保持不变。

```sh
"$tool" export "$gate" "$id" "$sha" "$run" "$attempt" "$zip"
"$tool" status "$gate" "$id"
cmp "$gate/$id.zip" "$zip"
shasum -a 256 "$gate/$id.zip"
```

used 表示这次批准已消耗。必须另查导出文件、大小和独立来源的摘要。工具先把使用状态落盘才发布文件。若断电或写入失败，used 可能没有副本。先核实操作记录和磁盘，确认没有交付后重新发起审批。不要改写数据库或从备份恢复旧批准。若需停止一个 pending 或 approved 申请，运行下列命令并核对 cancelled。已导出的副本不会被撤回。

```sh
"$tool" cancel "$gate" "$id"
"$tool" status "$gate" "$id"
```

## 在发布机核对 GitHub 来源

如果从 GitHub.com 的公开仓库发布，建议从一开始就使用专门的 GitHub 目录。手机审批仍用上面的离线界面。发布机在申请和导出前分别联网核验。若无法独立确认审批公钥、仓库数字 ID 或源代码，请停止操作。

### 绑定仓库

从受信任的 GitHub 组织或账号核实仓库全名和数字 ID。先从可信来源下载本工具，按前面的说明编译。下面演示用 macOS 终端配置一个**新**目录。域名和 Worker 是虚构的预发布值。替换全部站点信息，复制本人手机的专用发布公钥后执行。Linux 可直接重定向公钥文件。示例中的 gh 只用于管理员查询公开元数据，发布工具不调用 gh。

```sh
repo=ZhichengHuang/DevKey
gh api --hostname github.com "repos/$repo" --jq '[.full_name,.id,.private]'
```

核实返回的仓库、数字 ID 和公开状态后继续。从可信渠道再核对一次公钥指纹。以下指令不需要 Cloudflare 账户权限。

```sh
umask 077
tool="$HOME/.cache/devkey-review/debug/devkey-review"
gate="$(cd "$HOME" && pwd -P)/accounts-github-review"
repo_id=1493347525
pbpaste | "$tool" init-github "$gate" "$repo" "$repo_id" devkey-accounts.example.org staging-worker
```

init-github 仅初始化本地规则。它不会自动识别仓库或迁移离线目录。首次核对时，若名称一致但数字 ID 不同，会拒绝申请。目录版本 2 强制要求核验来源，旧版工具无法打开。原有版本 1 目录仍可离线使用，不接受新的联网命令。切换前须结束旧流程、封存旧目录并独立核对历史拒绝记录。若发布人员仍能从旧目录或原始 ZIP 上线，单独使用本工具无法阻止绕行。

### 选择和核验归档

在仓库的 Actions 中打开成功的账号构建，确认是 main 上的 accounts.yml。从运行页面下载名称为 DevKey-accounts-加完整提交号的**原始构件 ZIP**，关闭浏览器的下载后自动解压功能。不要使用重新压缩的文件、内部 DevKey-accounts.zip 或整个预览验证包。构件默认保留 7 天。例子中的运行会过期，请替换成已核实且尚未过期的运行 ID 和路径。

```sh
run=48974934464
archive="$HOME/Downloads/DevKey-accounts-a1578b2c942cf9357b1232d4aae7ebd28a9182af.zip"
"$tool" check-github "$gate" "$run" "$archive"
```

check-github 只读，不创建申请，也不预留权限。核对以下结果后才可申请。

| 输出 | 核对内容 |
| --- | --- |
| repository、sha、run、attempt | 仓库、提交、运行编号和尝试次数。只支持首次运行。若发生重跑，请从可信代码发起一次新的构建 |
| github.repositoryId、github.workflowId、github.artifactId | GitHub 返回的数字标识。还须核对 main、提交差异和工作流文件本身 |
| github.archiveSha256、github.expires | 下载的原始 ZIP 的完整摘要和 GitHub 到期时间，时间为 Unix 秒 |
| artifactSha256 | 内层 DevKey-accounts.zip 的摘要。与手机所示的 ZIP 摘要及最终导出文件核对 |

### 发起和导出

```sh
"$tool" request-github "$gate" "$run" "$archive" | pbcopy
"$tool" open "$gate"
```

检查 open 有没有本次申请，记下编号。没有预期记录时不要把剪贴板旧内容送到手机。按上文在 iPhone 上逐项核对并签名，复制决定到发布机。手机不联网检查 GitHub，也不显示外层 ZIP 摘要或仓库数字 ID。它签署的是审批目标、仓库全名、提交、运行及尝试次数、内部 ZIP 摘要和本次申请信息。外层构件信息由发布机核对。

```sh
printf '完整申请 ID > '
read -r id
pbpaste | "$tool" record "$gate"
"$tool" status "$gate" "$id"
```

只在该编号状态为 approved，且站点、Worker、提交、运行、内部摘要及 githubAtRequest 均匹配时继续。githubAtRequest 反映申请时的来源，不代表当前仍可导出。审批时限、拒绝和取消规则与离线方式相同。

```sh
"$tool" export-github "$gate" "$id" "$run" "$archive"
"$tool" status "$gate" "$id"
shasum -a 256 "$gate/$id.zip"
```

导出前会重新查询 GitHub，并要求来源、原始归档及批准的内部 ZIP 完全一致。核对失败时不消耗批准，仍应先查 status。若已显示 used，按前文的写入失败流程处理。若已过期或运行发生变化，不能以离线命令代替。这里的 offlineReviewOnly 表示只接受手机离线签名并导出副本，不表示发布机未联网。

### 数据和限制

- 仅 check-github、request-github、export-github 联网。每次成功核验向 api.github.com 发送三次只读 HTTPS GET，按顺序读取运行、构件清单和同一运行。请求路径包括本地规则里的仓库全名和指定运行编号。DevKey 不读取 GitHub 令牌或登录 Cookie，不上传包、审批公钥、签名、域名或 Worker 名。沿用系统信任根，网络环境的代理可能处理连接。拒绝重定向、压缩响应、超过 256 KiB 的 JSON 以及 HTTP 日期和本机相差超过 60 秒的响应。遇到限流或时钟错误时停止，检查后再试。
- 仅接受同一公开仓库中 main 分支通过 push 或 workflow_dispatch 触发且成功完成的 .github/workflows/accounts.yml。要求只有一个未过期构件，匹配仓库、来源、提交、名称、时间、大小和 SHA-256。构件元数据没有标识第几次运行尝试，故拒绝重跑。归档大小上限同为 8 MiB。
- 此核验依赖 GitHub API、系统时钟和本机私有状态。init-github 不验证构建证明、GitHub OIDC、提交签名、工作流是否安全、当前分支头或线上部署结果。审批人仍需独立审查代码和实际发布目标。仓库转移、更名或变更发布计划后，停止旧流程并重新核对。

## 期限和信任边界

- 申请限 15 分钟。批准从手机签名时间起最多 5 分钟，不晚于原申请截止。决定时间早于申请或晚于发布机当前时间时拒绝登记。过期显示 lapsed。拒绝显示 rejected，在这个目录内持续阻止该提交。已用、取消和过期后可重新申请，需新签名。最多 5 个未结束申请，同一提交仅 1 个。使用本地独占锁和原子替换，状态查询也会保存最近观测的时钟，发现时钟倒退时停止。
- 导出前重新验签，签名覆盖独立的协议标识、操作、规则、审批人指纹、GitHub 完整 SHA、运行 ID、尝试次数、ZIP 摘要、随机申请 ID 和时间。工具只接受当前版本账号构建的 12 个固定条目，检查 REVISION、清单和内容，压缩包上限 8 MiB，展开总量上限 16 MiB。它没有验证实际云端绑定、数据库或配置，包外改动不在批准范围内。
- 主机管理员、时钟和本地磁盘受信任。能替换或回滚目录的人可以绕过本地记录。不可多机复制运行，也不要把导出的副本视作授权凭据。每个目录最多 4096 条记录。升级前先检查 open 并取消待处理申请，停用旧二进制，保留私有目录。换机、换规则、遗失手机或生物识别重录时停用旧目录，重新核对新密钥并独立保留拒绝记录。新目录不会继承旧记录。卸载时停用工具并按本地审计要求归档目录，销毁未用的签名。
- 真机验收需分别验证拒绝、Face ID 取消、切后台、超时、错站点、重新录入生物识别、并发导出和导出中断。核实旧签名不能导出另一版本。当前自动化使用临时密钥和无界面手机界面，未证明真机或线上部署可用。
