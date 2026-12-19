# 从环境文件批量写入一个 1Password 条目

Mac 用户可从一份环境专用文件中选择 2 至 8 个字段，向一个已有 API Credential 条目提交一次完整模板。命令保留本地文件，不会改写引用、创建新条目、发布到部署目标或轮换服务商密钥。涉及多个条目时用[跨条目审阅和写入](op-many.md)。只有一个字段时用[单字段编辑](op-fields.md)。

**本功能会读取和重新提交整个条目，包括其他分区的值。** 目前只用虚构客户端和虚构数据验证过。请使用能独立恢复历史的专用测试库，确认你有权读写整个条目，先停止其他写入者。客户端不提供原子版本比较，提交前复查仍不能排除并发覆盖。如果此前一次提交结果不明，请直接看[中断后核实](#中断后核实)。

## 准备与范围

1. 按[准备说明](op-create.md#准备)核实可信 helper、已登录的官方签名客户端、个人账号和专用测试库。在 1Password 应用中独立核实账号、库与条目的三个 ID，均为 26 位字母或数字。请用项目根目录下的普通用户交互终端。不能使用 sudo、管道、重定向或 MCP。确认语关闭回显，命令和提示仍包含名称及 ID。
2. 核对正式 shipkey.json。所有所选字段都要映射到同一条目和环境。条目中的其他隐藏字段也要在同一服务商配置中声明。遵守[条目格式与上限](op-fields.md#核对修改范围)，最多 8 个分区和 32 个隐藏字段，完整模板不超过 32 KiB。只允许空的内建备注，不支持附件、通行密钥或无法保留的结构。
3. 选择当前目录中属于该环境的私有文件，例如 dev 用 .env.dev 或 .dev.vars.development.local。只接受本人所有的普通文件，权限为 0400 或 0600，最大 128 KiB，不接受链接、模板或共享 .env。文件中任何名称重复或仅大小写不同都会被拒绝。所选值限 1 至 512 字节 ASCII 字母、数字及 `_./:+~=-`，允许简单引号。禁止 op:// 引用，不执行展开、替换或脚本。
4. 明确列出每个字段的动作。`update:FIELD` 要求已有该字段且值确实改变，`add:FIELD` 要求该分区无同名字段。全部为新增时可创建缺少的目标分区。其他现有分区必须用 --preserve 逐一列出，不包含本次目标。完整读取后才能核实实际分区。

## 用虚构值试一次

示例假设项目为 demo，已有 Test Provider 条目和 demo-dev 分区。KEY_NAME 已存在且不是下方新值，EXTRA 不存在。两者都已配置，且没有其他分区。在隔离的测试目录中用新文件准备以下内容，不要覆盖原文件。

```dotenv
KEY_NAME=SYNTHETIC_NEW_42
EXTRA=SYNTHETIC_EXTRA
NOT_SENT=LOCAL_ONLY
```

将内容保存到 .env.dev。确认文件权限和忽略规则，替换 ID 占位符。以下示例使用 zsh 或 Bash 数组，便于中断时原样复用参数。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
selection=(dev .env.dev ACCOUNT_ID VAULT_ID ITEM_ID update:KEY_NAME add:EXTRA)
"$helper" vault op-push "${selection[@]}"
```

- 若另有 demo-staging 分区，在数组末尾加入 `--preserve staging`。先尝试在两处提示回车取消，确认条目与文件未变。元数据检查包括当前用户、库、活动和归档清单。同名冲突会终止操作。
- 核对第一处提示的文件、条目、版本、分区和字段。输入显示的 READ 确认语才会读取源文件和条目内容。第二处显示行号、ADD 或 UPDATE 与字段名。确认全都正确才输入 PUSH 确认语。操作会重新读取配置、文件与条目，核对一致后用标准输入向客户端提交一次完整模板。
- 成功时 submitted、otherContentsVerified 为 true，selectedFieldsVerified 为 2，version 为原版号加一。它核对所有字段、分区和需保留的元数据，允许更新时间、最后编辑人及新增字段的正确引用变化。独立检查两个目标字段和其他分区。NOT_SENT 不应新增到条目，原文件仍含明文，请继续保护。
- 报告不含原值、短指纹、令牌、完整模板或客户端原始输出。不要录屏或分享私人终端。命令不会让手机或 Codex 读取密钥库内容。

## 中断后核实

若显示 1Password batch not confirmed 或不确定写入结果，**不要重发 op-push**。在官方应用中检查活动记录，确认同步完成，保持项目位置、配置、源文件、账号、条目和参数原样。只用同一次的 selection 核实。

```sh
"$helper" vault op-verify-push "${selection[@]}"
```

- 提交前，程序在用户主目录独占创建 `~/.devkey-op-push.pending`，权限为 0600，保存原版本和用于核对项目、选择范围、身份及字段布局的摘要。这里不保存密钥或密钥值指纹。该文件存在期间，本用户的 DevKey 1Password 创建、批量写入、单字段替换、追加和更新均会停止。外部应用仍可更改条目。
- 核实命令不提交任何内容。它要求版本恰好加一、参数及顺序相同、字段 ID 和布局匹配、选定字段与当前源文件一致、两次完整读取相同。核实成功才清理本地记录，并报告 submitted 为 false、recovered 为 true、otherContentsVerified 为 false。
- 中断后无法凭收据证明未选字段的原值、文件当时的值或由谁完成写入。核实失败、版本未变、记录不完整或未找到时，保留现有记录，停止写入，独立核查条目历史和本地备份。不要自动删除文件、回滚或用新请求绕过。

## 可复现测试

从仓库根目录运行以下测试，使用模拟客户端，无需登录。第二条命令使用与原版相同的虚构输入，分别检查 52 个服务商名称在三个环境下的合并结果。它会执行指定检出中的上游代码，请先核实 [ShipKey 5f0f7d6](https://github.com/chekusu/shipkey/blob/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/packages/core/src/backends/onepassword.ts) 及依赖。

```sh
cargo test --locked --manifest-path devkey/Cargo.toml --bin devkey op_push
python3 -I checks/shipkey-replace.py /absolute/path/to/bun /absolute/path/to/shipkey
```

156 组结果以相同的字段顺序、分区、类型、值和元数据为准。新增字段的随机 ID 分别验证格式和唯一性。独立的进程测试还覆盖保留 staging 分区和回复丢失后只读核实。未测试真实账号写入。
