# 核对项目密钥名称与同步记录

`devkey vault project-status ENV` 在项目根目录读取正式的 `shipkey.json`，把密钥库字段与当前范围内 GitHub 仓库、Cloudflare Worker 的用处列在同一份报告里。它可以回答某个字段在库里放错了条目时，哪些目标名称会受到影响，也能找出目标清单里单独缺失的名称。

如果配置了 [GitHub 仓库来源](scan.md#限制-github-仓库的密钥来源)，只提供当前来源及未绑定仓库的清单。其他来源的仓库即使只传空数组也会被拒绝。报告中的 githubSources 分别按 boundHere、excluded、unbound 统计当前来源、其他来源与未限制来源的仓库数。

如果配置了 [Worker 环境绑定](scan.md#分开配置多个-worker-环境)，只提交已绑定到当前环境及未绑定的 Worker 清单。提供其他环境的目标会导致拒绝。报告中 workerEnvironments 的 boundHere、excluded、unbound 分别是当前环境、被排除的其他环境、未绑定的 Worker 数量。destinationPosition 保留全部目标的原始排序位置，可能跳号。密钥库字段清单仍按整个 providers 核对。同步记录及轮换计划也使用同一目标范围。

这是离线只读检查。默认只接收名称和范围信息，不读取环境文件。可[显式核对同步记录或本地测试文件](#逐个目标核对同步记录)。两种方式都不调用密钥库、GitHub、Wrangler 或项目脚本，也不输出指纹。**即便退出码为 0，值是否一致、清单是否完整、来源身份是否可信仍需单独核实。** 不要用这份结果授权部署、轮换或删除。

如果手上有原版 synced.json，可以用 [ledger-status 核对历史时间与本地文件](ledger-status.md)。如果已有另一台开发机的历史副本，可[并排检查两份记录](ledger-status.md#离线核对两份同步记录)。如使用 Bitwarden 专用文件夹，可在本机终端[比较当前字段与原版历史记录](ledger-status.md#直接比较-bitwarden-中的当前值)。要核对某次多目标任务，另用 [sync-run status 和 review](sync-run.md#查看归档与核对变化)。前者可离线查归档。后者需本人在 Mac 上联网复查来源版本和目标元数据，不会读取密码库字段值。

## 用虚构数据试跑

只需要 Mac 预览包中的辅助程序。按实际安装位置修改第一行。以下命令在私有临时目录创建演示配置。整个示例不需要账号或管理员权限。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
(
  set -eu
  umask 077
  cd "$(mktemp -d)"
  cat >shipkey.json <<'JSON'
{
  "project":"demo", "vault":"Demo Vault",
  "providers":{"Example":{"fields":["FIRST","SECOND"]}},
  "targets":{
    "github":{"owner/demo":{"ALIAS":"SECOND","FIRST":"FIRST"}},
    "cloudflare":{"demo-worker":["FIRST","SECOND"]}
  }
}
JSON
  "$helper" vault project-status dev <<'JSON'
{
  "project":"demo", "vault":"Demo Vault", "backend":"1password", "env":"dev",
  "fields":[
    {"project":"demo","vault":"Demo Vault","env":"dev","provider":"Example","field":"FIRST"},
    {"project":"demo","vault":"Demo Vault","env":"dev","provider":"Example","field":"SECOND"}
  ],
  "targets":{
    "github":{"owner/demo":[{"name":"alias"},{"name":"FIRST"}]},
    "cloudflare":{"demo-worker":[
      {"name":"FIRST","type":"secret_text"},
      {"name":"SECOND","type":"secret_text"}
    ]}
  }
}
JSON
)
```

应得到 `allRequiredNamesMatched=true`。GitHub 的 `sourceFieldPositions` 为 `[2,1]`，Worker 的为 `[1,2]`。试着只把第二条 fields 中的 provider 改成 Other 后重跑，命令会打印完整报告并非零退出。此时应当看到以下定位信息。

| 位置 | 结果 | 含义 |
| --- | --- | --- |
| inventory.wrongItemPositions | [2] | SECOND 出现在其他条目 |
| GitHub unmatchedSourcePositions | [1] | 第一个名称 ALIAS 引用了 SECOND |
| Worker unmatchedSourcePositions | [2] | 第二个名称 SECOND 受影响 |
| 两个目标各自的 missingPositions | [] | 两边的目标名称仍然齐全 |

## 准备实际清单

先在可信终端确认账号和目标，核对[正式配置](vault.md)与[单目标清单](destinations.md)。不要传入密钥值、.env、完整条目、CLI 登录输出或原始密钥库导出。名称和项目归属也可能敏感，避免写入终端历史、日志或 Git。若必须落盘，请在项目外使用自己的私有目录和 0600 权限。

标准输入为一个 UTF-8 JSON 对象，最大 128 KiB。顶层六个字段都必需，不接受额外字段或重复键。

- project、vault、backend、env 要与本次配置和命令相符。配置省略 backend 时，输入仍需写 1password。另一种取值为 bitwarden。
- fields 接受与 [vault inventory](vault-review.md) 相同的五字段 SecretRef 数组，每一行都要和当前范围匹配。请填写真实存储的条目标题。此处不接收省略库名的 ShipKey 分组文本。没有可核实的清单时传 null。
- targets 按正式配置的服务类型、目的地原名分组。把 `gh secret list --json name` 或 `wrangler secret list --format json` 返回的完整名称数组放在相应目的地下。只接受 github 和 cloudflare，不接收配置中不存在的目的地。没有目标时传空对象。未取得的目的地可省略或传 null。**空数组表示已查到且没有任何名称**，不能用它表示查询失败。
- 最多 128 个目的地，每份数组最多 1024 行。GitHub 名称不区分大小写，Worker 名称严格区分。支持配置中的同名数组、别名映射和已核实归属的 1Password 引用。引用指向其他环境、名称冲突或输入不合规时，命令非零退出且标准输出为空。

## 读懂报告

所有序号从 1 开始。库字段按字段名的 ASCII 升序排列。目标按 github、cloudflare 分组，各组内部按目的地原名的 ASCII 升序编号。每个目的地内部的数组保留顺序，对象按目标名称的 ASCII 升序排列。报告隐藏项目、条目、字段和目的地的实际名称。

- inventory 分别给出缺少、放错条目、同名出现在多个条目的字段序号。未提供密钥库清单时整项为 null。
- 每个目的地的 sourceFieldPositions 按目标名称顺序列出库字段序号。unmatchedSourcePositions 指向来源存在问题的目标名称位置。missingPositions 指向该目的地未找到的名称位置。前者依赖库清单，后者依赖目标清单。没有对应清单时为 null。
- allListsSupplied 仅表示每份清单都有输入。knownGaps 为 true 表示已发现至少一项缺失、归属不符或歧义。两者可以同时为 false。只有清单全部提供且没有已知缺项才返回 0。多余名称按数量汇总，不影响退出码。

检查已知项目和目标时可先运行本命令，再单独用 [scan --project --git](scan.md) 检查 Git 暴露情况，用 [push-plan](push.md) 检查本地文件优先级。需要明确后续影响时可查看[轮换清单](rotation.md)。

## 逐个目标核对同步记录

当名称清单看起来齐全，但你怀疑某个 GitHub 别名或 Worker 绑定还需要更新时，可追加 `--ledger`。标准输入仍然只接收上面的六字段名称清单。命令不会寻找默认记录、登录密钥库、获取远端值或执行同步。两种后端都支持此检查。

在有至少一个目标的项目根目录操作。以下假设你已把经过核实的清单保存在项目外的个人私有目录，并有一份自己的 [ShipKey 同步记录](ledger-status.md#读取原版记录)。请按实际位置调整路径。第一条命令只核对名称和历史。只有已经有受保护的本地测试文件且需要比较时，才运行第二条。

```sh
inventory="$HOME/private/demo-dev-names.json"
ledger="$HOME/.shipkey/synced.json"
"$helper" vault project-status dev --ledger "$ledger" < "$inventory"
"$helper" vault project-status dev --ledger "$ledger" --compare .env.dev < "$inventory"
```

`--ledger` 仅接受以 synced.json 结尾的绝对路径。可选的 `--compare` 只读取明确指定的当前环境文件，沿用[本地文件与权限要求](ledger-status.md#离线命令的文件和隐私边界)。不能用未区分环境的 .env、别的环境、符号链接或指向其他机器的命令代替。请勿为了比较而从密钥库导出明文。仅需并排看两份同步记录时，单独用 [ledger-status --peer](ledger-status.md#离线核对两份同步记录)。

每个目的地会新增 entries 数组。position 表示目标名称位置，sourceFieldPosition 表示当前配置中的来源字段位置。沿用上例的 GitHub 第一个别名，如果名称仍在目标清单中，来源名称已放错条目，且本地文件与当时提交的短指纹不同，可能看到以下结果。

```json
{
  "position": 1,
  "sourceFieldPosition": 2,
  "record": "recorded",
  "syncedAt": "2025-01-02T03:04:05.000Z",
  "localComparison": "different-short-fingerprint",
  "issues": ["source-unmatched", "local-different"]
}
```

| issues 中的提示 | 先核对什么 |
| --- | --- |
| source-unknown、target-unknown | 未提供对应清单。核对读取账号和查询结果 |
| source-unmatched | 核对 inventory 中缺失、归属错误或重名的字段序号 |
| target-missing | 核对目标名称、GitHub 别名或 Worker 大小写 |
| no-record、other-environment | 未找到该位置的记录，或记录属于其他环境。不会输出其他环境的时间 |
| local-different | 本地字面值与该次提交的短指纹不同。核对本地文件来源和历史配置 |
| local-uncompared | 有记录，但本地字段缺失、为空、为引用或超出支持范围。查看 [localComparison](ledger-status.md#可选的本地比较) |

同一来源有多处用途时，每个位置独立判断。attentionEntryCount 只计算至少有一项提示的目标位置。即使它为 0，也可能有尚未映射到任何目标的库字段缺失。请以 attentionRequired、命令退出码和完整报告为准。allRequiredNamesMatched 与 knownGaps 仍只描述名称。未选择本地文件时 differentCount 和 uncomparedCount 为 null。选择后，缺少当前环境记录的位置也计入 uncomparedCount。

所有请求的检查都通过才退出 0。有完整报告但需要人工处理时返回非零。输入、文件权限或范围错误时非零退出且不输出报告。记录只有 32 位短指纹，无法证明当前线上值或密钥库值相同。即使 issues 为空，也不要据此自动重发、轮换或覆盖配置。

## 与 ShipKey 对照

在仓库根目录使用普通用户执行。第一条测试不依赖 Bun 或联网。第二条需要可信的 [ShipKey 原版](https://github.com/chekusu/shipkey/tree/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac) 检出、已安装的上游依赖和 Bun。运行前审查检出与依赖，测试会执行上游代码。

```sh
python3 -I checks/project-status.py "$helper"
python3 -I checks/project-status.py "$helper" /path/to/bun /path/to/shipkey
```

测试向原版 buildStatus 和 hasProblems 注入虚构的密钥库、目标清单与空同步记录。2 种后端、3 个环境各 12 组，每组含 2 个目标。54 组对是否需处理的判断一致，另 18 组 DevKey 会报告同一字段存在于多个条目、Worker 名称仅大小写不同或未取得目标清单。原版还可以结合实际读取和同步记录判定值发生变化。以上仅比较名称。

脚本还将每组清单分别配合两项都未改变、一项改变、两项改变、缺少一条记录、另一环境的记录，共 360 份报告、1440 个目标位置。上游对照通过 Ledger.open 读取合成历史，模拟密钥库返回的值与 DevKey 选择的虚构本地文件一致。整份报告是否需要处理的判断有 282 份一致，78 份 DevKey 额外要求复查。除了上述名称差异，显式请求历史核对时，DevKey 也将缺少记录和记录属于其他环境列为待复查。没有读取真实值，也不将短指纹相符报告成线上已同步。
