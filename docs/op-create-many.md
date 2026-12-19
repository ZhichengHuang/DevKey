# 从环境文件批量创建 1Password 条目

在 Mac 私人终端中，从同一项目的一份环境专用文件选择 1 至 16 个字段。按配置中的服务商分组，最多新建 8 个 API Credential 条目，每条最多 8 个隐藏字段。同一条目的字段可以间隔列出，命令按照条目首次出现的顺序逐条提交。

**只在独立测试库中用虚构数据试用。** 该功能用模拟客户端验证过，尚未在真实账号验收。每次创建会立即写入指定库，随后完整读取新条目两次。先停止其他写入者。无法阻止其他设备同时新建同名条目。前面成功的创建不会因后续中断而自动撤销。

## 准备文件和范围

请先按[准备说明](op-create.md#准备)核对签名客户端、已登录的个人账号、既有专用测试库和独立核实的 ID。用普通用户交互终端运行。禁止管道、重定向和 sudo，不提供 MCP 操作。遵循[私有文件与值格式](op-push.md#准备与范围)，要有正式的 shipkey.json、仅本人可读的普通环境文件和 Git 忽略规则。

示例中项目为 demo，Test Provider 配置 KEY_NAME 和 EXTRA，Beta 配置 SECOND。两个条目都不存在。把以下虚构内容保存到新建测试目录的 .env.dev，权限设为 0600，不要覆盖任何现有文件。

```dotenv
KEY_NAME=SYNTHETIC_KEY_NAME
SECOND=SYNTHETIC_SECOND
EXTRA=SYNTHETIC_EXTRA
NOT_SENT=SYNTHETIC_LOCAL
```

在 zsh 或 Bash 中替换 ID 占位符。数组只含字段名与操作范围，无需传递任何值。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
selection=(dev .env.dev ACCOUNT_ID VAULT_ID KEY_NAME SECOND EXTRA)
"$helper" vault op-create-many "${selection[@]}"
```

1. 操作先检查当前用户、账号、库、活动及归档清单。有同名条目就停止，大小写差异也会被拒绝。需要修改已有条目时，请独立核实 ID 和历史，使用[已有条目编辑流程](op-many.md)。
2. 在 READ FILE 提示核对文件、账号、库、分区、条目名和字段分组。确认才读取环境文件。确认语不回显，提示和命令行包含名称与 ID，请勿分享终端。可按回车取消。
3. 核对 CREATE ITEMS 提示里的条目数和来源行号。示例中第 1 和 3 行属于第一条，第 2 行属于第二条。NOT_SENT 不应出现。确认后会复查文件、配置和所有未提交的标题。仅通过标准输入提交整条模板。
4. 每条带有独立随机 devkey- 标签。检查新条目时，要求在活动和含归档的清单中均只有一个同名标题，核对身份、标签、初始版本 1、ID、分区、字段顺序与值。读回的完整内容必须稳定。输出只给出位置、字段数和状态。成功应看到 complete 为 true，verifiedCreations 为 2。另在官方应用核实名称、字段和内容。本地文件保持原样，仍需安全保管。

## 中断时不要重发

| 状态 | 后续处理 |
| --- | --- |
| verified | 该条已创建且读回一致，勿重复提交 |
| unconfirmed | 结果不明，保留原文件和记录，先独立检查官方应用中的历史 |
| not-submitted | 未尝试该条。先处理之前的不确定项，再看是否需要另行创建 |

每次提交前，DevKey 会独占创建权限为 0600 的 ~/.devkey-op-push.pending。创建记录只保存随机标签和核对操作范围及字段布局的摘要，不含值或值指纹。记录仍在时，DevKey 会阻止新的 1Password 创建和条目更新。不要手工删除记录。

等待同步并核对历史。若有尚未核实的批量创建，保持原项目目录、配置、账号、源文件和所有参数顺序不变，执行以下命令。

```sh
"$helper" vault op-verify-create "${selection[@]}"
```

- 核对提示中的待核实位置和 ID。确认后只读取当前文件与带原标签的对应新条目。核实成功才清除本机记录，返回 submitted 为 false 和 recoveredPosition。它只证明该位置当前符合预期，无法证明创建者、原文件当时的内容或整批完成。
- 若第一条成功，第二条回复丢失，第三条尚未提交，核实后只为第三条准备一条新命令。不要重发整个批次。存在同名条目时命令会停止，不会自动跳过或覆盖。
- 没有记录、记录损坏、条目缺失或发生变化时，停止并独立核查测试库历史和本地备份。此命令不能处理已有条目更新的待核实记录，原 op-push 和 op-push-many 分别用 op-verify-push 和 op-verify-many。

## 离线复测

在仓库根目录运行 `cargo test --locked --manifest-path devkey/Cargo.toml --bin devkey op_create_many`。模拟同名冲突、确认期间出现新条目、取消、字段变化、丢失回复和只读核实。按[上游对照说明](op-push.md#可复现测试)核实检出版本后运行 checks/shipkey-replace.py。ShipKey 及 DevKey 使用同一虚构接收程序，核对交错选择的三个字段形成两条模板的顺序、字段、值和标准输入管道。DevKey 另加入随机标签用于核实。
