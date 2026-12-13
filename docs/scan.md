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

命令在当前目录新建权限为 0600 的 **shipkey.draft.json**，不会替换已有文件或链接。请在本机私下检查草稿，避免将其提交到仓库。与普通报告不同，草稿会包含变量名和原配置中已有的自定义内容。新发现的环境变量只写字段名，原值和 op:// 地址不从环境文件复制。终端成功时只显示 draftCreated 和 activeConfigChanged。

- 没有 shipkey.json 时使用指定项目名和默认 vault 值 shipkey。
- 已有 shipkey.json 时，参数必须匹配其中的 project。已有字段即使移动到了其他服务商也保留原归属。已有的 vault、backend、服务商权限、targets、自定义字段和 rotation 保留。新发现的字段按推断的服务商追加。草稿不会自动推断远程收件方。发布前需分别复核目标、字段与权限，特别是普通配置和命名相似的变量。
- 发现重复的环境定义、无法解析的工作流引用、重复 JSON 键、文件不安全或已有草稿时拒绝写入。原配置和输出大小均限制为 128 KiB。草稿允许从含 literal 的文件提取字段名，不接受 --check。命令不会启用草稿、连接密钥库、同步、部署或改写原有环境文件。
- 重新生成时，请先把检查过的旧草稿移到安全位置。不要直接将草稿当作经审查的权限清单。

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

项目模式参考 [ShipKey 项目扫描](https://github.com/chekusu/shipkey/tree/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/src/scanner)。草稿合并参考 [ShipKey mergeConfigs](https://github.com/chekusu/shipkey/blob/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/src/config.ts)，保留已有权限提示，未实现目标自动推断、密钥库迁移、同步和回滚。当前命令不能验证引用可读取或替换应用运行时的环境变量。不要因为扫描成功就删除原有配置。

### 对照 ShipKey 的项目样本

在仓库根目录以普通用户执行。第二行在临时目录构造虚构项目，不需要真实项目配置、账号、网络或上游运行时。

```sh
cargo build --locked --manifest-path devkey/Cargo.toml --bin devkey
python3 -I checks/shipkey-project.py "${CARGO_TARGET_DIR:-devkey/target}/debug/devkey"
```

[复测程序](../checks/shipkey-project.py)记录了 ShipKey 5f0f7d6 的预期结果。生成基准时，用上游的 scanWorkflows、scanWrangler、scanPackageJsons、parseDotenv、groupByProvider、inferPermissions 和 mergeConfigs 处理同一批虚构输入。三个配置格式分别搭配八条命令，共 24 组。对照六个字段的归属、21 种权限名称的集合，以及原有的目标、轮换规则、密钥库、后端和自定义字段。复测另行检查每条命令的来源、草稿权限和重复生成拒绝。

对照忽略提示的排列顺序、相同权限的多次出现、服务商指南和网址。上游可按权限名称去重，项目报告保留不同来源。上述输入从已有配置保留部署目标，不测试新目标推断、密钥库可用性或云端权限是否实际生效。
