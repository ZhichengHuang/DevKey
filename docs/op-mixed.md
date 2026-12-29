# 从一份环境文件新建和更新 1Password 条目

适用于同一项目、同一环境、同一账号和库中的 2 至 8 个 API Credential 条目。每条选 1 至 8 个字段，合计最多 16 个。至少有一个新条目和一个已有条目。只需新建时用[批量新建](op-create-many.md)，只需更新时用[跨条目写入](op-many.md)。

**每项提交独立生效。** 当前版本仅在模拟客户端上验证。请先在专用测试库用虚构数据演练。核实自己有权读取并写入整个条目，包括未选字段和其他分区。确认历史可恢复，暂停其他写入者。1Password 客户端没有原子版本比较，提交前的复查无法完全避免并发覆盖。不会改写本地文件、发布到部署目标或自动回滚。

## 准备和演练

按[准备与范围](op-push.md#准备与范围)核实签名客户端、已登录的用户、库、项目配置和文件保护。使用 Mac 普通用户的交互终端，不能通过 MCP、管道或 sudo 操作。提示会显示名称、文件、行号和 ID，请保护终端和历史记录。确认语输入时隐藏。

以项目 demo 为例。shipkey.json 已将 KEY_NAME 和 EXTRA 分配给 Test Provider，将 SECOND 分配给 Beta。Test Provider 尚不存在，含归档清单也无同名项。已有 Beta 条目含 demo-dev 和 demo-staging 两个分区，demo-dev 的 SECOND 需要更新。

在测试目录新建 .env.dev，确认权限为 0600 且已被 Git 忽略。示例内容如下。

```dotenv
KEY_NAME=SYNTHETIC_KEY_NAME
SECOND=SYNTHETIC_SECOND
EXTRA=SYNTHETIC_EXTRA
NOT_SENT=LOCAL_ONLY
```

使用 zsh 或 Bash。请在官方应用中独立核实并替换三个 ID 占位符。每个 ID 为 26 位字母或数字。先分别在两处提示按回车取消，检查库和文件保持不变。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
selection=(dev .env.dev ACCOUNT_ID VAULT_ID
  --create KEY_NAME EXTRA
  --item BETA_ITEM_ID update:SECOND --preserve staging)
"$helper" vault op-push-mixed "${selection[@]}"
```

- `--create` 后列出同一个新条目的全部选定字段。标题由项目映射决定。活动或归档清单中出现同名项时停止，大小写差异也会阻止新建。
- `--item` 后接已有条目的完整 ID。对不存在的字段使用 `add:字段名`，对已有且不同的值使用 `update:字段名`。有其他分区时用 `--preserve` 列出所有其他环境。已全部匹配的条目跳过。同一条目中部分已匹配、部分待修改时，重新选择确实需要修改的字段。
- 两种分组可交错。只按分组出现顺序逐条提交。不能重复条目或字段。示例先创建 Test Provider，再更新 Beta，保留 demo-staging。NOT_SENT 不应出现。

## 两次确认和状态

1. 核对 READ MIXED 提示中的账号、库、来源、目标分区、每个条目的动作和字段。确认后才读取环境文件和已有条目的完整内容。
2. 核对 PUSH MIXED 提示中的行号、跳过项、待新建数和待编辑数。确认后复查整批，再在各自提交前复查。通过标准输入传入整条模板。每次提交前写入本地中断记录，回读核实后清理。
3. 检查 JSON 报告。position 从 1 开始，与参数中的分组顺序一致。operation 为 create 或 edit。complete 为 true 表示所有项都已核实或原本匹配。报告不含名称、ID 和字段值。请再用官方应用核实实际内容。

| state | 含义 |
| --- | --- |
| verified | 已提交且回读通过 |
| matches | 预检时已有条目的选定字段均已匹配，未安排写入 |
| changed | 提交前复查失败，当前项和后续项均未提交 |
| unconfirmed | 无法确认本次写入是否生效，停止后续提交 |
| not-submitted | 未提交 |

## 中断后只核实一项

停下所有写入，不要重发整批。保留原项目目录、配置、环境文件和参数。如果存在 `~/.devkey-op-push.pending`，用同一用户和原参数核实本次结果不明的那一条。

```sh
"$helper" vault op-verify-mixed "${selection[@]}"
```

核实提示中的位置、动作、ID 和版本，只在与原请求一致时确认。此命令只读取指定条目，不提交或继续处理后续项。没有对应记录时会拒绝操作。

- 新建项要求原随机标签、初始版本、唯一标题、分区和字段布局匹配。编辑项要求原 ID、版本恰好增加一、布局与预期相同。两者都要求选定值与当前来源一致、两次完整读取相同。
- 核实成功才清理记录，并返回 recoveredPosition 和 submitted 为 false。它不能证明其他条目也已完成，也不能证明当时的文件内容或其他字段的原值。失败时保留记录，按[中断核实说明](op-push.md#中断后核实)独立检查历史和备份。
- 如果没有记录，仍要核对每一项实际状态。对确认未提交的部分重新选择相应命令和参数。此前已成功新建的条目不能再放进 `--create`。

## 复现验证

在仓库根目录执行 `cargo test --locked --manifest-path devkey/Cargo.toml --bin devkey mixed`。按[上游对照说明](op-push.md#可复现测试)运行 checks/shipkey-replace.py。固定版本的 ShipKey writeMany 与 Rust 客户端使用同一模拟接收程序，检查两种提交顺序、完整模板、未选分区和标准输入。另在 Rust 测试中模拟两种回执丢失、取消、重名、配置和来源变化。真实库的登录、写入、客户端版本兼容性和中断恢复仍需在独立测试账号验收。
