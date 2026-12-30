# 多份环境文件该用哪一份

在项目目录里用普通用户运行 `vault push-plan`。它按照 ShipKey 的环境优先级检查明确指定的本地文件。发生同级冲突时，先核对源文件和行号，再决定保留哪份配置。

这三条命令都不会打开密钥库、上传原值、写入部署目标或修改原始环境文件。它们会在本机内存中处理输入中的明文。只在可信项目中使用，先[核对正式映射与忽略规则](vault.md#正式项目操作)。

新条目可[从一份私有文件批量创建](op-create-many.md)。如需更新已有 1Password 条目，使用 [op-push](op-push.md) 明确选择同一条目的 2 至 8 个字段，单次提交前需要再次确认。可用 [op-push-many](op-many.md) 分组更新多个已有条目，提交前统一审阅，中断后先只读核实。

如需写入 Bitwarden，可[从一份环境文件新建一条笔记](bw-create.md#从环境文件一次新建多个字段)。已有笔记可使用 [bw-push](bw-push.md)，从一份环境专用文件中明确选择 2 至 8 个字段，一次提交到同一条已有个人笔记。也可[核对并按顺序写入多条笔记](bw-many.md)。这些命令都不会自动使用 push-plan 的结果。

已有值相同的 1Password 单字段测试条目时，可单独[迁移本地赋值并保留可撤销的原件](reference.md)。它会读取指定条目，执行前需要两次确认。

## 用虚构数据试跑

按安装位置修改 helper。此例中 .env 有一个旧值，开发文件对同一变量使用了目标库的引用，另有一个新的测试值。生产文件和模板故意不存在。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
(
  set -eu
  umask 077
  cd "$(mktemp -d)"
  printf '%s\n' '{"project":"demo","vault":"Demo Vault","providers":{"Example":{"fields":["FIRST","SECOND","UNUSED"]}}}' >shipkey.json
  printf '%s\n' 'FIRST=SYNTHETIC_OLD' >.env
  printf '%s\n' 'FIRST="op://Demo Vault/Example/demo-dev/FIRST"' 'SECOND=SYNTHETIC_NEW' >.env.development.local
  set -- dev .env .env.development.local .env.production.local .env.example
  "$helper" vault push-plan "$@"
  "$helper" vault push-stage "$@"
  "$helper" vault push-check "$@"
)
```

预期选中两个字段。通用文件第 1 行被遮盖，第二份文件第 1 行是已有引用、第 2 行是待处理的直接赋值。跳过第 3、4 份文件。新文件只包含 FIRST 和 SECOND 的预期引用。不会将 SECOND 的虚构值存入库中。用官方客户端解析引用前，须单独核对目标账号、库、字段及当前值。

## 三条命令

| 命令 | 结果 |
| --- | --- |
| `vault push-plan dev .env .env.dev` | 只读。按输入文件序号与赋值起始行号定位，均从 1 开始。ready 为 true 表示可以生成本地映射。 |
| `vault push-stage dev .env .env.dev` | 重新计算，新建权限为 0600 的 .devkey-dev.push.refs 或 .devkey-dev.push.fields.json。拒绝覆盖。 |
| `vault push-check dev .env .env.dev` | 重新计算并比对输出权限和映射内容。检查不包含值、来源顺序或注释。只修改明文而映射不变时仍可能通过。 |

1Password 输出带双引号的 dotenv 引用。Bitwarden 输出自定义字段名称清单。输出只含选中的字段，不保留注释、原值、空赋值或未选字段，不能作为原始数据的备份。文件名、密钥库结构与字段名称也可能敏感，请勿上传。不要用 shell 的 source 加载文件。需要回退时停止使用生成文件，原文件保持原样。旧的输出应单独保存在安全位置，再生成新版。

## 来源优先级

- 只接受当前目录下 1 至 16 个不重复的 .env 或 .dev.vars 文件名，可以带后缀。打开前先按文件名判断范围，模板和其他环境的文件不会打开，也不检查其存在性。不会自动发现其他目录中的文件。
- .env、.env.local、.dev.vars、.dev.vars.local 通用。环境专用文件优先，例如 .env.dev、.env.development.local 和 .dev.vars.development 对应 dev，.env.production 和 .dev.vars.production.local 对应 prod。其他环境按名称匹配，例如 staging。命令中请用 dev 和 prod，不用长别名。不会默认选择生产环境。
- 文件名中以点分隔的 example、template 表示模板。环境名只能使用 1 至 32 位小写字母、数字和下划线，不能使用 local、example、template、development、production。输入文件须为当前用户的单链接普通文件，权限 0400 或 0600。拒绝符号链接、重复赋值、不支持的语法及单文件超过 128 KiB 或合计超过 1024 条赋值的输入。
- 跳过空赋值，不会将空值视为清除或覆盖。若要阻止某个通用字段进入开发环境，只指定需要的开发文件。相同优先级的相同值以最后一次出现的位置显示，其他位置列入 sameValues。若同一优先级有不同值，或同时有引用和直接赋值，拒绝整个输出。只在最高有效优先级比较冲突。
- 直接比较[本地解析器](scan.md)识别的内容，不执行 shell 展开或读取外部配置。任何非空的未配置字段和错误的 op:// 引用都会阻止生成，即使另有更高优先级的配置。Bitwarden 不接受 op://。未找到可用字段时同样返回非零。

## 读懂报告

| 字段 | 含义 |
| --- | --- |
| literalSources / referenceSources | 选中的直接赋值或已匹配位置的引用。普通常量也可能被列为直接赋值。 |
| shadowed / sameValues / empty | 被更高优先级遮盖、同级重复但值相同、空赋值。 |
| conflicts | 每一组为同一字段在最高优先级的冲突位置。 |
| unconfigured / invalidReferences | 未配置的非空字段，或目标库、项目、环境、条目和字段不匹配的引用。 |
| otherEnvironmentFiles / templateFiles | 跳过的文件序号。 |
| created / checked | 分别表示生成完成或映射复核通过。vaultAccessed、valuesVerified 和 sourceFilesWritten 均为 false。 |

返回非零时不要继续使用之前的输出。程序在同一次调用中会复核读取的文件和项目配置，不对其他编辑器加锁。不同调用之间不会保留值的指纹。需要真实写入时，另行审查[新建](op-create.md)或[替换单字段测试条目](op-replace.md)的限制。

## 对照上游

[复测脚本](../checks/push.py)覆盖两种后端、两个文件前缀、三个环境、不同输入顺序、环境别名、空值、同值和冲突。第一种运行方式在本地重放基准，第二种需要已准备好依赖的可信 ShipKey 5f0f7d6 源码和 Bun，仅调用原版 collectPushEntries 处理虚构样本。

```sh
cargo build --locked --manifest-path devkey/Cargo.toml --bin devkey
helper="${CARGO_TARGET_DIR:-devkey/target}/debug/devkey"
python3 -I checks/push.py "$helper"
python3 -I checks/push.py "$helper" /path/to/bun /path/to/shipkey
```

156 组中有 120 组选择结果与原版一致。其余 36 组在上游会采用最后一个非空直接赋值或优先采用直接赋值，DevKey 会报告冲突并保留原文件。对照范围为来源选择和本地映射，未验证真实账号、远程写入或应用注入。
