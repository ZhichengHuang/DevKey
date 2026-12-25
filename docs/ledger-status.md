# 核对 ShipKey 的同步记录

已有 ShipKey 项目的用户可以从 Mac 上的 `~/.shipkey/synced.json` 查到哪些目标曾经同步、同步到了哪个环境，以及当时的时间。还可以选择一份已有的本地测试文件，逐项比较原版保留的短指纹。也可以[直接核对 1Password 条目](#直接比较-1password-中的当前值)或[直接核对 Bitwarden 当前值](#直接比较-bitwarden-中的当前值)。无需把记录导入 DevKey 或重新提交密钥。

**记录只代表这台机器上 ShipKey 曾经记录过的提交。** 它没有绑定密钥库账号、GitHub 仓库数字 ID、Cloudflare 账号或版本。目标被重建、从其他机器写入或配置改过别名时，记录可能已经失效。原版只保存 32 位短指纹，存在碰撞风险。相同结果无法证明原值相同，更不能证明线上值仍然一致。不要用本报告决定自动写入、轮换、删除或发布。

若需要同时核实密钥库字段归属、部署目标名称和历史记录，可改用 [project-status ENV --ledger](project-status.md#逐个目标核对同步记录)。

## 先用虚构数据验证

在 DevKey 源码根目录，选择已核对的辅助程序绝对路径。也可以直接运行预览包内的同名脚本。只在临时目录创建测试文件，无需初始化服务、登录账号或使用管理员权限。

```sh
helper="$HOME/Applications/DevKey.app/Contents/Helpers/devkey"
python3 -I checks/ledger-status.py "$helper"
```

## 读取原版记录

在已核实的 ShipKey 项目根目录，检查正式的 shipkey.json 与当时的配置及用户身份是否相符。先只查询时间与环境。辅助程序不会自动查找用户文件，也不会从 SHIPKEY_LEDGER 读取路径。请显式指定个人私有目录下 synced.json 的绝对路径。

```sh
"$helper" vault ledger-status dev "$HOME/.shipkey/synced.json"
```

- 对照 [project-status](project-status.md#读懂报告) 的序号解读 destinations。destinationPosition 在各类目标内编号，entries 中 position 为该目标内的位置，sourceFieldPosition 为项目配置中来源字段的序号，从 1 开始。
- 查找时保留配置中目标与别名的原始大小写，和 ShipKey 记录键一致。record 为 recorded 时，syncedAt 是原版记录的 UTC 时间。no-record 代表无匹配记录，other-environment 代表该目标位置记录的是其他环境。后两种情况不会展示时间，也不能据此断言远端缺失。
- 默认不打开任何 .env 文件。只有每个目标位置都存在本环境记录时才返回 0。没有配置目标、参数不合法、文件权限错误或记录损坏时，标准输出为空并返回非零。其余需要关注的结果会输出报告并返回非零。

## 可选的本地比较

只在自己控制的开发机中操作。若已有独立隐私保护的测试文件，且明确需要比较，才在上面的命令后追加 --compare 与一个带环境名的文件。不要为了生成报告从生产密钥库导出明文。

```sh
"$helper" vault ledger-status dev "$HOME/.shipkey/synced.json" --compare .env.dev
```

只读取明确选择的一个文件。字段按当前映射解析，支持别名、数组与配置中指向同一项目和环境的 1Password 引用。文件中已有的 op:// 引用不会被解密或执行。

| localComparison | 该位置的含义 |
| --- | --- |
| same-short-fingerprint | 当前本地文件的值与提交记录的短指纹相同 |
| different-short-fingerprint | 两者短指纹不同，检查文件来源、配置历史和密钥库当前状态 |
| absent、empty、reference | 文件中没有来源字段、值为空或值是引用，未作比较 |
| unsupported | 无法将值安全地解释为简单字面量，未作比较 |
| 未提供该字段 | 没有选择比较，或没有本环境的记录 |

differentCount 和 uncomparedCount 按目标位置统计，同一个来源在两处使用会计两次。显式比较时只要一项不同或无法比较，attentionRequired 为 true，退出码非零。不要直接重发。先核实目标和来源，再按[名称检查](project-status.md)、[DevKey 同步任务复查](sync-run.md#查看归档与核对变化)或各服务的部署历史排查。

## 离线核对两份同步记录

如果手边已有两台开发机的历史记录，或同一台 Mac 的两份备份，可用 `--peer` 在本机并排查看。准备两份来源已独立核实、分别存放在个人私有目录中的 synced.json，并核实当时的项目、别名和环境配置一致。不要把它们放入项目、上传给助手或保存在共享目录。命令不传输文件、不访问另一台机器、不合并记录，也不读取 DevKey 的任务归档。

```sh
first="$HOME/.shipkey/synced.json"
second="$HOME/Private/other-mac/synced.json"
"$helper" vault ledger-status dev "$first" --peer "$second"
```

第一份记录的状态和时间仍在每个位置的 record 和 syncedAt，第二份在同一行的 peer 对象中。只对当前项目配置中的位置做比较。没有本环境记录时不展示该侧时间，也不会自动使用其他环境的数据。两次指定同一个文件、文件格式异常或复读发现变化时拒绝输出报告。

| 输出字段 | 如何解读 |
| --- | --- |
| coverage | 每行的 both、primary-only、peer-only、neither 分别表示两边都有、仅第一份有、仅第二份有、两边都没有本环境记录。顶层用 both、primaryOnly、peerOnly、neither 汇总 |
| timestampOrder | 仅在两边都有记录时提供。primary-later 或 peer-later 表示哪份记录的 UTC 时间较晚，equal 表示时间相同。时钟误差、备份和其他客户端的修改都会影响判断 |
| fingerprintComparison | 同一盐值时比较两份短指纹。不同盐值时一律为 independent-salts，即使两段短指纹恰好相同。缺记录时为 incomplete |
| attentionCount | 需要核实的位置总数。按目标位置计数，每个位置最多计一次。替代单份报告中的 differentCount 和 uncomparedCount |

不加 `--compare` 时，只有每个位置都有两条本环境记录且都能直接比较、短指纹相同，才会返回 0。不同机器通常使用不同盐值，此时报告仍列出覆盖范围和时间，但会返回非零，**不能据此推断值有变化**。

如果已有安全的本地测试文件，可以加上以下选项分别核对两份记录。无需从密码库导出任何值。

```sh
"$helper" vault ledger-status dev "$first" --peer "$second" --compare .env.dev
```

此模式使用每份记录自己的盐值，分别检查 localComparison 与 peer.localComparison。只有所有位置的两项都为 same-short-fingerprint 时才会返回 0。两份记录之间的 fingerprintComparison 仍可能为 independent-salts。退出码不证明线上值、记录来源或部署顺序。请勿把比较结果接到自动重发或自动回滚。

## 离线命令的文件和隐私边界

- 记录与选定环境文件必须归当前用户所有，权限为 0400 或 0600，最大各 128 KiB。拒绝符号链接和多重硬链接。项目目录和记录直接父目录也需归当前用户所有且不允许组或其他用户写入。请勿把同步记录复制到仓库或上传给他人。
- 支持原版生成的 32 位十六进制盐、8 位十六进制指纹、毫秒精度的 UTC 时间和四段记录键，最多 1024 条。重复键、异常字段、未来时间及不规范记录会使整份报告不可用。检查本机时间，勿自行编辑原件以通过校验。
- 只支持本项目根目录的 .env 或 .dev.vars 系列文件且必须带当前环境名，可带 .local 后缀。development 对应 dev，production 对应 prod。不接受共享文件、模板、路径、重复字段或仅大小写不同的字段。参与比较的值限 1 至 512 个 ASCII 字母、数字及 `_./:+~=-`，允许简单的单引号或双引号包裹。没有变量展开、转义求值或脚本执行。
- 没有网络或密钥库调用。报告不回显盐、指纹、字段名、密钥、项目名或目标名称。时间与位置仍可能敏感。不要在共享日志中保存结果。valuesVerified、vaultAccessed、remoteChecked、changed 始终为 false。

## 直接比较 1Password 中的当前值

Mac 普通用户可以用 `op-ledger-status` 检查一个 API Credential 条目中、同一项目环境下的多个字段和部署别名。**会两次读取整个条目，包括其他分区的值。** 请在获准读取整个条目的私人终端使用。仅用虚构客户端验证过。请先按[准备说明](op-create.md#准备)核实官方签名客户端与独立测试库，并检查项目根目录下的 shipkey.json 和个人目录下的 .shipkey/synced.json。不要使用 sudo，不要复制真实密钥到参数或交给 Codex。

例如，已有 dev 和 staging 两个分区，想检查 dev 的 GitHub 与 Cloudflare 映射。先在官方应用中核实账号、库、条目和项目归属。用三个独立核实的 ID 替换占位符，再执行

```sh
"$helper" vault op-ledger-status dev KEY_NAME ACCOUNT_ID VAULT_ID ITEM_ID --include staging
```

1. KEY_NAME 必须是 dev 分区中已存在的隐藏字段，用于选择对应条目。**同条目中属于 dev 且配置了目标的其他字段也会比较。** 只有一个分区时省略 `--include staging`。有其他分区时，在 --include 后逐一列出。沿用[字段及分区格式限制](op-fields.md#核对修改范围)，包括同项目、最多 8 个分区和 32 个隐藏字段。读取后才能验证实际分区是否完全相符。
2. 本条目所有映射都没有本环境记录时，命令在读取密钥库前停止。否则先查账号、库及活动和归档清单。核对终端提示的条目、ID、环境和版本，同意后输入屏幕上的 COMPARE 确认语。取消时直接回车。提示会显示私有名称和 ID。只接受交互终端，不提供 MCP 接口。
3. 确认后，Mac 会核对两次读取的内容、版本和账号。配置、条目或记录有变动时放弃报告。它不会提交变更、导出环境文件或访问部署目标。客户端缓存可能有延迟。
4. 报告的 singleItem 和 vaultAccessed 为 true。excludedPositionCount 表示来源属于其他条目而排除的目标位置数。目标和字段位置保留全项目原编号，可能不连续。只看本条目范围内的 vaultComparison、differentCount 和 uncomparedCount。没有当前环境记录、字段缺失或短指纹不同都会返回非零。退出码为 0 也只表示选定范围的短指纹相符，不代表项目已全部同步。未产生报告时检查输入、账号和记录，不要据此补写。

## 一次核对多个 1Password 条目

在同一项目、同一环境、同一账号和同一密钥库中，可以用 op-ledger-many 明确选择 2 至 8 个不同条目。沿用[单条目准备步骤](#直接比较-1password-中的当前值)。只在本人有权完整读取的专用测试库使用。**一次确认将允许读取全部列出的条目，包括不参与比较的分区。** 当前只使用模拟客户端验收。

下面的示例中，KEY_NAME 和 SECOND 分别属于不同服务商。第一个条目还有 staging 分区，第二个只有 dev 分区。替换 ID，并按实际分区修改各组参数。

```sh
"$helper" vault op-ledger-many dev ACCOUNT_ID VAULT_ID \
  --item KEY_NAME FIRST_ID --include staging \
  --item SECOND SECOND_ID
```

- 每组用该环境中已有的一个字段定位条目。比较范围包含该条目在当前环境配置的全部目标映射，可能包含其他字段及别名。同一条目不重复列出。至少有一个映射存在当前环境的历史记录，才会读取该条目。任一条目完全没有可比记录时整批停止，连其他条目也不读取。
- 检查 COMPARE ITEMS 提示中的账号、库、各条目的名称、ID、版本、分区和条目数。回车取消，确认才继续。程序先按顺序读取全部条目，再按同样顺序复查。任一条目内容、用户、版本、项目配置或历史文件复查不符时，整批不出报告。两次读取不能保证并发写入时的一致性，请先停止其他写入者。
- 报告中 singleItem 为 false，itemCount 为选中条目数。excludedPositionCount 是未选条目的目标位置数。位置保留项目原编号。只要所选范围有记录缺失、环境不符、来源缺字段或短指纹不同，命令打印报告并返回非零。没有值或短指纹原文，也不会联系 GitHub 或 Cloudflare 读取实际部署值。
- 该命令不会清理待核实的提交记录。若刚刚中断了 [op-push-many](op-many.md)，请使用 op-verify-many 核实那一批。

在仓库根目录运行 `cargo test --locked --manifest-path devkey/Cargo.toml --bin devkey op_ledger_many`。同一组上游样本中的两个字段分别放入两个虚构条目，逐项核对 15 个场景、60 个部署位置。独立模拟客户端检查分区保留、确认前无内容读取、两次读取顺序和全程无写入。

## 直接比较 Bitwarden 中的当前值

在正式项目的根目录，用普通用户的私人终端运行 `bw-ledger-status`。它会把一个项目、一个环境的隐藏字段与多个 GitHub 和 Cloudflare 目标的历史记录逐项比较，无需导出 .env。这个命令不发布、不改写、不自动重试，也不会通过 Codex MCP、手机或系统服务读取密钥。

**目前仅用虚构客户端和测试值验证。** 先按[准备步骤](bw-list.md#准备)核实独立 CLI、账号和专用个人文件夹，使用隔离测试资料。在官方客户端自行同步并确认账号与服务器。检查 shipkey.json 的项目、字段、目标和别名与历史提交相符。仅使用当前 HOME 下本人持有的 `.shipkey/synced.json`，不接受自定义记录路径。不要把登录会话、真实值或终端录屏交给助手。

```sh
"$helper" vault bw-ledger-status dev USER_UUID FOLDER_UUID BW_SHA256
```

1. 把占位符替换为本人独立确认的用户 UUID、文件夹 UUID 和 bw 可执行文件的 SHA-256。确认屏幕上的身份、文件夹、项目及环境，按提示输入 COMPARE、环境名和文件夹 UUID 的末六位。提示和确认短语包含标识信息。
2. 若没有任何匹配本项目、环境和目标名称的记录，或仍有待核实的新建、编辑操作，程序会在调用 CLI 之前停止。可先用离线 ledger-status 检查原始记录。
3. 比较会两次读取整个文件夹，包括其他环境的值。仅限同一项目的个人安全笔记。字段必须是属于正确标题的非空隐藏字段，每项最多 4096 字节。拒绝重复、值被隐藏、要求二次验证、非活动或组织笔记。两次读数、账号、文件夹、配置或记录有变化时放弃报告。请保持其他客户端空闲。CLI 缓存可能落后于服务器。
4. 查看报告中的目标位置与 vaultComparison。same-short-fingerprint 表示当前值与历史记录的短指纹相同。different-short-fingerprint 表示存在差异，应独立检查密钥库与部署记录。absent 表示当前环境缺少来源字段。没有本环境记录时只报告 no-record 或 other-environment，不比较。某个字段被部署到两个位置会计两次。
5. 成功生成的报告中 vaultAccessed 为 true，remoteChecked、valuesVerified、localFileCompared、changed 为 false。全部位置都能比较且短指纹相同才返回 0。其他报告会以非零状态退出，并将 attentionRequired 设为 true。命令没有查询目标端，无法判断线上值是否已变更。测试结束后锁定账号，清除专用终端会话。

## 与原版逐项对照

[固定版本](https://github.com/chekusu/shipkey/tree/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac)的 [syncTarget](https://github.com/chekusu/shipkey/blob/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/src/commands/sync.ts) 通过模拟服务写出真实格式的 Ledger。测试再次用 [buildStatus](https://github.com/chekusu/shipkey/blob/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/src/commands/status.ts) 读取，给原版模拟密钥库和 DevKey 本地文件提供相同的虚构输入。分别比较短指纹相同、不同和无本环境记录的判断。两种后端、三个环境各五组，每组四个目标位置，离线文件共 120 个位置。另为每组生成第二份独立盐值的记录，按相同的 120 个位置对照两次原版 buildStatus 的结果，并复查不带 --compare 时对不同盐值的处理。用 `cargo test --locked --manifest-path devkey/Cargo.toml --bin devkey op_ledger` 可对其中 60 个 1Password 位置用同一组虚构数据复测 Rust 适配器，并通过独立模拟进程检查跨分区读取、内容变化和零写入。Bitwarden 的 60 个位置另用虚构 CLI 在终端直接核对。测试还覆盖取消、跨环境缺项、记录被改写、账号切换、身份和内容异常等 11 个场景。未用真实账号或真实目标。

在审查并安装原版依赖后，可在 DevKey 源码根目录运行以下命令。此模式会执行指定检出中的上游代码。

```sh
python3 -I checks/ledger-status.py "$helper" /absolute/path/to/bun /absolute/path/to/shipkey
```
