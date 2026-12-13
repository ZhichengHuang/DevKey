# 记录一次密钥轮换

当同一个字段以不同名称用于 GitHub Actions 和 Cloudflare Workers 时，可以先检查受影响的目标，再逐一核对名称并记录进度。中断后从同一项目重新查询。**实际生成、保管、分发、测试和撤销密钥由操作人完成。** DevKey 不访问密钥库或服务商，不创建恢复密钥文件，也不替换现有凭据。请勿把任何密钥值放入参数、项目配置、名称清单或日志。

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

## 失败与保留记录

- 保存新值失败时，暂停分发、先处理服务商及密钥库恢复。手动模式下保留仍可用的旧值。原地轮换后不能假定旧值有效。进度文件无密钥副本，不能用于找回密钥。
- 某个目标更新失败时，只处理失败目标。恢复后用实际清单登记，再测试所有使用者。真实操作已经成功但本地写入失败时，先回查状态，不要盲目重做外部操作。
- 配置、模式、目标字段、环境或目录标识不一致时拒绝沿用记录。不要为了通过检查而还原已不适用的配置。保留原记录，按实际情况独立核对所有目标。并发写入冲突时重新查询。归档重名时检查已有记录，勿直接覆盖。
- 本地记录权限为 0600，只包含版本、随机编号、范围摘要、步骤名和校验和。目录锁只协调使用同一协议的进程。校验和用于发现损坏，不能防止同一用户篡改或回滚。记录不构成审计凭证、访问许可或自动化部署条件。原始配置、备份与日志也应妥善保护。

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
