# 向一个或多个目标分步同步测试字段

Mac 的 `vault sync-run` 支持 1 到 8 个不同的目标名称位置。每条 `send` 只发送一次，必须由操作者重新核对并确认。一次任务使用一个专用 1Password 条目的一个隐藏字段。可以组合本人私有仓库和现有 Worker，也可以使用同类目标。暂不支持组织仓库、Bitwarden、批量自动执行、跨项目续办或 iPhone 代签同步。

**只用虚构值和自己控制的隔离测试资源。** 写入的仓库密钥可能被工作流使用。更新 Worker 可能立即发布新版本并影响全部流量。不要对生产、公开仓库、DevKey 账号服务或网关试验。开始前备好独立恢复方案。若只是要检查映射，请用[离线检查](destinations.md)。

如需在手动轮换里登记全部目标，须先记录 saved，再用 [start-rotation 和 record-rotation](rotation.md#用本轮同步回执登记目标)。普通 start 创建的任务不能事后关联。

## 无账号验收

在源码根目录执行以下测试。它们用模拟目的地、虚构条目和一次性项目目录测试并发、崩溃、丢失回执、版本变化、进度损坏和拒绝非交互操作。测试输出中的 ignored 是由父测试单独启动的子进程入口。

```sh
cargo test --locked --manifest-path devkey/Cargo.toml sync_run
```

## 先检查全部目标

如有[Worker 身份绑定](scan.md#绑定-worker-的账号和脚本)，每组 --worker 的账号及脚本 tag 都必须与本地记录一致。即使 GitHub 目标排在前面，后面的 Worker 参数不符也会拒绝整份计划。启动任务后不要更改绑定，原配置是任务记录的一部分。

按 [GitHub 准备步骤](github-sync.md#准备) 和 [Worker 准备步骤](worker-sync.md#前提)核实官方客户端、本人登录、仓库数字 ID、gh 文件摘要、测试 Worker 的账号与脚本 tag。沿用两篇文档中的变量，另将测试脚本名记为 worker。Cloudflare 的短期受限令牌只在本机隐藏提示中输入，预检与发送时分别提供，用完撤销。不要把令牌或字段值放进参数、配置、环境、日志或聊天。名称和 ID 会出现在进程列表与历史中。请使用普通用户可信 Mac 本地终端，避免共享、录屏、远程控制和重定向。

在自己拥有、其他用户不可写的临时项目中使用如下 shipkey.json，把两个目标改为实际测试名称。把 `.devkey-sync*.json` 加入该项目的 Git 忽略规则，避免同步到云盘或打包。

```json
{
  "project": "demo",
  "vault": "Demo Vault",
  "providers": {"Test Provider": {"fields": ["KEY_NAME"]}},
  "targets": {
    "github": {"owner/repository": {"GH_ALIAS": "KEY_NAME"}},
    "cloudflare": {"demo-worker": {"CF_ALIAS": "KEY_NAME"}}
  }
}
```

以下 bash 或 zsh 示例假设 GitHub 尚无 GH_ALIAS，Worker 已有可替换的 CF_ALIAS。请先按单目标文档分别执行 check。每组以 --github 或 --worker 开头，紧接 create 或 replace。同一仓库可选多个不同名称，所有仓库须使用同一份 gh。同一 Worker 可选多个不同的绑定，更新每个绑定均可能立即发布新版本。

```bash
scope=(dev KEY_NAME "$account" "$vault_id" "$item_id"
  --github create "$repo" "$repo_id" GH_ALIAS "$gh_sha"
  --worker replace "$worker" "$cf_account" "$script_tag" CF_ALIAS)
"$helper" vault sync-run start "${scope[@]}"
"$helper" vault sync-run status
```

start 会联系服务核对元数据，检查每个动作与目标现状是否匹配，并复核来源版本。此步不读取字段值，不提交远程写入。所有检查通过后才在项目生成权限为 0600 的 .devkey-sync.json。保留原参数和顺序。记录含任务 UUID、操作、进度及项目、参数、来源身份与目标元数据的摘要，不保存令牌、字段值或字段值摘要。公开元数据仍可能被猜测，勿分享记录。

## 单目标同步与历史

如果只写一个 GitHub Actions 名称或一个 Worker 绑定，并且需要留下回执，请在上面的预检前选择下列一种范围。把名称换成项目中实际的别名，按 check 的结果选择 create 或 replace。选择一个目标只需准备对应服务。

```bash
# 选项一，只新建一个 GitHub Actions 名称
scope=(--single dev KEY_NAME "$account" "$vault_id" "$item_id"
  --github create "$repo" "$repo_id" GH_ALIAS "$gh_sha")
```

```bash
# 选项二，只替换现有 Worker 的一个绑定，会影响部署
scope=(--single dev KEY_NAME "$account" "$vault_id" "$item_id"
  --worker replace "$worker" "$cf_account" "$script_tag" CF_ALIAS)
```

1. 执行 `"$helper" vault sync-run start "${scope[@]}"`。如要登记手动轮换，改用[轮换流程](rotation.md#用本轮同步回执登记目标)。只在该字段配置了唯一目标时才能用单目标回执登记整轮。
2. 核实任务编号并记为 run。确认 next 为 1、目标和动作正确后，手动运行 `"$helper" vault sync-run send "$run" 1 "${scope[@]}"`。这一步需要两次确认，会读取测试条目并提交。**不要发送第 2 步。**
3. 在原目录运行 `"$helper" vault sync-run status "$run"`。若 uncertain 为 true，先按[中断或结果不明](#中断或结果不明)核实。完成后可以 review，登记轮换的任务须先 record-rotation 再 archive。普通任务可直接归档，随后用 `"$helper" vault sync-run history --scope "${scope[@]}"` 查看记录。

保留数组开头的 `--single`。省略它时必须选 2 到 8 个位置，避免多目标命令意外截短后被接受。单目标日志使用第 5 版格式，已完成的记录必须包含提交后的元数据回执。旧版程序无法识别这一格式。不带 `--record` 的直接写入不会生成日志，已有操作不能补录。请勿为了生成日志而重复写入。

## 给直接同步保存回执

如果平常在 Mac 私人终端用 `vault sync-github` 或 `vault sync-worker`，可在 **create 或 replace 之前** 加 `--record`。先按上文准备专用项目、Git 忽略规则和隔离资源，再按对应服务的说明运行原来的 check。check 不接受此选项。即使只有一条命令，仍需在终端分别确认读取测试条目和特定目标的这一次写入。

下面沿用上节的两组示例，按实际目标只选一组。**选择直接同步后，不要再运行 start 或 send。** 如果已通过分步方式写过该目标，请跳过这里的写入示例。

```bash
# 仅在本人管理的私有测试仓库新建一个名称
"$helper" vault sync-github --record create dev "$repo" "$repo_id" GH_ALIAS KEY_NAME "$account" "$vault_id" "$item_id" "$gh_sha"
```

```bash
# 仅在独立测试 Worker 中替换一个绑定，可能立即部署
"$helper" vault sync-worker --record replace dev "$worker" "$cf_account" "$script_tag" CF_ALIAS KEY_NAME "$account" "$vault_id" "$item_id"
```

- 确认时会看到任务编号和记录文件名。没有提交意图时取消不会生成任务。最后复查通过后，DevKey 在项目目录锁内先保存权限为 0600 的 `.devkey-sync.json`，再提交一次。已有活动任务、目录锁占用或无法保存意图时停止。不要同时运行多个写入命令。
- 成功时输出和 `sync-run send` 相同的第 5 版单目标任务报告。保留 `run` 编号。确认 `complete=true`、`uncertain=false` 和目标为 `metadata-confirmed`。回执只确认元数据变化，`valuesVerified` 始终为 false。记录中没有字段值、值的摘要或访问令牌。
- 命令中断或看不到报告时，先在原项目运行 `"$helper" vault sync-run status`。出现 `uncertain=true` 表示可能已经写入，即使中断发生在发出请求之前，也不能据此重发。按[中断处理](#中断或结果不明)核实。日志损坏或缺失也不能证明远端没有改变。
- [汇总历史](#汇总本地同步历史)和[复核元数据](#查看归档与核对变化)使用上节与实际写入一致的 `--single` 范围，保留原动作、名称、ID 和摘要。已完成的任务需用 `"$helper" vault sync-run archive "$run"` 归档，才能开始下一次提交。直接记录不关联轮换。要登记轮换，请从 start-rotation 开始。

## 同一仓库的多个别名

例如，迁移期间新旧两套 GitHub Actions 工作流分别使用 GH_ALIAS 和 GH_SECOND，同一 Worker 还需要 CF_ALIAS。在配置中把仓库的映射改成下方形式，保持两个名称都指向同一个测试字段。

```json
{"GH_ALIAS":"KEY_NAME","GH_SECOND":"KEY_NAME"}
```

先独立核实仓库身份、用户和每个名称的现状。以下假设 GH_ALIAS 已存在、GH_SECOND 尚未创建、CF_ALIAS 已存在。按实际测试资源选择动作。参数中没有字段值。

```bash
scope=(dev KEY_NAME "$account" "$vault_id" "$item_id"
  --github replace "$repo" "$repo_id" GH_ALIAS "$gh_sha"
  --github create "$repo" "$repo_id" GH_SECOND "$gh_sha"
  --worker replace "$worker" "$cf_account" "$script_tag" CF_ALIAS)
```

- 上例有三个同步位置，分别在序号 1、2、3 处单独核对和确认。若只有仓库中的两个别名，可省去 Worker 组。使用上一节的 start 或[关联轮换](rotation.md#用本轮同步回执登记目标)的 start-rotation，二者只选一个。后续始终保留原参数和顺序。
- 每个仓库路径必须与一个数字 ID 一一对应，名称使用 GitHub 规范大写形式。拒绝同一个位置重复出现，即使两次动作不同。只接受本人控制的私有测试仓库。客户端最多复查 100 个仓库级名称。预检和发送前会核对当前总数加该仓库剩余 create 数量，超过 100 时停止。该检查无法为其他客户端的并发写入预留名额。
- 每个别名都要重新确认读取与提交。中断时先查 status，任何 uncertain 都会阻止继续。已完成后用 review 分别核对每个别名的时间和所有者。切勿将其中一项的成功当作整个仓库的成功。
- 如需通过 record-rotation 登记轮换，必须覆盖配置中这个字段的全部别名和目标。某个别名回执缺失或目标发生变化时，整次登记不会推进。请使用支持多别名的同版工具完成和归档，旧版本可能拒绝继续。

## 同一 Worker 的多个绑定

一个测试 Worker 迁移绑定名期间，旧版和新版代码可能同时使用同一测试字段。先给同一 Worker 设置两个名称，分别用 [sync-worker check](worker-sync.md#先做只读检查) 核对。下面假设 CF_ALIAS 已存在，CF_SECOND 尚不存在。

```json
{"cloudflare":{"demo-worker":{"CF_ALIAS":"KEY_NAME","CF_SECOND":"KEY_NAME"}}}
```

把上面的映射放入 shipkey.json 的 targets。先在隔离测试账号检查每个中间版本能否正常运行。以下只核对计划和已有状态，不提交绑定。

```bash
scope=(dev KEY_NAME "$account" "$vault_id" "$item_id"
  --worker replace "$worker" "$cf_account" "$script_tag" CF_ALIAS
  --worker create "$worker" "$cf_account" "$script_tag" CF_SECOND)
"$helper" vault sync-run start "${scope[@]}"
"$helper" vault sync-run status
```

- 多目标模式合计限 2 到 8 个。同一脚本名只能对应一个账号和脚本 tag，一个 tag 也只能对应一个脚本。绑定名不能重复，包括仅大小写不同的名称。首次预检要求同一脚本的所有位置看到相同部署、版本和绑定清单。
- 每次 send 都要逐项确认，可能产生独立的线上部署。**不能原子更新多个绑定。** 首次核对预检结果，之后核对同一脚本上一次成功写入的回执。previousWorkerPosition 标出那次写入的序号。中间可以有其他目标。出现其他部署、前一项结果不明或回执缺失时停止，不自动重发或回滚。即使元数据符合预期也不能排除并发变更。
- review 逐项核对名称、类型和最新部署。deploymentReceiptPosition 指明用作比较依据的同脚本提交序号。每一步的原始回执均保留。只有所有目标复查通过，才能通过 record-rotation 一次性登记轮换。同一个 Worker 最终只计一个轮换目标。
- 同一脚本涉及多个绑定时，使用第 4 版同步记录。旧版工具无法续办这种任务，回退前请用当前版本完成或按流程放弃并归档。归档后旧版仍可能无法列出历史。请保存本版工具和原参数，勿编辑任务文件。没有重复脚本的任务继续使用原格式。

## 每次只推进一步

从 status 的 run 手工核对任务 UUID 并赋给 run 变量。next 从 1 开始。下面每行都应单独执行，先检查上一条结果，再决定是否继续。每次 send 复查当前目标与来源，两次确认分别允许读取完整测试条目和提交一个字段。取消确认后用 status 检查进度。

```bash
"$helper" vault sync-run send "$run" 1 "${scope[@]}"
"$helper" vault sync-run status
```

仅在第一项目标已确认、next 为 2 且准备好发布测试 Worker 时继续。

```bash
"$helper" vault sync-run send "$run" 2 "${scope[@]}"
"$helper" vault sync-run status
```

status 仅查看本地记录。metadata-confirmed 表示提交时已取得预期响应并通过远端元数据复查。两个服务都无法读回实际密钥，valuesVerified 始终为 false。其他目标之后的变动不会被本步发现。请分别在受控测试环境验证实际功能，不要回显值。确认 complete 为 true 后执行 `"$helper" vault sync-run archive "$run"`。它会保留 .devkey-sync-任务UUID.json，已有同名文件时拒绝覆盖。随后按各服务的测试计划清理测试资源。

## 中断或结果不明

- 重新打开终端后在原项目运行 status。只有 next 指向对应序号且状态明确时，才可用相同参数继续。切勿用脚本重试。项目、配置、来源用户、条目版本或当前目标不匹配时停止。未归档期间该目录中直接调用 sync-github 或 sync-worker 写入也会被拒绝，仍可 check。
- 每次发送前先写入待确认状态。进程崩溃、返回丢失、远端核对失败都有可能留下 uncertain 为 true 和 next 为空。即使请求可能没有送达，也不得直接重发。先查服务端历史、部署和本地记录，逐个目标核实或手工恢复。记录丢失、损坏或写盘失败时同样处理。不要删除记录或复制旧版本来解锁。
- 确需结束未完成任务时，在独立核实所有受影响的目标后运行 `"$helper" vault sync-run abandon "$run"`，按提示手工输入 ABANDON 加空格和任务 UUID。只归档本地记录，已经写入的值和部署不会回滚。重新开始前按当前实际状态重新选择动作。
- 目录锁与校验和只能协调同一项目内遵守协议的客户端并检测意外损坏。无法防范同用户恶意篡改、删除或恢复记录，亦无法阻止另一项目或其他客户端并发修改远端。服务不提供跨目标事务或条件更新保证。

## 汇总本地同步历史

忘记任务编号时，可以在原 Mac 项目目录的交互式终端运行第一行。手边有启动任务时完整的 scope 数组时，可以再运行第二行，标出同一目录、同一配置和同一组参数的任务。两条命令只读本地记录，无需登录或提供令牌。

```bash
"$helper" vault sync-run history
"$helper" vault sync-run history --scope "${scope[@]}"
```

- `runs` 首先列出当前未归档的任务，再按 UUID 排列归档。记录没有可信时间，不能用顺序推断哪一次最后写入。每个任务会列出目标类型、动作、处理状态和保存的提交回执数量。旧记录可能没有回执。报告不输出目标名、凭据、原始摘要或字段值。
- `total` 统计全部任务，`archived` 统计归档，`completed` 统计全部目标都曾确认元数据的任务，包含尚未归档的已完成任务。`abandoned` 统计未完成即归档的任务。`uncertain` 包含所有结果不明的任务，即使已经放弃。这些计数会重叠。
- `--scope` 通过 `scopeMatches` 和每行的 `matchesScope` 标明匹配情况。目标顺序、动作或配置发生变化都可能导致不匹配。其他任务仍会列出，以免遗漏中断记录。不带参数时也会列出从别处复制进来的有效记录，不能据此推断任务来自当前项目。
- 有未归档、已放弃、无记录或指定范围无匹配时，命令会输出报告，`attentionRequired` 为 true 并返回非零。只要包含放弃记录，后续汇总仍会提示。目录锁被占用、归档超过 128 份、发现错误文件名、权限异常、重复编号、校验失败或两次读取不一致时，整份报告不可用。保留原记录，单独按编号核实。
- 汇总不会连接远端或重新提交。所有行的 `next` 均为空。继续未完成任务前单独用 status 核对。核对已提交过的目标用下节的 review。即使退出码为 0，也无法证明远端仍处于相同状态或密钥值一致。

可在仓库根目录运行 `python3 -I checks/sync-history.py "$helper"`，用隔离目录中的虚构记录验证 Mac 终端行为。请使用辅助程序的绝对路径。

## 查看归档与核对变化

先确定要查的任务编号。无参数 status 只显示当前任务，指定编号则可读取该任务的活动或归档记录。这两种查询均不联网，不需要密码库登录。编号应来自本人保留的报告或项目目录中的归档文件名。

```bash
"$helper" vault sync-run status "$run"
```

若要核对这次提交之后发生的变化，在原项目、原配置下恢复 start 时完整的 scope 数组，保持原顺序、动作和所有 ID。即使原来使用 create，复查也不要改为 replace。用本人原来的 Mac 登录和受限的测试账号执行以下命令。Worker 的令牌仅需读取权限。

```bash
"$helper" vault sync-run review "$run" "${scope[@]}"
```

review 会读取 1Password 条目清单、GitHub 账号与仓库密钥名称和更新时间、Worker 版本与部署及绑定元数据。它不调用读取 1Password 条目原值的接口，不提交写入，不清除待确认状态，也不更新归档。它在开始和结束重新核对来源用户和条目版本。来源清单无法读取、配置不符、核对中切换用户或版本、进度记录在复查过程中改变时，中止并返回非零。

报告中的 state 和 complete 描述当时的进度。sourceMetadata 为 changed 表示与预检相比，条目版本或当前登录的用户 ID 不同。单独一项元数据变化不能证明字段值有变化。每个目标的 comparison 用下表解释。

| comparison | 解释 |
| --- | --- |
| matches-receipt | 与此任务提交后取得的目标元数据摘要一致 |
| matches-latest-deployment | 此绑定已确认，同脚本后面又有提交。当前名称仍在，元数据与最后一次已确认的部署回执一致 |
| matches-prior-deployment | 此绑定尚未提交，当前部署与同脚本前一次回执相符 |
| changed | 已提交，但当前元数据不同。Worker 普通代码部署也会触发变化 |
| missing | 曾确认过该名称，现在通过检查的清单里没有它 |
| no-receipt | 旧版只记录了已确认进度，缺少提交后摘要 |
| matches-preflight / changed-before-send | 本任务尚未发送，与预检状态相同或不同 |
| uncertain | 请求结果不明。即使现在同名密钥存在也无法确定是谁写入的 |
| unavailable | 无法取得可信的远端元数据，例如部署分流、权限不足、请求失败 |

只有任务全部完成、没有其他活动任务、来源元数据未变且每个目标都符合提交后摘要时，attentionRequired 为 false，命令退出码为 0。其余情况报告提示需要检查并非零退出。复查不会指示下一次写入，next 始终为空。来源、认证或记录错误也可能使复查直接停止。请不要把非零退出接到自动重试。

**本结果只适用于所选任务和本次采样。** 它不搜索哪个归档最新，不推断从未同步，不覆盖直接写入或其他客户端的历史。GitHub 时间戳精度、并发写入和服务端最终一致性都会影响判断。即使没有变化，也无法验证值，不能据此撤销旧凭据或授权部署。旧记录可以续办。第 1 版多目标记录续办并首次取得回执后会升级到第 2 版，旧程序无法读取，请勿混用。原有的已完成位置不会补造回执。

无账号对照测试可在可信的 ShipKey 5f0f7d6 已安装锁定依赖的源码目录之外，执行 `python3 -I checks/shipkey-sync.py /path/to/bun /path/to/shipkey`。脚本使用模拟来源、目的地和账本，比较八个目标全部可用、客户端不可用、读取失败、被拒绝及回执丢失。原版在第 4 个回执丢失后继续尝试剩余目标，本版的分步任务停在第 4 个位置。
