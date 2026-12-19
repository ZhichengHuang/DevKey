# 一次核对整个项目的密钥名称

`devkey vault project-status ENV` 在项目根目录读取正式的 `shipkey.json`，把密钥库字段与所有 GitHub 仓库、Cloudflare Worker 的用处列在同一份报告里。它可以回答某个字段在库里放错了条目时，哪些目标名称会受到影响，也能找出目标清单里单独缺失的名称。

这是离线只读检查。命令只接收名称和范围信息，不调用密钥库、GitHub、Wrangler 或项目脚本，不读取环境文件，也不记录密钥指纹。**即便退出码为 0，值是否一致、清单是否完整、来源身份是否可信仍需单独核实。** 不要用这份结果授权部署、轮换或删除。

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

## 与 ShipKey 对照

在仓库根目录使用普通用户执行。第一条测试不依赖 Bun 或联网。第二条需要可信的 [ShipKey 原版](https://github.com/chekusu/shipkey/tree/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac) 检出、已安装的上游依赖和 Bun。运行前审查检出与依赖，测试会执行上游代码。

```sh
python3 -I checks/project-status.py "$helper"
python3 -I checks/project-status.py "$helper" /path/to/bun /path/to/shipkey
```

测试向原版 buildStatus 和 hasProblems 注入虚构的密钥库、目标清单与空同步记录。2 种后端、3 个环境各 12 组，每组含 2 个目标。54 组对是否需处理的判断一致，另 18 组 DevKey 会报告同一字段存在于多个条目、Worker 名称仅大小写不同或未取得目标清单。原版还可以结合实际读取和同步记录判定值发生变化。这里没有读取真实值，不报告 in_sync 或 stale，也不替代原版完整 status。
