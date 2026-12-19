# 记录一次密钥轮换

当同一个字段以不同名称用于 GitHub Actions 和 Cloudflare Workers 时，可以先检查受影响的目标，再逐一核对名称并记录进度。中断后从同一项目重新查询。**实际生成、保管、分发、测试和撤销密钥由操作人完成。** 单独执行 vault rotation 不访问密钥库或服务商，不创建恢复密钥文件，也不替换现有凭据。请勿把任何密钥值放入参数、项目配置、名称清单或日志。

另可[用本轮同步回执登记目标](#用本轮同步回执登记目标)。该模式使用额外的 Mac 交互式命令，预检和复查会联网，发送会写入远端。

## 离线试跑

用普通用户在可信 Mac 上运行。示例只创建临时目录、虚构配置和进度文件。需要 jq 来提取本次编号。包含两个 GitHub 别名、一个 Worker 绑定及一个与本次轮换无关的仓库。所有确认都只代表本次模拟。按实际位置调整 helper。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
(
  set -eu
  umask 077
  cd "$(mktemp -d)"
  cat >shipkey.json <<'JSON'
{
  "project": "example",
  "vault": "Demo Vault",
  "providers": {"Sample": {"fields": ["TEST_KEY", "OTHER"]}},
  "rotation": {"TEST_KEY": {"rotator": "manual"}},
  "targets": {
    "github": {
      "demo/first": ["OTHER"],
      "demo/second": {"API": "TEST_KEY", "EXTRA": "OTHER", "SERVICE": "op://Demo Vault/Sample/example-dev/TEST_KEY"}
    },
    "cloudflare": {"demo-worker": ["OTHER", "TEST_KEY"]}
  }
}
JSON
  review() { "$helper" vault rotation dev TEST_KEY "$@"; }
  review
  started="$(review start)"
  run="$(printf '%s\n' "$started" | jq -er .run)"
  review record "$run" saved
  printf '%s\n' '[{"name":"TEST_KEY","type":"secret_text"}]' | review record "$run" target-2
  if printf '%s\n' '[{"name":"API"}]' | review record "$run" target-1; then
    exit 1
  fi
  review
  printf '%s\n' '[{"name":"API"},{"name":"SERVICE"}]' | review record "$run" target-1
  review record "$run" tested
  review record "$run" retired
  review archive "$run"
)
```

第一次提交 target-1 缺少 SERVICE，应返回非零且不改变进度。再次查询时 next 应只剩 target-1。第二次提交同时包含两个名称，随后可以登记测试、登记撤销和归档。测试输入只用于临时演练，请勿用它替代实际清单。

## 查看实际项目

在可信项目根目录，用已审查的 [shipkey.json](vault.md#正式项目操作) 和与本机辅助程序匹配的文档。将下例中的 dev、TEST_KEY 换成明确的环境和**字段名**。参数可能留在 shell 历史或进程列表。首次执行不加 start，只读检查范围。先确认工作区忽略 .devkey-rotation.json 和 .devkey-rotation-*.json，检查目录及 ACL，确保没有不可信的写入者。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
"$helper" vault rotation dev TEST_KEY
```

- 每个 targets 条目对应一个受影响的部署目标。按 github、cloudflare 的顺序列出。destinationPosition 是目标在该类下按完整名称 ASCII 升序排列的位置，包含未受影响的目标。namePositions 只标出需要更新的字段，数组按原顺序，对象按目标名 ASCII 升序。均从 1 开始。step 仅对受影响目标连续编号。示例的 target-1 是第 2 个 GitHub 仓库的第 1、3 项，target-2 是第 1 个 Worker 的第 2 项。
- 使用与 [vault target](destinations.md) 一致的规则。支持同一字段的多个别名、同名数组项和 1Password 的完整引用。只接受同一密钥库、条目、项目及环境。Bitwarden 使用字段名。最多检查 128 个部署目标。未知目标类型、错误环境、未配置的来源字段、含糊的仓库名或重复映射会拒绝整个计划，避免遗漏。检查所有映射，不会在来源写错时回退到同名字段。
- 配置只能覆盖已登记的使用者。还要人工检查其他工作区、缓存、服务和部署环境。targets 为空也要测试。命令不探测远程依赖。
- rotation 中每个选中字段的 rotator 可为 manual 或 cloudflare。手动模式假定可以保留旧密钥直至验证完成。Cloudflare 原地轮换会立即使旧值失效，oldValueInvalidatedOnRoll 为 true。应先确认独立恢复权限、维护窗口、可靠的密钥保存位置及应急流程。不能接受中断时不要执行原地轮换。
- Cloudflare 可用 options.account_id 指定 32 位十六进制账号标识，可用 admin_field 指向另一个已配置的字段。工具仅核对格式和字段归属，不使用管理凭据。禁止内嵌 admin_token。可选的 HTTPS guide_url、revoke_url 仅作元数据，不会被打开或展示。
- 未配置轮换方式时，明确采用独立创建新密钥的流程才可在 FIELD 后追加 --manual。它也会覆盖 Cloudflare 模式，所有后续命令须保持同一选项。已做原地轮换时不可选择此模式。

## 记录和恢复进度

同一项目目录只跟踪一轮。以下操作只在本机写入操作人报告的进度。使用命令前缀 `devkey vault rotation ENV FIELD`，需要时附加 --manual，再追加下表的参数。把 RUN 换成本次输出的完整 run。每次只登记已经独立核实完成的操作。

| 追加参数 | 应在什么情况下使用 |
| --- | --- |
| 不带参数 | 查看计划、当前 run、已登记的 recorded 和可登记的 next。断开、超时或未收到响应时，先查询再决定是否需要重试。 |
| start | 已确认全部使用方与风险，在外部操作之前新建记录。 |
| record RUN saved | 手动模式下已在服务商处创建新密钥并安全保存到目标密钥库，仍保留旧密钥。 |
| record RUN rolled-and-saved | Cloudflare 原地轮换已完成且新值已安全保存。旧值通常已失效，无法通过本地记录恢复。 |
| record RUN target-N | 已在该目标更新全部受影响名称，另经可信渠道确认实际写入。通过标准输入传入该目标名称清单。未完成目标可按任意顺序登记。 |
| record RUN tested | 全部目标登记后，已逐一验证实际调用及未在配置中列出的使用者。名称存在不能证明值已更新。 |
| record RUN retired | 仅手动模式。确认旧密钥已在服务商侧撤销。没有完成实际撤销时应保留待处理状态。 |
| archive RUN | 仅用于已完成的清单。将本地记录移至 .devkey-rotation-RUN.json，不覆盖已有文件。之后才可开始下一轮。 |

目标步骤的输入格式与 [vault audit](destinations.md#使用自己的清单) 一致。GitHub 只比较仓库 Actions 名称，不区分大小写。Worker 只接受 secret_text 名称且区分大小写。**先确认官方命令成功，核对账号、环境和目标，再记录。** 下例通过 shell 变量暂存仅含名称的输出，避免上游返回错误时登记进度。使用前逐项替换并确认目标与本次 run 匹配。不要开启 shell 跟踪。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
run='替换为当前编号'
(
  set -eu
  names="$(gh secret list --repo demo/second --app actions --json name)"
  printf '%s\n' "$names" | "$helper" vault rotation dev TEST_KEY record "$run" target-1
)
```

```sh
(
  set -eu
  names="$(wrangler secret list --name demo-worker --format json)"
  printf '%s\n' "$names" | "$helper" vault rotation dev TEST_KEY record "$run" target-2
)
```

名称清单本身没有可信的目标标识。核对通过只说明提供的清单含全部所需名称。工具不会验证值、操作人身份、上游成功状态或旧密钥失效。checklistComplete 只表示流程记录齐全，operatorReported 固定为 true，valuesVerified 与 remoteChangedByDevKey 均为 false。

## 用本轮同步回执登记目标

手动轮换可以关联一次新建的[多目标同步](sync-run.md)。只有本人已在外部单独生成新值、保存到 1Password 专用测试条目并确认旧值仍然有效，才使用此流程。**只在隔离测试资源上用虚构值试验。** 真实 send 会写入 GitHub 仓库或立即影响 Worker 部署。命令不生成或撤销服务商密钥，不证明库中一定保存了新值。请准备独立的手工恢复方案。

先在源码目录做无账号测试。以下测试会使用临时目录、虚构服务和多个进程，不需要登录。

```sh
cargo test --locked --manifest-path devkey/Cargo.toml --bin devkey sync_run_rotation
```

### 准备

使用[分步同步的双目标示例](sync-run.md#先检查全部目标)，准备正式配置、helper 和原始 scope 数组。此处假定配置没有 rotation 项，整个示例用 --manual。若配置已明确指定 manual 且开始时未加 --manual，则 start-rotation 及所有 vault rotation 命令也都不加。两个编号分别来自轮换和同步，必须手工核对，不能混用。每行单独执行。

1. 在项目中运行 `"$helper" vault rotation dev KEY_NAME --manual start`。核对范围和目标，把本次 run 记为 rotation_id。
2. 在外部准备并独立验证新测试值，保留原有效值。完成后执行 `"$helper" vault rotation dev KEY_NAME --manual record "$rotation_id" saved`。
3. 确认轮换只登记了 saved，当前无同步任务，检查 syncLayout.supported 为 true，syncLayout.positions 为本字段需要提交的名称总数，范围为 1 到 8。仅有一个名称时使用[单目标数组](sync-run.md#单目标同步与历史)，保留开头的 `--single`，只发送位置 1，跳过示例中的位置 2。支持[同一 GitHub 仓库的多个别名](sync-run.md#同一仓库的多个别名)，以及[同一 Worker 的多个绑定](sync-run.md#同一-worker-的多个绑定)，每个名称单独占一个位置。遗漏位置、已有部分目标记录、Bitwarden 和原地轮换均不适用。supported 只说明配置结构符合要求，仍需核对权限、回执和实际进度。不要为了绕开检查修改配置。可继续用原有的人工登记流程。

### 分步执行

```bash
"$helper" vault sync-run start-rotation "$rotation_id" --manual "${scope[@]}"
```

核对输出中的 linkedRotation 与 rotation_id 相同，把新的 run 记为 sync_id。每次只发送 next 指定的位置，保留原参数及顺序。确认每个测试目标和影响后再操作。不要在此期间通过其他入口登记进度。开始时和每次写入前均会检查轮换记录。

```bash
"$helper" vault sync-run send "$sync_id" 1 "${scope[@]}"
"$helper" vault sync-run status "$sync_id"
"$helper" vault sync-run send "$sync_id" 2 "${scope[@]}"
"$helper" vault sync-run status "$sync_id"
```

仅在所有目标已完成且仍未归档时执行下一条命令。它会联网复查来源条目用户、版本、各目标当前元数据和本次回执。它不读取密码库字段值，不重复提交到远端。已完成的旧任务不能事后关联。

```bash
"$helper" vault sync-run record-rotation "$rotation_id" "$sync_id" "${scope[@]}"
"$helper" vault rotation dev KEY_NAME --manual
```

只有完整复查通过，才一次性更新本地轮换清单中的所有目标。同步按名称计数，轮换清单按仓库或 Worker 计数。例如同一仓库的两个别名与一个 Worker 共需三次单独提交，复查全部通过后只登记两个 target 步骤。成功时 rotationRecorded 为 true，再次查询轮换应显示 reviewedSync 为 sync_id、targetEvidence 为 reviewed-metadata、next 只有 tested。operatorReported 仍为 true，保存、测试和撤销均由本人登记。remoteChangedByDevKey 描述的是清单命令本身，先前的 send 可能已改变实际服务。**元数据回执不证明密钥值一致或实际功能可用。**

确认记录后可运行 `"$helper" vault sync-run archive "$sync_id"`。逐个验证真实功能和其他使用者，实际验证通过后再登记 tested。只有确认所有使用者都已切换，并在服务商端实际撤销旧值后才能登记 retired，最后按上表归档轮换。

### 中断处理

- 复查时若来源或目标变化、回执不全、轮换记录被替换、存在不确定请求，登记会停止。清单和同步日志分别保存。写盘出错或终端中断时，重新查询两个编号，先检查是否已经登记。不要直接重发。
- 如需取消，先核实实际远端状态，再按[分步同步的中断处理](sync-run.md#中断或结果不明)处置。未登记前归档同步任务会失去用它自动登记的机会。仍可核实后逐项人工登记。
- 关联同步记录用第 3 版格式，通过复查登记后的轮换记录用第 2 版。旧版程序会拒绝读取。两份文件都不含实际密钥或其摘要。校验和只能发现意外损坏，无法抵御同用户篡改或回滚。

## 失败与保留记录

- 保存新值失败时，暂停分发、先处理服务商及密钥库恢复。手动模式下保留仍可用的旧值。原地轮换后不能假定旧值有效。进度文件无密钥副本，不能用于找回密钥。
- 某个目标更新失败时，只处理失败目标。恢复后用实际清单登记，再测试所有使用者。真实操作已经成功但本地写入失败时，先回查状态，不要盲目重做外部操作。
- 配置、模式、目标字段、环境或目录标识不一致时拒绝沿用记录。不要为了通过检查而还原已不适用的配置。保留原记录，按实际情况独立核对所有目标。并发写入冲突时重新查询。归档重名时检查已有记录，勿直接覆盖。
- 本地记录权限为 0600，只包含版本、随机编号、可选的关联同步编号、范围摘要、步骤名和校验和。目录锁只协调使用同一协议的进程。校验和用于发现损坏，不能防止同一用户篡改或回滚。记录不构成审计凭证、访问许可或自动化部署条件。原始配置、备份与日志也应妥善保护。

## 复测

[测试程序](../checks/rotation.py)在临时目录验证 36 种目标范围、12 次完整离线记录、48 次不完整清单拒绝以及归档。直接与 [ShipKey 5f0f7d6 的 targetsForField](https://github.com/chekusu/shipkey/blob/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/src/commands/rotate.ts) 对照时，传入可信的 Bun 与已安装锁定依赖的隔离源码目录。可选命令会执行该目录的上游代码。两种方式均不需要真实密钥。

```sh
cargo test --locked --manifest-path devkey/Cargo.toml --test vault rotation_
cargo build --locked --manifest-path devkey/Cargo.toml --bin devkey
python3 -I checks/rotation.py "${CARGO_TARGET_DIR:-devkey/target}/debug/devkey"
```

```sh
python3 -I checks/rotation.py "${CARGO_TARGET_DIR:-devkey/target}/debug/devkey" /absolute/path/to/bun /absolute/path/to/shipkey
```
