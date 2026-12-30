# 只给当前任务准备需要的字段

假设项目配置了两个字段，测试只用其中一个。用空白模板选择它，生成一份只包含这一项的 1Password 引用文件或 Bitwarden 字段清单。还可以单独核对本机环境文件或比对 ShipKey 的清单。三项操作相互独立，都由 Mac 普通用户在可信项目根目录执行。无需 sudo、手机配对或启动系统服务。

## 用虚构配置试跑

下面的例子不会连接密钥库、修改已有文件或运行项目代码。按本机安装位置调整 helper。第一个检查会读取示例中的两个引用，选择步骤只写入 DEMO_ONE 的引用。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
(
  set -eu
  umask 077
  cd "$(mktemp -d)"
  cat >shipkey.json <<'JSON'
{
  "project": "sample-app",
  "vault": "Demo Vault",
  "providers": {"Sample (Test)": {"fields": ["DEMO_ONE", "DEMO_TWO"]}}
}
JSON
  cat >.env.dev <<'ENV'
DEMO_ONE="op://Demo Vault/Sample Test/sample-app-dev/DEMO_ONE"
DEMO_TWO="op://Demo Vault/Sample Test/sample-app-dev/DEMO_TWO"
ENV
  "$helper" vault inspect dev .env.dev
  printf '%s\n' 'DEMO_ONE=' >.env.dev.example
  "$helper" vault select dev .env.dev.example
  "$helper" vault select-check dev .env.dev.example
  printf '%s\n' 'Found 2 keys:' '' '  Sample Test (sample-app.dev)' \
    '    · DEMO_TWO' '    · DEMO_ONE' | "$helper" vault inventory dev --shipkey-list
)
```

依次应看到 matchedReferences 为 2，selected 与 omitted 各为 1，checked 为 true，matchedFields 为 2。最后一条使用模拟的 ShipKey 输出，vaultNameCompared 为 false。

## 按模板选择字段

先按[配置和忽略规则](vault.md#正式项目操作)检查 shipkey.json 与 .gitignore。环境由命令明确指定。检查模板来源和每个字段的用途，尤其是能改变程序路径或调试行为的变量。模板能影响选中的字段，不能把来自陌生仓库的模板当作授权。

| 命令 | 作用 |
| --- | --- |
| `vault select dev .env.dev.example` | 只新建 .devkey-dev.selected.refs 或 .devkey-dev.selected.fields.json。文件权限为 0600。若已存在则拒绝，不覆盖全量版本。 |
| `vault select-check dev .env.dev.example` | 重新计算所选字段，核对生成文件的权限和逐字节内容。更改字段、目标位置或生成文件会使检查失败。模板顺序和注释不影响结果。 |

- 支持 .env 和 .dev.vars，后面可跟 .local、.环境名或 .环境名.local。模板还需以 .example 或 .template 结尾。例如 .dev.vars.dev.template。文件名中的明确环境必须与命令一致。dev 和 prod 分别兼容 development 和 production 文件名。通用文件可用于不同环境，需要自行确认选择。多个文件的来源优先级见[多份环境文件检查](push.md)。
- 模板须至少包含一个赋值，所有值必须为空，字段必须已配置且不能重复。命令不会将本地值、模板注释或未选字段复制到生成文件。不得把生成文件提交到仓库。
- 仅 1Password 的 refs 可交给可信的官方客户端解析。Bitwarden 文件是人工核对用的清单。再次执行 select-check 后仍应在使用前核对文件、目录和权限。不要在 shell 中 source 文件。生成较小的文件只会减少这份文件中的引用，不会收窄账号本身的权限或清除进程已有的环境变量。
- 选择变动后，人工把旧版移至安全位置再生成。若需回退，请一并恢复对应的模板和正式配置，重新核对。检查不会修改原有 .env、.dev.vars、.envrc 或其他生成文件。

## 逐行核对本地引用

`vault inspect dev .env.dev` 读取指定的非模板文件，比对每项赋值与 shipkey.json 的预期位置。文件范围同上。与 [scan](scan.md) 的形式检查不同，inspect 还会验证引用中的密钥库、条目、项目、环境和字段名是否完全一致。它会在本地内存里接触输入中已有的明文，不解析引用、不取回密钥。请勿将输入、实际引用或密钥粘贴到聊天中。

| state | 处理建议 |
| --- | --- |
| reference | 与预期 1Password 引用一致。远端值是否存在或可用仍需单独确认。 |
| wrongReference | 检查服务商、环境和字段。Bitwarden 无内联引用，op:// 在该后端不会被接受。 |
| empty | 已配置但赋值为空。 |
| literal | 可能有直接赋值，普通常量也会被标记。 |
| unconfigured | 该行变量名不在当前配置中。 |

输出只用赋值起始行号定位。absentPositions 表示未出现在文件中的配置项，在所有已配置字段中按名称 ASCII 升序从 1 编号。只有完整的 1Password 引用文件且每项都匹配才返回零。局部选择请用 select-check。Bitwarden 的 inspect 只提供诊断。重复变量、语法错误或输入不安全时拒绝整份文件。文件须归当前用户、单链接且组和其他用户不可写。

## 核对已有的 ShipKey 清单

如果已有可信的 ShipKey CLI 及有权限查看的项目，可以直接将[上游 list](https://github.com/chekusu/shipkey/blob/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/src/commands/list.ts) 的标准输出送入核对命令。运行前在官方客户端确认账号、项目、后端和密钥库。ShipKey 会通过已登录客户端读取条目，可能触发客户端自己的授权。DevKey 只接收名称。请勿将完整条目、值、密码或会话凭据通过管道传入。

```sh
set -eo pipefail
helper=/Applications/DevKey.app/Contents/Helpers/devkey
shipkey list -e dev | "$helper" vault inventory dev --shipkey-list
```

- 仅接受指定项目和环境的原始分组文本，包括总数、空行、分组标题和中点。单环境命令不要使用 --all、重定向错误输出或加工缩进。条数不符、重复分组、环境不符或输入截断时拒绝。文本没有密钥库名称，vaultNameCompared 为 false。
- 已有[后端 list()](https://github.com/chekusu/shipkey/blob/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/packages/core/src/backends/types.ts) 返回值时，省略 --shipkey-list。只接受一份 SecretRef JSON 数组，每项恰好包含 vault、provider、project、env、field 五个字符串。这时 vaultNameCompared 为 true。额外的 value、SecretEntry 对象、混合环境及重复条目均会被拒绝。两种格式均限 128 KiB、1024 条。provider 使用实际条目名，1Password 按整理后的标题匹配，Bitwarden 保留括号。
- missingPositions 表示未找到，wrongItemPositions 表示只存在于错误条目，ambiguousPositions 表示同一配置字段出现在多个条目。这三种情况都会返回非零。位置编号与 inspect 相同。additionalEntries 只是清单中未配置的条目数量，不会触发删除。报告不输出字段名或引用。
- 两种输入都无法证明来源、完整性、密钥可读性、值正确性或同步状态。sourceVerified 和 valuesVerified 均为 false。检查不能用作授权依据或替代实际凭据验证，务必同时检查管道两端的退出码。

## 一次核对多个环境

用 `vault inventory-all` 检查当前 shipkey.json 的项目。只读已有清单，不会启动密钥库客户端。推荐使用同一密钥库的 SecretRef 数组，结构和大小限制同上。以下示例中的空清单会报告两个环境的所有字段缺失，退出码为 1。

```sh
printf '[]\n' | "$helper" vault inventory-all dev prod
```

如需使用上游的 `list --all`，请先确认自己有权限读取整个专用测试库。ShipKey 调用的客户端可能解密其他项目的完整条目，后续过滤无法限制上游读取范围。不要把 `bw list items`、`op item get` 或完整库导出送给 DevKey。

```sh
set -eo pipefail
shipkey list --all | "$helper" vault inventory-all dev test_2 prod --shipkey-list
```

- 指定 1 至 16 个不同的环境，每个名称由 1 至 32 个小写英文字母、数字或下划线组成。项目和环境均要精确匹配。每份清单合计最多 1024 项、128 KiB。即使是不参与比较的项，出现额外字段、格式错误、重复记录或 JSON 库名不符也会拒绝整份清单，不输出报告。
- 原版文本用点分隔项目和环境，没有转义。两条 inventory 命令都拒绝出现多个点的分组。1Password 项目名带点时请用 JSON，Bitwarden 的项目名不可带点。文本中的 `No keys found for any project.` 按空清单处理。无法从文本判断来源、库名或上游是否实际使用了 --all。
- environments 按参数顺序排列，position 从 1 开始，observedEntries 是实际收到的条数。每个环境独立核对相同的配置字段。缺少整个环境时仍会报告所有缺项。completeEnvironments 统计没有缺失、错放或重名的环境。任一环境有这些问题时返回非零。其他项目和未指定环境只计入 ignoredEntries，不能补足缺项。
- 名称检查不验证值、不证明来源或实际同步成功，也不会修改配置。原来的 inventory 和 project-status 仍只接收单一范围。

## 兼容性验证

用 ShipKey 5f0f7d6 原版 list() 和 list -e 命令，配合仅返回虚构名称的 op 与 bw 测试程序，覆盖 52 个条目、三个环境及两个后端。共核对 312 个 SecretRef 和六份分组输出。另对照原版 list --all 和后端返回的两份跨项目清单，共 520 项，其中 208 项位于其他项目或环境。[离线复测](../checks/vault-selection.py)使用相同的[基准数据](../checks/fixtures/vault.tsv)，另外检查 156 个选中字段及 156 个错误环境引用。这里未使用真实登录或访问真实密钥库。

```sh
cargo test --locked --manifest-path devkey/Cargo.toml --test vault --test scan
cargo build --locked --manifest-path devkey/Cargo.toml --bin devkey
python3 -I checks/vault-selection.py "${CARGO_TARGET_DIR:-devkey/target}/debug/devkey"
```

如需直接对照上游，可在隔离的测试环境使用[可选对照脚本](../checks/shipkey-list.py)。请提供可信的 Bun、已安装锁定依赖的独立 ShipKey 5f0f7d6 源码目录和本地构建的辅助程序。脚本会执行上游代码。它会比对主要源码与锁文件，不能证明依赖或整个目录的可信性。上游测试子进程只使用临时 HOME 和仅含虚构 op、bw 命令的 PATH，禁止 Bun 自动安装或加载环境文件。无需登录任何服务。

```sh
python3 -I checks/shipkey-list.py "${CARGO_TARGET_DIR:-devkey/target}/debug/devkey" /absolute/path/to/bun /absolute/path/to/shipkey
```

## 在 Mac 上核对 1Password 项目条目

已有正式的 shipkey.json，想知道哪些服务商条目在库中可见时，用 `op-list`。它会通过已登录的官方客户端访问所选库，可能触发解锁。只检查标题和类型，不请求条目详情。需要核对分区或字段名称时，仍需使用上文的 `inventory` 和单独准备的名称清单。

先按[测试库准备](op-create.md#准备)确认本机普通用户、官方应用集成、签名客户端和测试账号。按[临时项目示例](op-create.md#先检查再单独决定是否写入)准备 helper、account、vault_id 和配置，停在 `vault plan dev`。在该项目目录的私人 Mac 终端运行以下命令。标识会出现在进程参数及可能保存的命令历史中，不要输入密码、令牌或私钥。

```sh
"$helper" vault op-list dev "$account" "$vault_id"
```

空测试库的示例结果应为 configuredItems 1、configuredFields 2、missing 1。默认只向标准输出打印汇总 JSON。需要定位具体条目时，附加 `--show-items`。这会在终端的标准错误中列出状态、配置字段数及从本地配置规范化后的标题，如 Test Provider。标题也可能涉及项目隐私。两种方式都要求三个标准流连接终端，不要录屏、转发或通过 Agent 代跑。

| 状态 | 每个配置标题只计入一项，按下列顺序判断 |
| --- | --- |
| missing | 含归档清单中没有可见的同名条目。没有访问权也可能导致不可见 |
| ambiguous | 忽略 ASCII 大小写后有多条匹配，包括活跃和归档重名 |
| archiveOnly | 唯一匹配只在含归档清单中可见 |
| caseMismatch | 唯一活跃匹配的大小写不同 |
| otherCategory | 活跃标题完全相同，类型不是 API Credential |
| matched | 唯一活跃条目的标题和 API Credential 类型都相符 |

成功退出表示已生成报告，允许有缺项。dev 用来检查本地环境映射，条目本身可能在环境和项目之间共享。即使 matched 为 1，也可能没有 demo-dev 分区或其中两个字段。fieldsVerified 和 valuesRead 始终为 false。该命令不确认字段、权限或值，也不触发新增、修复或同步。

客户端依次执行 whoami、vault list、含归档和活跃及再次含归档的 item list，再核对用户和库。客户端会把所选库的列表元数据交给本进程，可能含其他条目的标题、网址或备注，报告不转发这些数据。每次输出最多 2 MiB。账号或库不符、重复标识、清单前后标识或标题或类别不一致、活跃项与总表不符、读取失败或项目配置改变时停止，不输出部分结果。这些读取不是原子快照，无法发现所有并发归档、权限变化或尚未同步的内容。不要用此结果替代每次写入前的独立检查。

目前仅用虚构客户端和隔离终端测试。真实登录、解锁与归档可见性待验收。Bitwarden 请使用单独的 [bw-list](bw-list.md) 检查专用文件夹。它会接收字段值，使用前请了解数据范围。

## 按 ShipKey 规则生成环境文件

`vault pull-plan` 先检查当前项目的 1Password 字段位置，报告 ShipKey 会选择哪个环境文件。`pull-refs` 只在指定的目标还不存在时创建它。`pull-check` 检查文件内容、归属和权限。三步都重新读取项目配置、判断项目类型并核对单环境清单，不启动客户端，不接触远程值。

| 当前项目根目录 | dev | prod | test_2 |
| --- | --- | --- | --- |
| 普通项目 | .env.development.local | .env.production.local | .env.test_2.local |
| 有 Wrangler 配置 | .dev.vars | .dev.vars.production | .dev.vars.test_2 |

**先用临时目录试跑**。以下清单只有一个虚构的字段，没有值。按应用位置修改 helper 路径。查看第一步报告中的 target 和 inventory，第二、三步要明确写出同一个文件名。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
(
  set -eu
  umask 077
  cd "$(mktemp -d)"
  printf '%s\n' '{"project":"demo","vault":"Demo Vault","providers":{"Sample":{"fields":["DEMO_ONE"]}}}' >shipkey.json
  printf '%s\n' '[{"vault":"Demo Vault","provider":"Sample","project":"demo","env":"dev","field":"DEMO_ONE"}]' >names.json
  "$helper" vault pull-plan dev <names.json
  "$helper" vault pull-refs dev .env.development.local <names.json
  "$helper" vault pull-check dev .env.development.local <names.json
  "$helper" vault inspect dev .env.development.local
)
```

预期依次看到 ready、created、checked 为 true，最后 matchedReferences 为 1。若想测试 Worker，请在新目录中先创建空的 wrangler.toml，后三行使用 .dev.vars。不要把项目真实清单提交到 Git。

- 指定环境名，规则同 push-plan，不能省略环境或使用 development、production、example、template、local。按上游 [detectEnvFile](https://github.com/chekusu/shipkey/blob/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/src/env-writer.ts) 判断根目录是否有 wrangler.toml、wrangler.jsonc、wrangler.json。只检查元数据，任一标记为链接、非普通文件、非本人所有或组及其他人可写时拒绝。
- 默认输入同上文单环境 SecretRef JSON。也可在命令末尾加 --shipkey-list，输入完整的单环境分组文本。文本不含库名，需要另行核实。不要直接把解密条目传给 DevKey。处理前应独立核实清单完整、来源可信、上游命令已成功退出。清单中的字段必须与本地配置完全一致，缺失、错放、重复及额外字段都会阻止创建。
- 只在本人信任的项目根目录操作。先确认 Git 忽略目标文件，核对变量名、实际项目和环境，停止会自动读取文件的开发进程。只写入权限为 0600 的带引号 1Password 引用。开发工具可能将引用作为普通字符串使用，解析前请另行确认官方客户端和账号。核对时会读取已有目标内容，可能在内存中接触已有明文，不输出文件内容。
- 如果目标已存在，计划和创建返回非零。已生成文件可直接用 pull-check 核对，其他文件可用 inspect 诊断。这三条命令不会替换、合并、清理文件或写入 .envrc。已有文件需要补齐引用时用[独立的合并命令](#合并已有环境文件并撤销)。回退时先停用引用，确认目标仍是本次创建的版本后再将其移出项目。项目没有加锁，其他编辑器可能同时修改配置。
- 默认只处理主文件。已有的额外 .dev.vars 可[单独补齐](#补齐已有的-devvars)。本功能不写入明文，也不为 Bitwarden 生成内联引用。Bitwarden 可用 vault refs 准备字段清单。原版对照使用两个清单脚本覆盖 12 种目标选择和 624 个虚构引用，未使用真实账号。

### 只准备指定字段的主文件

项目已有自己的 .envrc，或只需给测试程序准备一个环境文件时，在 `pull-set-plan`、`pull-set` 和 `pull-set-check` 三步都加 `--no-envrc`。它沿用 ShipKey 的选项名，使用上表的主文件规则。DevKey 仍只写入 1Password 引用。它不会检查、创建或运行 .envrc。普通项目中的额外 .dev.vars 也保持不变。Wrangler 项目的主文件本身可能就是 .dev.vars。

下面在临时目录分别演示新建和合并。第二个例子保留已有的 FIRST，给 SECOND 补齐引用，最后撤销。只在这个虚构示例里直接读取计划摘要。实际项目先核对 Git 忽略规则、环境、目标和字段，停止自动加载与其他写入者，再按[恢复目录要求](#在自己的项目中使用)操作。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
(
  set -eu
  umask 077
  lab="$(mktemp -d)"
  mkdir "$lab/project" "$lab/recovery"
  cd "$lab/project"
  file=.env.development.local
  printf '%s\n' '{"project":"demo","vault":"Demo Vault","providers":{"Sample":{"fields":["FIRST","SECOND"]}}}' >shipkey.json
  printf '%s\n' 'Found 2 keys:' '' '  Sample (demo.dev)' '    · FIRST' '    · SECOND' >names.txt
  printf '%s\n' '# keep this file' >.envrc
  "$helper" vault pull-set-plan dev FIRST --no-envrc --shipkey-list <names.txt >new.json
  pin=$(python3 -c 'import json; print(json.load(open("new.json"))["sha256"])')
  "$helper" vault pull-set dev "$pin" FIRST --no-envrc --shipkey-list <names.txt
  "$helper" vault pull-set-check dev "$pin" FIRST --no-envrc --shipkey-list <names.txt
  grep -q '^FIRST=' "$file"
  if grep -q '^SECOND=' "$file"; then exit 1; fi
  "$helper" vault pull-merge-plan dev "$file" --fields SECOND --shipkey-list <names.txt >merge.json
  digest=$(python3 -c 'import json; print(json.load(open("merge.json"))["selectionSha256"])')
  "$helper" vault pull-merge dev "$file" "$lab/recovery" --fields SECOND --sha256 "$digest" --shipkey-list <names.txt
  "$helper" vault pull-merge-check dev "$file" "$lab/recovery" --fields SECOND
  grep -q '^SECOND=' "$file"
  "$helper" vault pull-undo dev "$file" "$lab/recovery" --fields SECOND
  "$helper" vault pull-set-check dev "$pin" FIRST --no-envrc --shipkey-list <names.txt
  grep -qx '# keep this file' .envrc
)
```

- 新建时可列出多个名称，也可换成 [`--template FILE`](#用空白模板同时选择两份文件的字段)。把 `--no-envrc` 放在字段列表或模板参数后、可选的 `--shipkey-list` 前。报告的 secondary 和 envrcPresent 为 null，表示跳过检查，无法据此判断 .envrc 是否存在。complete 仅表示主文件符合计划。单文件、双文件、不同清单格式及不同选择方式的摘要不可混用。
- 只有目标不存在时才会创建文件。已有文件完全匹配时不会改写。需要补齐已有文件时改用 [`pull-merge --fields`](#指定字段补齐已有文件并撤销)。字段名会出现在进程参数和命令历史中。所有选项只填写名称，切勿传入值。
- 无论选多少字段，都需使用同一份完整、已核实的单环境清单并遵循[静态导出限制](#为-direnv-生成引用文件)。上例使用原版分组清单，无法核对库名。优先用仅含名称的 SecretRef JSON 并省略 `--shipkey-list`。

### 同时生成环境文件和 .envrc

在同一环境里需要两份相同的字段引用时，使用 `vault pull-set`。只生成明确指定的 1Password 引用，主文件遵循上表中的项目类型规则，第二份固定为 .envrc。与 ShipKey 的 [pull](https://github.com/chekusu/shipkey/blob/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/src/commands/pull.ts) 相比，DevKey 不拉取明文，不在 .envrc 中调用 op，不运行 direnv。应用程序可能把引用当作普通字符串。需要解析时请单独审查官方客户端、登录身份和所授权限。

以下示例用虚构清单。只选 DEMO_ONE，确认两份文件都没有 DEMO_TWO。仅在全新的私有临时目录中自动取用示例摘要。需要 Python 3。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
(
  set -eu
  umask 077
  cd "$(mktemp -d)"
  printf '%s\n' '{"project":"demo","vault":"Demo Vault","providers":{"Sample":{"fields":["DEMO_ONE","DEMO_TWO"]}}}' >shipkey.json
  printf '%s\n' '[{"vault":"Demo Vault","provider":"Sample","project":"demo","env":"dev","field":"DEMO_ONE"},{"vault":"Demo Vault","provider":"Sample","project":"demo","env":"dev","field":"DEMO_TWO"}]' >names.json
  "$helper" vault pull-set-plan dev DEMO_ONE <names.json >plan.json
  cat plan.json
  pin=$(python3 -c 'import json; print(json.load(open("plan.json"))["sha256"])')
  "$helper" vault pull-set dev "$pin" DEMO_ONE <names.json
  "$helper" vault pull-set-check dev "$pin" DEMO_ONE <names.json
  grep -q '^DEMO_ONE=' .env.development.local
  grep -q '^export DEMO_ONE=' .envrc
  if grep -q DEMO_TWO .env.development.local .envrc; then exit 1; fi
)
```

1. 先停用自动加载和目录钩子，核实 Git 忽略两份目标。仅在本人控制、没有其他写入者的项目目录操作。变量名会出现在终端历史和进程参数中。不要输入字段值。
2. 三步均需同一份完整的单环境清单。也可在三步的参数末尾都加 `--shipkey-list`，使用已核实的原版单环境分组文本。文本不含库名。字段名单可调整顺序，不允许重复或空选。两份文件都遵循[静态导出限制](#为-direnv-生成引用文件)。
3. 人工核对环境、清单、选定名称、target、secondary、fields 和已存在的文件。摘要绑定环境、输入格式、完整引用映射、两个路径及预期的两份内容。它不验证库中是否存在真实值，也不绑定物理目录。只将已审核的 sha256 用于同一目录。重新规划不能代替审查。
4. `pull-set` 先检查两份文件，依次补缺，主文件在前，.envrc 在后。新建权限为 0600。现有文件必须是本人所有、权限为 0600 的单链接普通文件且与预期字节完全相同。自定义、空白、不同字段集合和符号链接均会阻止操作。检查现有文件可能在内存中接触已有内容。原有普通项目的额外 .dev.vars 保持不变。
5. **两次写入不具备整体原子性。** 中途停止时请保留现场。用原参数执行 `pull-set-check`，仅检查，不补写。缺文件时退出码非零，primaryPresent 和 envrcPresent 标明缺少哪一份。内容、摘要、权限或清单不符时可能没有 JSON 输出，先人工核实。确认已有文件正确后，用原摘要和清单重跑 `pull-set`，只补缺失项。两份都匹配时复查会报告 checked 和 complete 为 true。重复执行不会替换已有文件。回退时核对创建时的 primaryCreated 和 envrcCreated，只移出本轮新建且仍符合预期的文件。

### 用空白模板同时选择两份文件的字段

项目已有经过审查的空白模板时，可以用 `--template FILE` 代替全部字段参数。这样命令行不用逐个列出变量名。先按[选择规则](#按模板选择字段)逐项核对模板中每个名称，确认来源、配置、账号和用途。仍需检查 Git 忽略规则，停用自动加载并使用同一份完整清单。不要让不可信的仓库决定导出哪些字段。

在上面的临时目录示例中，把从第一条 `pull-set-plan` 到 `pull-set-check` 的命令替换成以下内容。这里为虚构数据新建了模板。真实项目请保留已有模板，先人工核实模板和计划，再填写审核过的摘要。

```sh
printf '%s\n' 'DEMO_ONE=' >.env.dev.example
"$helper" vault pull-set-plan dev --template .env.dev.example <names.json >plan.json
cat plan.json
pin=$(python3 -c 'import json; print(json.load(open("plan.json"))["sha256"])')
"$helper" vault pull-set dev "$pin" --template .env.dev.example <names.json
"$helper" vault pull-set-check dev "$pin" --template .env.dev.example <names.json
```

- 核对 templateSelected 为 true、fields 为 1。三步也可以统一在模板名后加 `--shipkey-list` 并输入原版单环境清单。不能把模板和手写字段混用。
- 摘要包含选择方式、模板文件名和两份预期输出。更换模板名、增加或换掉字段、切换到显式字段或切换清单格式都需重新审查。只改顺序、注释或等价的空值写法不影响摘要。显式字段模式原有摘要仍可用。
- 读取清单后和每次补写前后，程序重新检查模板。模板必须是本人所有的单链接普通文件，组和其他用户不可写。重复、未配置、带值、环境不符及不符合静态导出限制的字段会中止操作。程序不执行模板或复制注释。仍应避免其他进程并发改动。中断后先用原模板和摘要复查，勿删除现有文件重试。

执行 `python3 -I checks/pull-set.py /absolute/path/to/devkey` 可离线复测 12 组目标、每份文件共 312 个选中字段及 24 次单文件缺失后的续办。`checks/shipkey-pull.py` 使用原版命令和虚构 op 核对引用位置。全量选择时每份文件共对照 624 个位置，12 组空白模板各选取一半字段时每份共对照 312 个位置。两项测试均未访问真实密钥库。

### 同时更新主文件和 .envrc

适用于原先由 `vault pull-set` 生成的两份文件都还在，1Password 库名或条目位置发生了变化。更新会替换相同字段集合的静态引用。不会读取明文密钥、调用 1Password、执行脚本或批准 direnv。含本地值、自定义导出、注释或其他修改的文件会被拒绝。单独修改主文件请用[单文件更新](#更新已有的-1password-引用)。

**准备工作**

1. 停止自动加载、编辑器自动保存、构建和其他写入者。确认项目目录由本人控制，Git 忽略两个目标、旧配置、清单和恢复目录。先独立备份。
2. 保留可信旧配置为 `shipkey.previous.json`，将新配置放在 `shipkey.json`。二者都使用 1Password，项目名相同，所有选中字段在新旧配置中均存在，至少一个位置变化。主文件遵循[项目类型和环境命名规则](#按-shipkey-规则生成环境文件)。旧配置和两个目标都须是本人所有、权限 0600、无硬链接或符号链接的普通文件。
3. 在项目外同一卷准备一个本人所有、权限 0700 的空恢复目录。使用绝对路径，保留到复核结束。按当前配置准备一个环境的完整名称清单。以下示例中的 `DEMO_ONE DEMO_TWO` 可全程换成 `--template .env.example`，模板只能选择空白项。
4. 计划和写入均从标准输入读取当前完整清单。若用 ShipKey 的单环境分组文本，四个命令末尾都加 `--shipkey-list`。这种格式没有库名，请另行核对。检查和撤销不需要输入清单。

仅在私有临时目录中尝试以下演练。自动取用摘要仅供虚构数据测试。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
(
  set -eu
  umask 077
  lab="$(mktemp -d)"
  mkdir "$lab/project" "$lab/recovery"
  cd "$lab/project"
  printf '%s\n' '{"project":"demo","vault":"Before","providers":{"Sample":{"fields":["DEMO_ONE","DEMO_TWO"]}}}' >shipkey.json
  printf '%s\n' '[{"vault":"Before","provider":"Sample","project":"demo","env":"dev","field":"DEMO_ONE"},{"vault":"Before","provider":"Sample","project":"demo","env":"dev","field":"DEMO_TWO"}]' >old.json
  "$helper" vault pull-set-plan dev DEMO_ONE DEMO_TWO <old.json >initial.json
  initial=$(python3 -c 'import json; print(json.load(open("initial.json"))["sha256"])')
  "$helper" vault pull-set dev "$initial" DEMO_ONE DEMO_TWO <old.json
  mv shipkey.json shipkey.previous.json
  sed 's/Before/After/g' shipkey.previous.json >shipkey.json
  sed 's/Before/After/g' old.json >names.json
  "$helper" vault pull-update-plan dev "$lab/recovery" DEMO_ONE DEMO_TWO <names.json >plan.json
  cat plan.json
  pin=$(python3 -c 'import json; print(json.load(open("plan.json"))["sha256"])')
  "$helper" vault pull-update dev "$pin" "$lab/recovery" DEMO_ONE DEMO_TWO <names.json
  "$helper" vault pull-update-status dev "$pin" "$lab/recovery" DEMO_ONE DEMO_TWO
  "$helper" vault pull-update-undo dev "$pin" "$lab/recovery" DEMO_ONE DEMO_TWO
  grep -q 'op://Before/' .env.development.local
  grep -q 'op://Before/' .envrc
)
```

**实际项目请人工审核** `target`、`secondary`、`selectedPositions` 和 `refreshPositions`。两组序号都按当前完整配置中的字段名 ASCII 升序从 1 计数。摘要绑定项目及恢复目录身份、两个原文件的身份、环境、目标、清单格式、完整的新旧引用映射、选中字段和模板名。它不验证真实密钥值。复核后保留这次的 `sha256`，更新、检查和撤销都要用它。

**遇到中断先执行 `pull-update-status`**。返回成功表示状态可核实，只有 `complete=true` 表示两份文件都已更新。更新先替换主文件，再替换 .envrc。撤销顺序相反。每次只交换一个文件，两个交换之间其他进程可能看到不同版本。整个过程请保持自动加载和构建暂停。

| phase | 已核实的项目文件 | 下一步 |
| --- | --- | --- |
| original | 都是旧版，恢复目录为空 | 执行更新 |
| prepared | 都是旧版，恢复目录里是新版 | 已备好或已撤销，可用原摘要重新更新 |
| primaryUpdated | 主文件是新版，.envrc 是旧版 | 用原摘要继续更新，或撤销回旧版 |
| updated | 都是新版，恢复目录里是旧版 | 复核完成后再投入使用，或按原摘要撤销 |

恢复目录包含 `DevKey.primary`、`DevKey.envrc` 和 `DevKey.check`。不要执行、提交或分开移动。若在准备这三份文件时中断且状态无法核实，请保留原目录，独立确认两个项目文件仍是旧版，再用新的空目录重新做计划。若发生手工编辑、文件替换、权限变化或无法确定当前状态，请先保留现场并核查独立备份。撤销只恢复两个项目文件，不改配置或外部密钥库。

### 同步更新已有的 .dev.vars

当项目根目录没有 Wrangler 配置，但子项目的本地 Worker 还使用根目录已有的 `.dev.vars`，可在上节的四条 `pull-update` 命令中加 `--with-dev-vars`。默认仍只更新主文件和 `.envrc`。显式选择后，现有的 `.dev.vars` 必须与主文件都完全匹配旧配置生成的引用。程序不会创建缺失的 `.dev.vars`。如果文件里还有注释、本地变量或其他值，使用[按字段合并](#补齐已有的-devvars)分别核对和恢复。

| 字段或模板后的选项 | 写入顺序 | 恢复目录中除 DevKey.check 外的文件 |
| --- | --- | --- |
| 无 | 主文件、.envrc | DevKey.primary、DevKey.envrc |
| `--with-dev-vars` | 主文件、.dev.vars、.envrc | DevKey.primary、DevKey.vars、DevKey.envrc |
| `--with-dev-vars --no-envrc` | 主文件、.dev.vars。跳过 .envrc，不检查也不写入 | DevKey.primary、DevKey.vars |

沿用上节的新旧配置、受信清单、暂停自动加载和独立备份要求。请核对 `.dev.vars` 的实际使用环境，文件名没有环境后缀。更换环境时不要沿用其他环境的文件。引用本身不会替 Wrangler 解析真实值。

**用虚构项目验证三文件更新**。先设置经过核验的辅助程序绝对路径。以下命令仅在新的私人临时目录生成测试输入，不读取真实库。实际项目应先人工核对计划，勿复制覆盖已有配置。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
(
  set -eu
  umask 077
  lab="$(mktemp -d)"
  mkdir "$lab/project" "$lab/recovery"
  cd "$lab/project"
  printf '%s\n' '{"project":"demo","vault":"Before","providers":{"Sample":{"fields":["DEMO_ONE"]}}}' >shipkey.json
  printf '%s\n' '[{"vault":"Before","provider":"Sample","project":"demo","env":"dev","field":"DEMO_ONE"}]' >old.json
  "$helper" vault pull-set-plan dev DEMO_ONE <old.json >initial.json
  initial=$(python3 -c 'import json; print(json.load(open("initial.json"))["sha256"])')
  "$helper" vault pull-set dev "$initial" DEMO_ONE <old.json
  cp .env.development.local .dev.vars
  mv shipkey.json shipkey.previous.json
  sed 's/Before/After/g' shipkey.previous.json >shipkey.json
  sed 's/Before/After/g' old.json >names.json
  set -- "$lab/recovery" DEMO_ONE --with-dev-vars
  "$helper" vault pull-update-plan dev "$@" <names.json >plan.json
  cat plan.json
  pin=$(python3 -c 'import json; print(json.load(open("plan.json"))["sha256"])')
  "$helper" vault pull-update dev "$pin" "$@" <names.json
  "$helper" vault pull-update-status dev "$pin" "$@"
  cmp .env.development.local .dev.vars
  grep -q 'op://After/' .envrc
  "$helper" vault pull-update-undo dev "$pin" "$@"
  cmp .env.development.local .dev.vars
  grep -q 'op://Before/' .dev.vars
  grep -q 'op://Before/' .envrc
)
```

- 核对 `target`、`secondary`、`tertiary`。新增模式中后两项分别是 `.dev.vars` 和 `.envrc`。跳过脚本时第三项是 null。可用 `--template FILE` 代替字段列表。原版清单需把 `--shipkey-list` 放在最后。四条命令使用完全相同的选项和恢复目录。
- 多次交换之间可能看到不同版本。断线后先查 `pull-update-status`。`primaryUpdated` 表示只有主文件更新。三文件模式的 `devVarsUpdated` 表示主文件和 `.dev.vars` 已更新，脚本仍是旧版。只有 `complete=true` 才表示所有选定文件均已更新。可以用原摘要继续，也可以逆序撤销。
- 恢复目录中的文件身份、顺序或内容对不上时，停止并保留现场。不要交换同内容的备份，也不要从新计划覆盖中断的工作。旧版两文件计划可以继续用原摘要和原选项核对、更新和撤销。

## 合并已有环境文件并撤销

已有目标文件时可以用单独的合并命令。默认只处理当前 1Password 映射中**为空或缺失**的字段。已匹配的引用、未配置项、行内注释和 export 前缀保持原样。与 ShipKey 的明文 pull 有两处重要差异。DevKey 写入引用，默认在遇到同名明文或其他引用时拒绝整次合并。更新已知旧引用时需[显式指定字段和旧配置](#更新已有的-1password-引用)。

### 用虚构字段试跑

在普通用户终端中使用已验证的辅助程序。以下示例使用两个相邻的临时目录，保留便于检查的模拟文件。不需要 sudo、网络或登录真实密钥库。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
(
  set -eu
  umask 077
  lab="$(mktemp -d)"
  printf 'Demo directory %s\n' "$lab"
  mkdir "$lab/project" "$lab/recovery"
  cd "$lab/project"
  recovery="$lab/recovery"
  file=.env.development.local
  printf '%s\n' '{"project":"demo","vault":"Demo Vault","providers":{"Sample":{"fields":["FIRST","SECOND"]}}}' >shipkey.json
  printf '%s\n' 'Found 2 keys:' '' '  Sample (demo.dev)' '    · FIRST' '    · SECOND' >names.txt
  printf '%s\n' '# Keep' 'export FIRST="" # fill' 'PORT=8080' >"$file"
  "$helper" vault pull-merge-plan dev "$file" --shipkey-list <names.txt
  "$helper" vault pull-merge dev "$file" "$recovery" --shipkey-list <names.txt
  "$helper" vault pull-merge-check dev "$file" "$recovery"
  "$helper" vault pull-undo dev "$file" "$recovery"
)
```

第一步应报告 fillPositions 为 [1]、appendPositions 为 [2]。合并后 FIRST 仍保留 export 和注释，SECOND 追加在末尾，PORT 保持原样。核对后 checked 为 true，撤销后 restored 为 true。位置按完整配置字段名的 ASCII 升序从 1 编号。

### 在自己的项目中使用

1. 只在本人有权维护的可信目录执行。暂停自动加载环境文件的程序和其他写入者。先核对 Git 忽略规则、项目、环境和全部引用位置。目标名同[上方表格](#按-shipkey-规则生成环境文件)，已有目标须为本人所有、0600 权限的单链接普通文件。输入输出各限 128 KiB、1024 个赋值。混用大小写的重复变量、语法不完整、链接或冲突都会拒绝。空表示赋值解析后长度为零，引号内的空格有值。
2. 先运行 pull-merge-plan，人工核对结果后再执行 pull-merge。两步都重新读取清单与当前文件。优先使用仅含名称的单环境 SecretRef JSON，省略 --shipkey-list。分组文本无法核对库名。检查所有上游命令已成功完成，禁止传入完整条目。清单须准确匹配全部配置字段，不能有额外字段。合并范围内不能有冲突，并且确有改动时才可合并。已经全部匹配时不创建备份，返回非零。计划不能锁定下次操作的文件版本。
3. 为每一次合并单独准备空的 0700 私有恢复目录。必须是同一文件系统上独立于项目的目录，路径使用可打印 ASCII 绝对路径。请勿使用共享、同步或仓库内目录。确认权限、ACL 和卷支持原子交换。命令通过目录锁和交换前后核对降低冲突风险，无法阻止不遵守锁的编辑器。替换文件权限为 0600，不复制原文件的扩展属性与 ACL。
4. **恢复目录包含整个原始文件，可能有其他明文密钥**。DevKey.swap 是原件，DevKey.check 是私有完整性摘要。合并后的项目文件也会保留未配置项。不要上传或粘贴其中任何内容。校验摘要不能防御同用户下的恶意程序。输出报告仅含目标文件名、位置与统计，不核验实际密钥。若命令中断或失败，可能已经交换。请保留两处文件，不要自动再次写入。
5. pull-merge-check 和 pull-undo 无需清单或真实库连接。它们从原件重新计算合并结果，核对项目及恢复目录身份、配置、环境、两份文件和校验摘要。若检查通过且需要撤销，再执行 pull-undo。撤销后项目恢复原件，DevKey.swap 保存合并版本。重复撤销会拒绝。若任一文件、配置或项目类型已经变化或只写入部分恢复文件，停止自动处理，先私下核对两份内容和独立备份，避免丢失合并后的编辑。检查只确认文件状态，无法证明未发生过中断或应用已经重新加载配置。

### 指定字段补齐已有文件并撤销

不用创建模板也可以只合并特定字段。[临时目录示例](#只准备指定字段的主文件)展示了完整流程。真实目录请遵循上面的文件权限、恢复目录和备份要求。

1. 先用 `vault pull-merge-plan ENV TARGET --fields FIRST SECOND` 读取完整 JSON 清单，核对 selectedPositions、fillPositions、appendPositions 和 conflictPositions。位置按全部配置字段名的 ASCII 升序从 1 编号。未选的字段不会新增或改写。选中字段已有不同值时拒绝整次合并。
2. 确认 ready 为 true，再执行 `vault pull-merge ENV TARGET RECOVERY_DIR --fields FIRST SECOND --sha256 DIGEST`，DIGEST 使用已审核的 selectionSha256，输入相同清单。摘要绑定环境、目标、主文件、清单格式、全部引用映射、所选位置和本次补齐的位置。摘要不包含原有明文或其散列，无法发现其他本地值的变化，写入前仍需检查本地文件。
3. 用 `vault pull-merge-check ENV TARGET RECOVERY_DIR --fields FIRST SECOND` 检查。需要撤销时把命令中的 pull-merge-check 换成 pull-undo。这两步只用相同的字段集合，无需清单或摘要。字段顺序可不同。重复名称、模板替代、遗漏选择参数或更改字段集合都无法通过原恢复记录检查。
4. 如需独立合并[已有的 .dev.vars](#补齐已有的-devvars)，四步都在字段和摘要参数后加 `--from PRIMARY`。写入前主文件必须已含全部选中引用。检查和撤销无需主文件仍存在。计划和写入使用原版文本清单时，最后另加 `--shipkey-list`。

### 更新已有的 1Password 引用

迁移库或更改条目标题后，可用 `--refresh-refs` 把指定字段的旧引用改成当前配置中的新引用。DevKey 仅读写项目引用文件和私有恢复目录，不访问密钥库。请先独立确认新位置已经存在并且内容正确。若只需要补空值，仍用 `--fields`。

1. 在可信项目中保留更名前的配置副本 `shipkey.previous.json`，设为 0600。只用已核实的原配置，不能从待改文件猜测旧位置。当前映射放在 `shipkey.json`。两份配置必须属于同一项目、同为 1Password，且都有所有选中字段。不要提交旧配置、清单、计划、目标文件或备份。暂停自动加载环境文件的进程。
2. 指定环境、实际目标和字段。使用当前配置的完整名称清单。选中字段若已经指向新位置会保持原样。其余必须精确匹配按旧配置生成的同环境、同字段引用。明文、陌生位置、空值或缺项都会阻止整批写入。旧引用中的引号和行内注释会保留，未加引号的引用更新时会加双引号。
3. 按全部字段名 ASCII 升序从 1 编号，核对 selectedPositions、refreshPositions、matchedReferences 和 conflictPositions。只在 ready 为 true 且替换范围符合预期时使用 selectionSha256。摘要绑定新映射、所选旧映射、位置、目标、环境和清单格式，不能用于核实明文或未选字段的内容。
4. 沿用上文的恢复目录要求。用同一组选定字段检查与撤销，保留两份配置。若改的是普通项目中已有的 .dev.vars，四步均需在选择及摘要参数后加 `--from PRIMARY`，每个文件独立使用一个恢复目录。计划和写入要求主文件的选中字段已更新。先核实主文件，再决定是否更新另一个文件。对主文件或 .dev.vars 的操作不会连带修改 .envrc。

以下演练在私有临时目录中使用虚构名称，演示一次替换、一次保留和一次还原。真实项目需人工审核计划后再提交，分组文本清单无法验证库名。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
(
  set -eu
  umask 077
  lab="$(mktemp -d)"
  mkdir "$lab/project" "$lab/recovery"
  cd "$lab/project"
  file=.env.development.local
  printf '%s\n' '{"project":"demo","vault":"Before","providers":{"Old":{"fields":["FIRST","SECOND"]}}}' >shipkey.previous.json
  printf '%s\n' '{"project":"demo","vault":"After","providers":{"New":{"fields":["FIRST","SECOND"]}}}' >shipkey.json
  printf '%s\n' 'Found 2 keys:' '' '  New (demo.dev)' '    · FIRST' '    · SECOND' >names.txt
  printf '%s\n' 'FIRST="op://Before/Old/demo-dev/FIRST"' 'SECOND="op://After/New/demo-dev/SECOND"' >"$file"
  "$helper" vault pull-merge-plan dev "$file" --refresh-refs FIRST SECOND --shipkey-list <names.txt >plan.json
  pin=$(python3 -I -c 'import json; p=json.load(open("plan.json")); assert p["ready"] and p["refreshPositions"]==[1] and p["matchedReferences"]==1; print(p["selectionSha256"])')
  "$helper" vault pull-merge dev "$file" "$lab/recovery" --refresh-refs FIRST SECOND --sha256 "$pin" --shipkey-list <names.txt
  "$helper" vault pull-merge-check dev "$file" "$lab/recovery" --refresh-refs FIRST SECOND
  grep -Fxq 'FIRST="op://After/New/demo-dev/FIRST"' "$file"
  "$helper" vault pull-undo dev "$file" "$lab/recovery" --refresh-refs FIRST SECOND
  grep -Fxq 'FIRST="op://Before/Old/demo-dev/FIRST"' "$file"
)
```

### 更新已生成的 .envrc 并撤销

迁移 1Password 库或更名条目后，若项目仍从 .envrc 导出旧引用，请先[核对并更新主文件](#更新已有的-1password-引用)。下列步骤单独处理 .envrc，只适用于 DevKey 生成的静态引用。DevKey 不运行脚本、调用 direnv 或读取实际密钥。

1. 停止使用旧环境的进程。检查 direnv 的自动信任设置，在原目录执行 `direnv deny` 并确认已卸载旧变量。已启动的进程可能仍持有旧值。
2. 准备可信的 shipkey.previous.json、shipkey.json 和新配置对应的完整名称清单。下例的 names.txt 使用 ShipKey 分组文本，需另外核对库名。若改用 JSON 清单，去掉两条命令末尾的 `--shipkey-list`。主文件和 .envrc 均须为 0600 的普通文件。为 .envrc 准备独立的空恢复目录，使用项目外同一文件系统上的绝对路径和 0700 权限。
3. 将 FIRST SECOND 换成 .envrc 的**全部导出字段**，包括位置没变的字段。四步均须指定 `--from` 和当前环境对应的主文件。例如普通 dev 项目用 .env.development.local，Wrangler 的 dev 项目用 .dev.vars。预览和写入都要求主文件的选中引用已匹配当前配置，.envrc 全文与旧配置生成结果逐字节一致。多一行注释、手写命令、额外字段或不同换行都会停止操作。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
file=.env.development.local
"$helper" vault pull-merge-plan dev .envrc --refresh-refs FIRST SECOND --from "$file" --shipkey-list <names.txt
```

核对 ready、primaryChecked、refreshPositions 和 matchedReferences。字段编号沿用完整清单。只在符合预期时，将本次 .envrc 计划的 selectionSha256 填入 pin，将上述独立恢复目录填入 recovery。主文件的摘要和恢复目录不能复用。

```sh
"$helper" vault pull-merge dev .envrc "${recovery:?}" --refresh-refs FIRST SECOND --sha256 "${pin:?}" --from "$file" --shipkey-list <names.txt
"$helper" vault pull-merge-check dev .envrc "$recovery" --refresh-refs FIRST SECOND --from "$file"
```

保留两份配置与恢复目录。检查和撤销会核对 .envrc 及其原件，primaryChecked 为 false，主文件可独立还原。若要撤销，先停用加载，再执行以下命令。

```sh
"$helper" vault pull-undo dev .envrc "${recovery:?}" --refresh-refs FIRST SECOND --from "$file"
```

两份文件没有共同事务。中途停止时先分别核实文件和备份，切勿直接重试。恢复到旧字节时，旧的 direnv 信任记录可能再次适用。每次变更后都要检查实际加载的两份文件，确认引用指向同一预期环境，再自行决定是否允许加载。

### 按模板补齐已有文件并撤销

项目可能已经给某些变量指定本机值，只想补齐本次测试需要的引用。把需要的变量以空赋值写进[已审查的空白模板](#按模板选择字段)，在合并计划、写入、核对和撤销四步都指定同一模板。**省略整组模板参数会选择原有的全量合并模式。** 两种模式都要求完整的单环境名称清单。模板模式还执行[静态导出限制](#为-direnv-生成引用文件)，不会改写 .envrc 或模板。

以下示例在新建的临时目录里保留 FIRST 的本地值，只给 SECOND 填入引用。示例用 Python 3 自动读取虚构计划的摘要。真实项目请先遵守[目录与备份要求](#在自己的项目中使用)，人工核对计划后再传入摘要。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
(
  set -eu
  umask 077
  lab="$(mktemp -d)"
  mkdir "$lab/project" "$lab/recovery"
  cd "$lab/project"
  file=.env.development.local
  template=.env.dev.example
  printf '%s\n' '{"project":"demo","vault":"Demo Vault","providers":{"Sample":{"fields":["FIRST","SECOND"]}}}' >shipkey.json
  printf '%s\n' 'Found 2 keys:' '' '  Sample (demo.dev)' '    · FIRST' '    · SECOND' >names.txt
  printf '%s\n' 'FIRST=local' 'SECOND=' >"$file"
  printf '%s\n' 'SECOND=' >"$template"
  "$helper" vault pull-merge-plan dev "$file" --template "$template" --shipkey-list <names.txt >plan.json
  cat plan.json
  pin=$(python3 -c 'import json; print(json.load(open("plan.json"))["selectionSha256"])')
  "$helper" vault pull-merge dev "$file" "$lab/recovery" --template "$template" "$pin" --shipkey-list <names.txt
  grep -qx 'FIRST=local' "$file"
  grep -qx 'SECOND="op://Demo Vault/Sample/demo-dev/SECOND"' "$file"
  "$helper" vault pull-merge-check dev "$file" "$lab/recovery" --template "$template"
  "$helper" vault pull-undo dev "$file" "$lab/recovery" --template "$template"
  grep -qx 'SECOND=' "$file"
)
```

- 计划中的 selectedPositions 与 fillPositions 都应为 [2]。位置始终按**完整配置**的字段名 ASCII 升序从 1 编号。只给选中且为空或缺失的字段填入引用。选中字段已有不同值会阻止本次合并。未选字段即使有本机值也会保留。文件内的重复变量及无效语法仍会阻止合并。
- 仅在计划可执行时取用 selectionSha256。它绑定环境、目标、主文件、清单格式、完整引用映射、模板文件名、所选位置及填空和追加位置。它不包含本地值，不能判断其他行是否变化，也不锁定目录。用当前目录重新核实后再执行。同一模板用于新建和合并时，两个计划摘要不能互用。
- 核对和撤销使用同名、同字段集合的模板，无需清单或计划摘要。请私下保存模板和原配置。模板缺失或字段变动时，先核实并恢复原模板。更换模板文件名、移除模板参数或更改合并后的任何一行都会阻止自动撤销。请保留恢复目录，勿覆盖后续编辑。
- [额外的 .dev.vars](#补齐已有的-devvars) 也可单独使用该模式。在四步的模板参数之后、清单格式选项之前加 `--from "$primary"`。写入前主文件须已包含全部选中引用，未选变量不会复制。该文件须有独立的恢复目录与计划摘要，核对和撤销不依赖主文件内容。

### 补齐已有的 .dev.vars

项目根目录没有 Wrangler 配置，但另一个工具仍会加载已有的 .dev.vars 时，可以在主文件准备好后单独补齐该文件。它的文件名没有环境后缀。**先确认本地工具应该使用哪个环境**，特别是 prod 环境的引用可能指向生产密钥。不要把不同环境的引用混在同一文件。

以下完整示例只用虚构字段，适用于普通用户。两个环境文件均在临时目录。最后一条命令恢复原始 .dev.vars。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
(
  set -eu
  umask 077
  lab="$(mktemp -d)"
  mkdir "$lab/project" "$lab/recovery"
  cd "$lab/project"
  primary=.env.development.local
  printf '%s\n' '{"project":"demo","vault":"Demo Vault","providers":{"Sample":{"fields":["FIRST"]}}}' >shipkey.json
  printf '%s\n' '[{"vault":"Demo Vault","provider":"Sample","project":"demo","env":"dev","field":"FIRST"}]' >names.json
  printf '%s\n' 'PORT=8080' 'FIRST=' >.dev.vars
  "$helper" vault pull-refs dev "$primary" <names.json
  "$helper" vault pull-merge-plan dev .dev.vars --from "$primary" <names.json
  "$helper" vault pull-merge dev .dev.vars "$lab/recovery" --from "$primary" <names.json
  "$helper" vault pull-merge-check dev .dev.vars "$lab/recovery" --from "$primary"
  "$helper" vault pull-undo dev .dev.vars "$lab/recovery" --from "$primary"
)
```

- 计划和合并要求主文件名与环境匹配，两个文件都已存在且符合上面的安全要求。主文件中每个受管字段都必须已经是预期引用。只按配置生成引用，主文件的其他赋值不会复制到目标。报告显示 companionOf 和 primaryChecked。若输入上游分组文本，在 --from 参数之后加 --shipkey-list。
- 主文件和 .dev.vars 分两次处理，分别核对并使用独立恢复目录。不会自动创建额外的 .dev.vars。项目根目录有 Wrangler 配置时，请使用上表所列的主文件流程。
- 检查与撤销只核对 .dev.vars 和对应的恢复记录，primaryChecked 为 false。即使主文件已移动或修改，也能单独撤销。项目配置、类型或 .dev.vars 内容发生变化时拒绝自动恢复。不要把一份文件的备份用于另一个文件。

### 对照原版 pull

[原版命令对照脚本](../checks/shipkey-pull.py)还在三种环境、四种项目布局中更新了 624 个已有非空引用并完整还原 12 份原件。对照的是 ShipKey 原版 pull 向模拟客户端请求的字段位置。原版写入虚构明文，DevKey 写入引用。测试没有验证真实密钥库或实际值。

单文件新建与按名称合并都已用原版 pull 访问虚构客户端的 312 个选定位置对照，覆盖 3 种环境和 4 种项目布局。按名称合并后验证 12 次撤销。仅比较选中字段、引用路径和文件行为，未读取真实密钥或验证账号权限。

模板合并在三种环境、四种项目布局下共 12 组。离线核对 156 个空值、84 个已有匹配引用、72 个缺失字段和逐字节撤销。另从原版 pull 向虚构客户端请求的位置中隔项选取 312 个，核对 DevKey 合并结果并恢复全部原件。这些测试没有访问真实库。

[离线脚本](../checks/vault-selection.py)覆盖 12 次合并和撤销，包括 312 个空值、156 个已有正确引用和 156 个缺失字段。另用 [原版命令对照脚本](../checks/shipkey-pull.py) 在与上文兼容性验证相同的隔离环境执行。脚本只给测试客户端提供虚构名称和合成常量，主文件测试关闭附加 .envrc 与 .dev.vars 同步。分别对照 12 次新建和 12 次已有文件合并，检查文件目标、0600 权限、保留的普通赋值、字段名和引用位置，再撤销 DevKey 的合并。另在 dev、test_2、prod 打开原版附加 .dev.vars 同步，分别测试文件缺失和文件已有两种情况，核对 156 个字段位置、权限和独立撤销。两边写入的内容和追加顺序可以不同。此测试不需要也不验证真实密钥库登录。

```sh
python3 -I checks/shipkey-pull.py /absolute/path/to/devkey /absolute/path/to/bun /absolute/path/to/shipkey
```

## 为 direnv 生成引用文件

在没有 .envrc 的可信项目中，可以只导出明确选中的 1Password 引用。例如本地测试只需要 DEMO_API_KEY，项目还配置了 DEMO_OTHER。生成文件只含一条静态 export 和说明注释。direnv 加载后，DEMO_API_KEY 的值仍是以 op:// 开头的字符串。与上游 [ShipKey pull](https://github.com/chekusu/shipkey/blob/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/src/commands/pull.ts) 的区别是进入目录时不执行 op read，真实密钥不会自动进入整个终端会话。

### 只用虚构项目检查生成结果

以下例子在新临时目录中运行，不执行 direnv 或 1Password。需要 Python 3 提取计划摘要。不要将示例中的自动传递摘要步骤直接用于未经审查的项目。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
(
  set -eu
  umask 077
  cd "$(mktemp -d)"
  printf '%s\n' '{"project":"demo","vault":"Demo Vault","providers":{"Sample":{"fields":["DEMO_API_KEY","DEMO_OTHER"]}}}' >shipkey.json
  printf '%s\n' '[{"project":"demo","env":"dev","provider":"Sample","vault":"Demo Vault","field":"DEMO_API_KEY"},{"project":"demo","env":"dev","provider":"Sample","vault":"Demo Vault","field":"DEMO_OTHER"}]' >names.json
  "$helper" vault envrc-plan dev DEMO_API_KEY <names.json >plan.json
  pin="$(python3 -I -c 'import json; print(json.load(open("plan.json"))["sha256"])')"
  "$helper" vault envrc-create dev "$pin" DEMO_API_KEY <names.json
  "$helper" vault envrc-check dev DEMO_API_KEY
  shasum -a 256 .envrc
)
```

预期 created 和 checked 分别为 true，两个报告和 shasum 的 SHA-256 相同。摘要只绑定预期输出字节，不能证明密钥库内容或清单来源。

### 实际使用

1. 确认项目根目录、正式 shipkey.json、环境和所有引用映射可信。先检查 direnv 的全局配置和自动信任目录，避免未审核文件自动生效。让 Git 忽略 .envrc、清单和计划文件。文件中的变量名、项目名和密钥库路径可能敏感。
2. 运行 envrc-plan ENV FIELD...，通过标准输入提供完整的单环境名称清单。至少选一个已配置的字段，不能重复。只接受大写英文字母开头、由大写字母、数字、下划线组成的变量名。会拒绝常见的 shell 控制变量以及 OP_、DIRENV_、DEVKEY_、CODEX_ 等保留前缀。请自行审查所选名称对目标程序的影响。
3. 核对字段和计划，保存 sha256。使用 envrc-create ENV SHA256 FIELD...，再次提供完整清单。两步都允许在末尾加 --shipkey-list 读取原版文本，但文本无法核实库名。字段排序不影响输出。任何已有 .envrc 都会阻止生成，包括空文件、其他工具生成的文件及链接。不会写入 .env、覆盖旧文件或回退到 Bitwarden 明文输出。
4. 运行 envrc-check ENV FIELD...，无需清单。核对文件字节、0600 权限、归属和摘要，并自行逐行检查内容。确认只有预期的静态引用后，才在可信目录自行决定是否执行 direnv allow。不要直接 source 未经审查的文件。通过检查不表示 direnv 已信任文件。
5. 只有确需解引用时才在受控的终端使用已核实的 1Password 账号和官方 CLI，例如 `op run -- /absolute/path/to/trusted-test`。先核对该进程会继承的全部环境变量和其他引用。获准后程序及其子进程可能读到真实值，避免在调试日志、崩溃报告或不可信程序中暴露它们。不要用该方法给整个 Codex 会话提供长期密钥。
6. 停用时先停止相关进程，再在相同目录执行 direnv deny，确认终端已卸载变量。已启动的其他进程可能仍保留旧环境。需要更换配置时，先核对并单独保管原文件，然后重新计划。DevKey 不会撤销 1Password 账号授权，也不会擅自更改 direnv 信任状态。

### 独立复测

[隔离测试](../checks/envrc.py)使用临时 HOME、项目和 direnv 信任记录，只允许与预设测试字节完全相同的文件。已用 direnv 2.38.2 在 dev、test_2、prod 检查未授权、加载后仅导出两个选中字段、内容改变后失效及明确拒绝。还会迁移其中一个字段，核对旧授权无法加载更新后的脚本、重新允许后两个字段的实际引用和独立撤销的结果。另用[上游对照](../checks/shipkey-pull.py)核对三个环境共 156 项变量名和引用路径，并检查已有自定义 .envrc 被保留。测试不执行上游生成的 shell 文件。

```sh
python3 -I checks/envrc.py /absolute/path/to/devkey /absolute/path/to/direnv
```
