# 1Password 和 Bitwarden 字段映射

DevKey 可以从已审查的 ShipKey 配置为每个环境生成一份 1Password 引用文件或 Bitwarden 字段清单，随后核对它有没有变化。只有普通用户终端可以使用这些命令。它们不通过 MCP、iPhone 或 root 服务运行，不读取密钥值，也不执行项目指定的程序。无需管理员密码。

本文中的映射命令只做本地检查。独立的 [bw-list](bw-list.md) 可在终端直接核对 Bitwarden 个人测试文件夹，官方客户端会返回该文件夹的全部条目和字段值，报告仅输出统计和位置。[bw-create 与 bw-recover](bw-create.md)用于在 Mac 上首次新建测试笔记和核实中断结果。另有十一条 Mac 交互式命令会访问官方 1Password CLI。[op-list](vault-review.md#在-mac-上核对-1password-项目条目) 只核对项目配置标题和类型。op-check 检查目标，[op-create](op-create.md) 在确认后可向测试库新增一个带隐藏字段的条目。[op-replace](op-replace.md) 在两次确认后可替换指定单字段条目的值，需读取整个指定条目。[op-add-field 和 op-update-field](op-fields.md)可对多字段条目执行一次新增或更新，需明确列出要保留的其他分区。[op-reference 和 op-undo-reference](reference.md)读取整个指定条目，在核对后交换本地文件与私有恢复目录内的文件。[sync-github](github-sync.md) 可将一个测试字段同步到个人私有 GitHub 仓库。[sync-worker](worker-sync.md) 可更新现有 Worker 的一个绑定，可能立即影响部署。请先阅读限制和结果不明时的处理方法。[sync-run](sync-run.md) 可为同一字段分步提交多个目标，每个目标单独确认。

需要在多份环境文件中选择有效来源时，先用 [push-plan 检查覆盖和冲突](push.md)，再用 push-stage 生成独立的引用或字段清单。

仅需部分字段时，可[按空白模板选择字段](vault-review.md#按模板选择字段)。也可[逐行核对本地引用](vault-review.md#逐行核对本地引用)或[读取已有的 ShipKey 清单](vault-review.md#核对已有的-shipkey-清单)。

## 先试用虚构项目

使用包含 vault 命令的 DevKey 辅助程序。这里的 demo 是虚构项目，整个例子不需要账号，不联系任何服务。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
(
  set -eu
  umask 077
  cd "$(mktemp -d)"
  printf '%s\n' '{"project":"demo","vault":"Demo Vault","providers":{"Example (Test)":{"fields":["DEMO_TOKEN"]}}}' >shipkey.json
  "$helper" vault plan dev
  "$helper" vault refs dev
  "$helper" vault check dev
)
```

最后一行的 checked 应为 true，fields 和 items 都为 1。vaultAccessed 为 false，只确认当前文件与配置一致。把示例 JSON 增加 `"backend":"bitwarden"` 后，在另一个临时目录重复即可测试第二种格式。

## 正式项目操作

1. 检查当前目录下的 shipkey.json。只有提交给自己审查的正式配置才会生效。[扫描草稿](scan.md#生成配置草稿)不会被自动启用。请剔除无关的普通变量，不要将密钥值写入配置。若配置中误含明文，命令读取 JSON 时仍会接触这些内容。
2. 检查项目自己的 .gitignore 是否包含下列模式。元数据可能暴露服务商、字段名、项目名和密钥库结构。不要将文件发送给聊天机器人或上传到公开仓库。

```gitignore
shipkey.draft.json
.devkey-*.refs
.devkey-*.fields.json
```

3. 先用 `vault plan dev` 检查后端和数量。明确选择环境，命令不会默认使用 prod。再用 `vault refs dev` 创建文件，用 `vault check dev` 比较文件内容与权限。返回非零时停止使用旧文件，核对项目、环境与字段变更。需要重新生成时，先把旧文件移到安全位置保存。DevKey 不覆盖目标，不清理旧版本。回退时要恢复对应版本的配置和文件，再次核对。
4. 选择下面对应的后端。凭据登录、解锁、MFA 和账号选择都由官方客户端完成。受信任的命令才可使用已审查的引用。运行前自行核对所有变量名对程序行为的影响，尤其是可以改变程序搜索路径、动态加载和调试行为的变量。

| 后端 | dev 环境的输出 | 示例中 DEMO_TOKEN 对应的位置 |
| --- | --- | --- |
| 1password，省略 backend 时的默认值 | .devkey-dev.refs | `op://Demo Vault/Example Test/demo-dev/DEMO_TOKEN` |
| bitwarden | .devkey-dev.fields.json | 文件夹 Demo Vault 内的 Example (Test) 条目中，名为 `demo-dev.DEMO_TOKEN` 的自定义字段 |

1Password 按上游规则删除服务商名中的圆括号、方括号和花括号并合并空白。输出是带双引号的 dotenv 引用，供官方 CLI 的 `op run --env-file` 使用。不要在 shell 中 source 文件。只有交给官方客户端时才会解析引用，启动的子进程有机会接触实际值。Bitwarden 保留条目名，输出 JSON 清单用于逐项核对，不生成伪造的内联地址，也不能直接当作 dotenv 使用。

## 检查官方 CLI 报告的状态

在自己的终端使用可信安装的官方 CLI，只运行与项目后端匹配的一条管道。请勿传递密码、会话令牌、条目内容或整个密码库导出。不要启用记录管道内容的工具。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
set -o pipefail
op whoami --format=json | "$helper" vault status
```

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
set -o pipefail
bw status | "$helper" vault status
```

只显示后端与 CLI 报告的状态。1Password 接受含非空 account_uuid、user_uuid 和 url 的成功响应。Bitwarden 的 unlocked 返回零，locked 和 unauthenticated 返回非零。空输入、重复 JSON 键、格式不兼容、后端不匹配或超过 16 KiB 均失败。DevKey 不输出账号、邮箱或网址。上游命令自己的标准错误可能包含账号信息，请勿转发。

这条管道无法证明输入来自可信进程。结果仅供本机诊断，不能作为权限判断。verifiedFields 始终为 false。未验证实际字段是否存在、客户端是否有权读取、账号是否匹配指定密钥库或远程目标是否已同步。

可用 [vault project-status](project-status.md) 一次核对整个项目的来源和目标名称。若配置含 GitHub 或 Workers 目标，可继续[核对目标名称与缺项](destinations.md)。

要确认某个字段变更会影响哪些目标，可先查看[轮换范围和进度记录](rotation.md)。

## 兼容范围与复测

- 当前目录须由本人拥有且不可由组或其他用户写入。配置须为本人所有、单链接、不可由组或其他用户写入的普通文件。输出采用 0600 权限，内容和输入均限 128 KiB。文件检查不验证 ACL。
- 项目标识 1 到 128 字节，限英文字母、数字、点、中划线和下划线。Bitwarden 项目名不允许点，避免首个点被上游识别为字段分隔符。环境名限 1 到 32 个小写英文字母、数字和下划线。密钥库和条目名额外允许内部空格，Bitwarden 条目还允许上述三类括号。字段名限 1 到 256 个英文字母、数字、下划线，不能以数字开头。最多 1024 项。不接受空字段列表、仅大小写有区别的字段名和整理后重名的条目。
- [上游两个后端](https://github.com/chekusu/shipkey/tree/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/packages/core/src/backends)的 buildInlineRef、buildFieldName 和 parseFieldName 已用同一批虚构字段对照。[基准数据](../checks/fixtures/vault.tsv)包含 50 个内置服务商、General 和一个带括号的自定义名称。[复测程序](../checks/vault.py)按 dev、test_2、prod 三个环境分别核对两种后端的 312 个映射。无真实凭据。
- 隔离环境下使用 Linux 版 1Password CLI 2.43.0 和 Bitwarden CLI 2026.11.2 检查了未登录时的拒绝行为。登录成功的响应只使用虚构样本。真实密钥读写、同步、轮换和 macOS 已登录账号联调尚未验收。

在仓库根目录运行以下命令复测。

```sh
cargo test --manifest-path devkey/Cargo.toml --locked --test vault
cargo build --manifest-path devkey/Cargo.toml --locked --bin devkey
python3 -I checks/vault.py "${CARGO_TARGET_DIR:-devkey/target}/debug/devkey"
```
