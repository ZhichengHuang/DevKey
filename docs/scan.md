# 本地检查项目的环境配置

在准备把开发密钥迁入密钥库时，用 `devkey scan` 对照模板定位缺少、重复和可能仍保存明文的行。直接在 Mac 普通用户终端运行，无需配对、启动 Mac 服务或注册账号。默认只读取当前目录中明确指定的文件。选择 --project 后会在项目内查找下文列出的配置文件，不联系服务商、钥匙串或云端，不运行项目代码，不会改写现有文件。只有显式使用 --draft 才新建草稿。

## 先用示例试跑

在已核实的应用中找到辅助程序，按安装位置修改下方路径。只在新建临时目录做演练。示例中的引用是虚构的。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
(
  set -eu
  umask 077
  cd "$(mktemp -d)"
  printf '%s\n' 'OPENAI_API_KEY=' 'ANTHROPIC_API_KEY=' > .env.example
  printf '%s\n' 'OPENAI_API_KEY=op://demo/app/token' 'PORT=8080' > .env
  "$helper" scan --compare .env.example .env
)
```

第一份文件的第 2 行只在模板中出现。第二份文件的第 2 行只在本地出现，并被标记为 literal。这里的 8080 是普通配置，所以看到 literal 只代表需要人工分类。第 1 行的引用形式符合约定，程序没有向密钥库验证其内容。引用中的密钥库和条目允许内部 ASCII 空格。需要比对项目、环境和条目位置时，请用[逐行引用核对](vault-review.md#逐行核对本地引用)。

## 检查自己的项目

先进入有权检查的项目目录。仅选择本次需要核对的文件。不要把密钥放到命令参数、文件名、终端录屏或 Codex 对话中。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
"$helper" scan .env.local .dev.vars
"$helper" scan --compare .env.example .env.local
"$helper" scan --check --compare .dev.vars.example .dev.vars
```

- 普通扫描允许 1 至 16 个不同文件名。文件名只能为 .env、.dev.vars 或加点号后缀的变体。后缀只接受英文字母、数字、点、下划线、中划线。禁止路径、目录、递归和符号链接。请显式列出文件，不使用通配符。
- --compare 要求恰好两份文件。先传模板，再传实际配置。以点分隔的文件名中含独立的 example 或 template 段时视为模板。按区分大小写的完整变量名比较，不比较值，不假定两份文件中的行顺序一致。
- 默认输出一份 JSON，检查顺利完成即返回 0。需要严格检查时把 --check 放在第一个文件或 --compare 之前。若 checkPassed 为 false，仍输出完整报告并返回非零。读取失败或语法不支持时整体失败，标准输出不返回部分结果。错误中的文件序号从 1 开始，行号 0 表示文件级编码或换行问题。
- 仅允许当前用户拥有的单链接普通文件，每份最多 128 KiB、1024 个赋值项，变量名最长 256 字节。支持 UTF-8、开头的 BOM、LF 和 CRLF、export、单引号、双引号与跨行引号。未加引号时，空白后的 # 开始注释。不会求值变量替换、命令替换或插值。不能用于完整 shell 脚本。

## 检查项目及部署权限

进入自己有权审查的项目根目录，确认不会包含无关项目。项目根目录须有 .git、Cargo.toml、package.json、pyproject.toml、go.mod 或支持的 Wrangler 配置之一。使用普通用户终端运行，不能叠加路径或 --compare。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
"$helper" scan --project
"$helper" scan --check --project
```

- envFiles 按目录内文件名排序、深度优先编号。项目检查覆盖子项目中的 .env 和 .dev.vars 文件及其受支持变体。若需确认具体文件，进入子目录对明确指定的文件重新运行普通扫描。
- workflowReferences 按服务商统计根目录 .github/workflows 下 YAML 文件中的引用次数。识别表达式中的 secrets.NAME 和单引号常量索引，忽略 GITHUB_ 前缀。重复引用分别计数。动态索引、继承和部分无法解析的引用进入 unresolvedWorkflowReferences。它不会访问 GitHub，无法判断变量是否已配置。表达式匹配是启发式的，复杂表达式请人工核对。
- hints 汇总服务商、可能涉及的权限和来源，按三项去重。程序从 package.json 的 dependencies 和 devDependencies 推断 AWS、Supabase 和 Stripe 相关权限，从 wrangler.toml、wrangler.json、wrangler.jsonc 的顶层和 env 绑定以及 Wrangler Action 命令推断 Cloudflare 相关权限。只列出从环境变量或工作流引用中识别到的服务商。跨子项目聚合可能多报，特别是列出只读资源也可能提示 Edit。请按具体操作逐项收窄。程序不会申请、授予或更改这些权限。
- --check 要求至少一个环境变量或已识别的工作流引用，所有环境配置文件都含赋值，没有重复定义、literal 和已发现的未解析引用。权限提示本身不会导致失败。结果不能证明不存在其他敏感信息、工作流有效或满足最小权限。
- 跳过隐藏目录（根目录的工作流除外）、依赖缓存、vendor、dist、build、target 和 coverage 等目录，不跟随链接。仅扫描同一文件系统和当前用户的目录。最多 16 层、32768 个目录项、128 份输入、合计 4 MiB 和 8192 个环境变量行。每份文件仍受上文限制。候选文件为链接、格式不支持、YAML 别名或超过限额时整次失败。解析器可能在内存中保留临时副本。命令不执行脚本、不写 shipkey.json。

## 检查 Git 跟踪和忽略状态

提交前，在**自己信任的 Git 工作区根目录**运行下面的命令。把脚本路径换成验证包或已核实源码中的绝对路径。使用与辅助程序相同版本的[检查脚本](../devkey/check-git.sh)。无需管理员权限、GitHub 登录或网络。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
script=/absolute/path/to/DevKey/source/devkey/check-git.sh
bash "$script" "$helper"
```

脚本在普通用户终端调用本机 Git，将三份路径清单通过管道交给 Rust 命令 `scan --project --git`。Git 会读取用户和仓库配置，请检查 Git 来源和操作目录。DevKey 沿用项目扫描的文件范围，不启动 Git、不暂存文件，也不会改写忽略规则。不要直接在终端运行等待二进制输入的 --git 命令。

输出中的 git.files 使用 fileIndex 对应 envFiles 里的 index。文件编号只在本次报告内有效。检查前后保持工作区不变。

| state | 含义 | 处理建议 |
| --- | --- | --- |
| tracked | 仍在 Git 索引中，即使后来加了忽略规则 | 暂停提交并核查是否曾经公开。若凭据已经暴露，应在服务商处撤销并更换。单改 .gitignore 无法清除历史。 |
| not_ignored | 未跟踪，也未被当前忽略规则排除 | 在提交前确认用途与忽略规则，避免误加。 |
| ignored | 当前 Git 报告为已忽略 | 仍需检查文件访问权限、备份和既有提交。 |

- 仅对非模板中含 literal 且属于前两种状态的文件标记 exposedLiteral。exposedFiles 是此类文件数。端口号等普通值也会被标记。模板即使未标记风险也需检查。脚本末尾可加 `--check` 启用完整项目检查。忽略文件中的 literal 仍会导致严格检查失败。
- 只比较工作区文件和当时的路径清单。不会读取索引内的文件内容、历史提交、远程仓库或密钥库。sourceVerified 固定为 false。错误仓库、并发变化或伪造输入都可能影响结果。Git 操作不具备整体快照保证。
- 输入由三组 NUL 分隔的路径组成，依次对应已跟踪、未忽略和已忽略文件，每组以空记录结尾。最多 4 MiB、32768 条、每条 4096 字节。重复路径、未识别的文件名、输入不完整或扫描到的文件在清单中缺失会中止检查。unmatchedPaths 表示 Git 列出但未扫描的路径数，例如已删除的跟踪文件或跳过的目录。非零时严格检查失败。请核对仓库范围、子模块和文件名大小写。
- 在一次临时 Git 仓库对照中，用 [ShipKey 5f0f7d6 的 buildStatus](https://github.com/chekusu/shipkey/blob/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/src/commands/status.ts) 比较 60 项虚构输入，56 项一致。其余 4 项中，ShipKey 将 `op://bad` 视为引用，DevKey 因其结构不完整额外提醒。两边的模板命名、扫描范围和引用识别规则仍有差异，不保证任意项目都相同。

在可信源码根目录可用[离线测试](../checks/git-exposure.py)重放这些预期结果。测试会创建一个临时仓库，核对文件状态、脱敏、严格检查及 Git 索引保持不变。无需安装 ShipKey。

```sh
cargo build --locked --manifest-path devkey/Cargo.toml --bin devkey
python3 -I checks/git-exposure.py "${CARGO_TARGET_DIR:-devkey/target}/debug/devkey"
```

## 生成配置草稿

先使用只读的 --project 核对范围。确实要把字段名写入配置时，使用下面的命令，将 demo 换成项目标识。限 1 至 128 个英文字母、数字、点、下划线或中划线，不接受单独的点或双点。项目根目录不能向组或其他用户开放写入权限。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
"$helper" scan --project --draft demo
```

命令在当前目录新建权限为 0600 的 **shipkey.draft.json**，不会替换已有文件或链接。请在本机私下检查草稿，避免将其提交到仓库。与普通报告不同，草稿会包含变量名和原配置中已有的自定义内容。新发现的环境变量只写字段名，原值和 op:// 地址不从环境文件复制。未选择部署目标时，终端成功后只显示 draftCreated 和 activeConfigChanged。

- 没有 shipkey.json 时使用指定项目名和默认 vault 值 shipkey。
- 已有 shipkey.json 时，参数必须匹配其中的 project。已有字段即使移动到了其他服务商也保留原归属。已有的 vault、backend、服务商权限、targets、自定义字段和 rotation 保留。新发现的字段按推断的服务商追加。默认不推断远程收件方。发布前需分别复核目标、字段与权限，特别是普通配置和命名相似的变量。
- 发现重复的环境定义、无法解析的工作流引用、重复 JSON 键、文件不安全或已有草稿时拒绝写入。原配置和输出大小均限制为 128 KiB。草稿允许从含 literal 的文件提取字段名，不接受 --check。命令不会启用草稿、连接密钥库、同步、部署或改写原有环境文件。
- 重新生成时，请先把检查过的旧草稿移到安全位置。不要直接将草稿当作经审查的权限清单。

### 在草稿中推断部署目标

例如你在同一个项目中用 GitHub Actions 部署 Worker，希望把工作流密钥和 Worker 运行时密钥分开。先用 `scan --project` 检查范围，然后选下面一条命令。示例中的项目名、GitHub 仓库和 Worker 名需要替换。可单独使用一种目标。两种一起用时，先写 GitHub 参数。

```sh
"$helper" scan --project --draft demo --github owner/repository
"$helper" scan --project --draft demo --worker demo-worker
"$helper" scan --project --draft demo --github owner/repository --worker demo-worker
```

- **GitHub**　从根目录 `.github/workflows` 中可静态识别的 `secrets.NAME` 和 `secrets['NAME']` 收集字段。排除 GitHub 提供的 `GITHUB_*`。同一字段多次引用只计一次。含 `environment` 的作业引用的名称会从仓库候选中排除，详见下文。工作流仍然无法证明其余名称属于仓库或组织，采用前请自行确认。
- **Cloudflare 根目标**　单独使用 `--worker` 时，根目录需要恰好一份支持的 Wrangler 配置，顶层 name 必须与参数完全相同。只用根目录 `.dev.vars` 中的名称。不会把子目录、模板、`.dev.vars.prod`、普通 `.env` 的字段追加到 Worker。它们仍可能进入 providers 清单。检测到 Pages 配置、顶层 vars 与候选名称冲突或找不到字段时停止。请另行检查其他资源绑定、实际部署参数和账户。普通配置也可能出现在 `.dev.vars` 中。
- **已有目标**　数组保留原顺序，按名称排序追加尚未配置的字段。手工编写的别名对象完整保留，不会增加映射或替换来源。无关目标保持原样。目标模式最多接受 1024 个项目字段。配置含重复归属、仅大小写不同的字段、GitHub 仓库大小写冲突或目标不明确时，请先核对原配置。任一选定目标失败都不产生草稿。

**从 origin 识别 GitHub 仓库**　也可将 `--github owner/repository` 换为 `--github-origin`，通过标准输入提供一个无凭据的远程地址，最多 512 字节。支持 `https://github.com/owner/repository.git`、`git@github.com:owner/repository.git` 和 `ssh://git@github.com/owner/repository.git`，末尾可省略 .git。只在已核实 Git 程序、配置和远程地址的可信仓库中使用以下管道。若地址中有用户名、令牌或查询参数，请改用上面的仓库名。DevKey 不执行 Git，也不核实仓库的所有权。

```sh
git remote get-url origin | "$helper" scan --project --draft demo --github-origin
```

**查看结果**　成功时，终端的 targetReview 按服务分别列出 detected（本次识别）、added（新追加）、aliasMapPreserved（已有别名表）和 unmapped（别名表未覆盖的名称数）。例如识别 3 个，手写映射中只有 1 个，则 added 为 0，unmapped 为 2。请在私有编辑器中查看 shipkey.draft.json，逐项核对 targets、别名和来源。命令不会读取远程名称、执行部署或将字段值写入草稿。人工审核并采用配置后，可用 [vault target](destinations.md) 继续离线核对。

### 限制 GitHub 仓库的密钥来源

例如开发和生产密钥库里都有 BUILD_TOKEN，但个人私有测试仓库只应使用开发值。在仓库参数之后、Worker 参数之前加 `--github-source dev`。下面任选一种，均只生成本地草稿。

```sh
"$helper" scan --project --draft demo --github owner/repository --github-source dev
git remote get-url origin | "$helper" scan --project --draft demo --github-origin --github-source dev
```

检查草稿顶层有 `"devkeyGitHubSources": {"owner/repository": "dev"}`，并核对 `targets.github` 的字段和别名。来源名接受 1 到 32 个小写英文字母、数字或下划线。开发和生产分别写 dev 和 prod，不接受 development、production、local、template 或 example。仓库名大小写须与目标一致。再次为同一仓库生成目标草稿时必须重申原来源，旧目标中的名称必须仍能从工作流逐项识别。需要换来源时请单独复核并修改正式配置。

采用后先执行 `"$helper" vault target dev github owner/repository`，应看到 `environmentBound` 为 true。改用 prod 应失败。未绑定的其他仓库仍可从任意符合映射的环境取值。此限制由当前 DevKey 在本地读取配置时执行，旧版本或其他客户端可能忽略它。请保护正式配置并复核更改。远程目标仍是仓库级 Actions 密钥，DevKey 不会创建 GitHub Environment 或配置审批规则。

**工作流中的部署环境**　指定仓库生成草稿时，无论是否绑定来源，DevKey 都会排除在 `jobs.<job>.environment` 作业中直接引用的密钥名，包括动态环境名和对象形式。若 BUILD_TOKEN 在普通作业和部署作业里都出现，同样排除，名称仍留在 providers 供人工检查。报告中的 `environmentReferencesExcluded` 只在有排除项时出现，按去重后的名称计数。若无候选项、旧目标或其来源别名与排除项冲突，命令停止并保留原配置。此检查无法从工作流顶层变量的间接使用、可复用工作流或组织权限推断真实来源。它只影响草稿生成，已有正式映射需要另行审查。

### 分开配置多个 Worker 环境

如果同名字段在开发和生产中取值不同，可用 `--worker-env 环境名 Worker名` 指定每一对关系。下面的例子用临时目录和虚构值演示。先将 helper 设为已经核实的 DevKey 辅助程序绝对路径。不会接触真实密钥库或 Cloudflare。

```sh
(
  set -eu
  umask 077
  cd "$(mktemp -d)"
  cat >wrangler.toml <<'TOML'
name = "demo"
[env.development]
[env.staging]
[env.production]
name = "demo-live"
secrets.required = ["TOKEN", "LIVE_ONLY"]
TOML
  printf 'TOKEN=\nDEV_ONLY=\n' > .dev.vars.development
  printf 'TOKEN=\nSTAGE_ONLY=\n' > .dev.vars.staging
  printf 'TOKEN=\nLIVE_ONLY=\n' > .dev.vars.production
  "$helper" scan --project --draft demo \
    --worker-env development demo-development \
    --worker-env staging demo-staging \
    --worker-env production demo-live
  cat shipkey.draft.json
)
```

| Wrangler 环境 | 只从此文件选字段 | Worker | DevKey 密钥库环境 |
| --- | --- | --- | --- |
| development | .dev.vars.development | demo-development | dev |
| staging | .dev.vars.staging | demo-staging | staging |
| production | .dev.vars.production | demo-live | prod |

**核对结果**　草稿里的 `targets.cloudflare` 为每个 Worker 保留自己的字段列表。TOKEN 应出现在三份列表中，LIVE_ONLY 只出现在 demo-live 中。providers 仍汇总整个项目。终端的 `targetReview.workerEnvironments` 只按命令行中各个 `--worker-env` 的顺序显示统计，不输出环境名、目标名或字段名。手写别名保留，若 unmapped 非零，请先处理遗漏。命令不会激活草稿。

**如何选择**　根目录只能有一份支持的 Wrangler TOML、JSON 或 JSONC。必须有顶层 name 和对应的 env 配置。指定环境的 name 优先，省略时按 Wrangler 4 的规则拼成 `顶层名称-环境名`，必须与命令行提供的 Worker 名一致。不会用默认变量文件、其他环境、模板、子项目或 .local 文件补缺。选择环境的 vars 不能与选定字段同名。配置了 secrets 时，required 必须与该环境文件的字段集合完全相同。请另行核实账户、部署时覆盖参数和资源绑定。

**使用限制**　可与 GitHub 选项和根 Worker 一起使用，GitHub 选项先写。一次最多选择 8 个 Worker，根目标也算一个。环境名支持 1 至 32 个小写英文字母、数字或下划线，保留 local、example、template。development、production 分别对应 dev、prod，其他名称原样保留。同一目录不能同时选择对应同一个密钥库环境的两项。发现重名 Worker、旧式 legacy_env、所选环境无字段、已有绑定冲突、旧目标中存在当前环境没有的字段，或任何一项验证失败时，不生成草稿。

**启用后**　新字段 `devkeyWorkerEnvironments` 将选定的 Worker 名对应到密钥库环境。保留这一项并使用支持它的 DevKey 版本。以上游 ShipKey 或旧工具处理该文件时，不能依靠它阻止跨环境同步。该字段不限制 Cloudflare 账户权限，也不会分隔 GitHub Actions 仓库密钥。原有未绑定目标和单独的 `--worker` 保留原规则。使用自己的项目时，先私下检查草稿、别名及目标，采用后按[部署目标说明](destinations.md#cloudflare-workers)运行 `vault target prod cloudflare demo-live`。改用 dev 应被拒绝。

### 为多个子项目分别选择 Worker

在同一仓库部署多个 Worker 时，每个目标使用一组 `--worker-env-at DIR ENV NAME`。DIR 相对于运行扫描的项目根目录。ENV 是 Wrangler 环境名，NAME 是部署时预期使用的完整 Worker 名。目录只用于匹配此次扫描结果，不会写入草稿或作为独立的密钥库。

下面的例子将两个服务都绑定到 prod。只在临时目录生成草稿，示例字段均为空，不需要 Cloudflare 账号。按本机路径调整第一行。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
(
  set -eu
  umask 077
  cd "$(mktemp -d)"
  printf '{}\n' > package.json
  mkdir -p services/accounts services/gateway
  cat > services/accounts/wrangler.toml <<'TOML'
name = "demo-accounts"
[env.production]
secrets.required = ["ACCOUNT_TOKEN"]
TOML
  cat > services/gateway/wrangler.json <<'JSON'
{"name":"demo-gateway","env":{"production":{"name":"demo-edge","secrets":{"required":["EDGE_TOKEN"]}}}}
JSON
  printf 'ACCOUNT_TOKEN=\n' > services/accounts/.dev.vars.production
  printf 'EDGE_TOKEN=\n' > services/gateway/.dev.vars.production
  "$helper" scan --project --draft demo \
    --worker-env-at services/accounts production demo-accounts-production \
    --worker-env-at services/gateway production demo-edge
  cat shipkey.draft.json
)
```

检查 `targets.cloudflare`。demo-accounts-production 只应包含 ACCOUNT_TOKEN，demo-edge 只应包含 EDGE_TOKEN。两者在 `devkeyWorkerEnvironments` 中均为 prod。报告里的 `workerEnvironments` 按命令参数顺序统计。和根目录选项共用 8 个目标的上限。根目录仍使用 `--worker-env`，GitHub 参数放在所有 Worker 之前。

- 每个选中目录必须有且只有一份受支持的 Wrangler 配置，并有同目录的 `.dev.vars.环境名`。不会从父目录、子目录、其他项目或其他环境补字段。若同一部署名还出现在另一个选中目录的顶层或其他环境中，整个草稿都会被拒绝。
- 使用相对目录名，按实际大小写填写。最多 16 层、共 512 个 ASCII 字符。每段限 1 至 128 个字母、数字、点、下划线或短横线，不能以点或短横线开头。路径之间用单个斜杠分隔。不要使用绝对路径、符号链接、隐藏目录、缓存目录或末尾斜杠。
- 不同目录同时选择相同密钥库环境时，来源字段不能重叠。未绑定来源的根 Worker 视为可使用任意环境。若两个服务都叫 TOKEN，可在正式配置中为它们分别保留手写别名，如 `{"TOKEN":"ACCOUNT_TOKEN"}` 和 `{"TOKEN":"EDGE_TOKEN"}`，先在 providers 核对两个不同的来源。已有别名表不会自动补全，出现 unmapped 请先人工检查。
- 冲突检查只覆盖本次一起选择的目录，项目的 providers 仍汇总全仓库。请一次列出要相互核对的目标，并独立复查其他旧映射。采用草稿前核对账号、实际部署目录、覆盖参数和密钥来源。此命令不执行项目脚本、不启动 Wrangler、不发布配置。

**离线复测**　在源码根目录构建 devkey 后运行 `python3 -I checks/worker-environments.py "${CARGO_TARGET_DIR:-devkey/target}/debug/devkey"`。可在末尾附加可信的本地 Wrangler 4.173.1 软件包目录，使用 Node.js 24 调用其配置解析函数。覆盖三种格式、显式命名与默认命名、三个环境，共 18 项根目录和 12 项子项目名称与必需字段对照。DevKey 另做 90 次密钥库环境选择检查。不运行 Wrangler 部署命令。

### 绑定 Worker 的账号和脚本

如果多个 Cloudflare 账号有同名 Worker，或删除脚本后又用原名创建了一个新脚本，可提前把审核过的目标固定在配置中。在相应的 `--worker`、`--worker-env` 或 `--worker-env-at` 后紧接 `--worker-pin CF_ACCOUNT SCRIPT_TAG`。一个参数组只作用于紧邻的前一个目标。多目标时请分别指定。

从可信的测试账号独立核对账号 ID 和服务元数据里的 `default_environment.script.tag`。两者应为不同的 32 位小写十六进制标识，不能全为零。不要用版本号、部署编号或 API Token。标识会出现在终端历史和进程参数中。权限要求见[同步前提](worker-sync.md#前提)。

**离线试跑**　示例使用虚构标识，只在新建的私有临时目录中将样本草稿改名为测试配置。不会读取账号、使用令牌或部署脚本。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
(
  set -eu
  umask 077
  cd "$(mktemp -d)"
  account=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
  tag=bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb
  cat > wrangler.toml <<'TOML'
name = "demo"
account_id = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
[env.development]
name = "demo-worker"
TOML
  printf 'API_KEY=\n' > .dev.vars.development
  "$helper" scan --project --draft demo \
    --worker-env development demo-worker --worker-pin "$account" "$tag"
  mv shipkey.draft.json shipkey.json
  "$helper" vault target dev cloudflare demo-worker --worker-pin "$account" "$tag"
  printf '%s\n' '[{"name":"API_KEY","type":"secret_text"}]' |
    "$helper" vault audit dev cloudflare demo-worker --worker-pin "$account" "$tag"
)
```

第一步预期显示 `workerIdentityBound: true`，后两步应有 `workerPinMatched: true`。换成另一个有效的测试 tag 后，带参数的检查应失败。实际使用时请先在本地独立审阅草稿和当前配置，保留备份，不要直接覆盖原件。

- 生成草稿时，如果 Wrangler 配置声明了 account_id，先用选定环境的值，未声明时继承顶层值。与命令参数不符时拒绝整个草稿。没有 account_id 时以本人提供的标识为准。DevKey 不读取 Wrangler 登录信息或命令行覆盖参数。
- 草稿的 `devkeyWorkerIdentities` 以目标名为键，保存带版本标识、Worker 名、账号 ID 和脚本 tag 的 SHA-256 摘要。不会因这个选项把原始账号 ID 和 tag 写入草稿。摘要用于一致性检查，不能防止有写权限的人替换配置。旧版工具可能忽略此字段。
- 重新选择已有绑定时，必须提供与原绑定一致的两项标识。缺失、改号、换脚本、重复指定或配置损坏都会停止生成。未选中的目标保留原绑定。确需迁移账号或重建脚本时，先结束旧同步任务，在隔离副本中重新审查目标和配置变化，再决定是否采用新配置。请勿直接删除正式绑定绕过检查。
- `vault target` 和 `vault audit` 不加参数时仍只核对映射或输入清单。加参数时，未绑定或与已存摘要不符都会失败。成功只说明本次输入匹配本地记录，不能证明名称清单来自这个账号，仍需检查 Wrangler 实际使用的账号和线上脚本。只要采用了绑定，DevKey 的[单次同步](worker-sync.md)和[分步同步](sync-run.md)会自动用各自原有的账号和 tag 参数进行检查。
- 可运行上文的离线复测脚本，用 18 份虚构映射检查账号继承及覆盖，并核对 36 次账号或脚本 tag 不符时的拒绝结果。Wrangler 只用于验证配置解析规则。

## 读懂报告

| 字段 | 怎样使用 |
| --- | --- |
| files[].index、rows[].line | 按命令参数中的文件顺序和原始行号定位。多行值使用起始行 |
| template | 根据文件名识别模板。模板中的非空占位值也会进行分类 |
| groupOrOtherReadBit | 文件模式中有组读或其他用户读权限位。请检查权限是否符合项目要求。没有核验父目录和 ACL，不能据此断定谁实际可读 |
| provider | 仅按变量名推断，未知为 General。服务商名称可能有误，不代表存在账号、密钥或访问权限 |
| kind | empty 为空值。referenceLike 为形式匹配的 op:// 引用。literal 是其余内容，包括普通配置、占位符、变量表达式和无法确认的引用 |
| duplicateOf | 同一文件中首次定义该变量的行号。重复项不做合并或覆盖 |
| difference.missingTemplateLines | 模板中存在而实际配置缺少的变量，返回模板中的首次定义行号 |
| difference.extraLocalLines | 实际配置中多出的变量，返回实际文件中的首次定义行号 |
| literalCount、duplicateCount | 全部输入的 literal 项数与重复项数 |
| checkPassed | 每份文件至少有一个赋值项，所有值均为空或像引用，没有重复项，若要求对比则两份文件的变量集合相同 |

referenceLike 只接受 op:// 后的三段或四段非空路径，段内限英文字母、数字、点、下划线和中划线，不接受单独的点或双点。含空格等其他形式需要人工复核。检查通过仍可能有空配置、无效引用、凭据被写在注释里或历史版本中。权限位不计入 checkPassed。只在约定文件仅含引用或空值时，把 --check 用于项目流程。

程序不输出路径、变量名、原值、引用目标、片段或值摘要。报告仍有服务商、行号等元数据，请保留在本地。程序短暂读取明文，结束分析后清零输入缓冲区，无法防止已控制本机或进程的攻击者读取内存。没有接入 MCP，其他本来就能读取这些文件的进程仍可自行读取。

## 迁移范围与回归

Rust 实现沿用 [ShipKey 5f0f7d6 的服务商顺序和匹配规则](https://github.com/chekusu/shipkey/blob/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/packages/core/src/providers/registry.ts)，参考其 [dotenv 解析器](https://github.com/chekusu/shipkey/blob/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/src/scanner/parsers/dotenv.ts)。[139 条虚构样本](../devkey/tests/fixtures/provider-hints.tsv)由上游解析器和 guessProvider 生成预期结果，覆盖全部 50 个服务商及 General。包含前缀规则、冲突顺序和多行输入。对于未闭合引号、引号后额外内容或不支持的语法，DevKey 会报错。该结果只覆盖受支持的子集。

```sh
cargo test --manifest-path devkey/Cargo.toml --locked --test scan
cargo test --manifest-path devkey/Cargo.toml --locked --bin devkey scan::
```

项目模式参考 [ShipKey 项目扫描](https://github.com/chekusu/shipkey/tree/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/src/scanner)。草稿合并参考 [ShipKey mergeConfigs](https://github.com/chekusu/shipkey/blob/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/src/config.ts)，保留已有权限提示。扫描命令不会迁移密钥库、同步或回滚。当前命令不能验证引用可读取或替换应用运行时的环境变量。不要因为扫描成功就删除原有配置。

### 对照 ShipKey 的项目样本

在仓库根目录以普通用户执行。第二行在临时目录构造虚构项目，不需要真实项目配置、账号、网络或上游运行时。

```sh
cargo build --locked --manifest-path devkey/Cargo.toml --bin devkey
python3 -I checks/shipkey-project.py "${CARGO_TARGET_DIR:-devkey/target}/debug/devkey"
```

[复测程序](../checks/shipkey-project.py)记录了 ShipKey 5f0f7d6 的预期结果。生成基准时，用上游的 scanWorkflows、scanWrangler、scanPackageJsons、parseDotenv、groupByProvider、inferPermissions 和 mergeConfigs 处理同一批虚构输入。三个配置格式分别搭配八条命令，共 24 组。对照六个字段的归属、21 种权限名称的集合，以及原有的目标、轮换规则、密钥库、后端和自定义字段。复测另行检查每条命令的来源、草稿权限和重复生成拒绝。

对照忽略提示的排列顺序、相同权限的多次出现、服务商指南和网址。上游可按权限名称去重，项目报告保留不同来源。这 24 组基准只检查原有目标。测试不验证密钥库可用性或云端权限。

另对照 [ShipKey 5d4e805 的 buildTargets](https://github.com/chekusu/shipkey/blob/5d4e8054c4bb3d16a0e588d61c81d75d4acb7e45/src/scanner/project.ts) 与 mergeConfigs。在以上 24 组样本上分别测试新建、追加、手写别名三种配置，共 72 组。默认使用固定预期值。若本机有该版本的可信 ShipKey 源码和 Node.js 24，可运行下列命令。脚本先核对六份上游文件的摘要，再在临时目录调用对应解析和合并函数，传入固定仓库名，不运行 Git 或上游安装脚本。

```sh
python3 -I checks/shipkey-project.py "${CARGO_TARGET_DIR:-devkey/target}/debug/devkey" /path/to/shipkey
```

这些样本的字段在输入中已按名称排列。这组对照只选择一个根 Worker，排序及多环境文件选择与上游可能不同。另用 Rust 测试拒绝带凭据的 origin、混淆的目标和跨环境合并，检查草稿能交给 vault target。
