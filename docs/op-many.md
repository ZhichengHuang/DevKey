# 一次审阅多个 1Password 条目

用 Mac 普通用户终端从一份私有环境文件更新同一项目、环境、账号和库中的 **2 至 8 个已有 API Credential 条目**。每条明确选择 1 至 8 个字段，合计最多 16 个。同一条目只提交一次，已完全匹配的条目跳过。每次写入独立生效，中途失败会保留已完成的更改。

**只在专用测试库和虚构数据上试用。** 当前验证使用模拟客户端。命令会读取各条目的全部内容，并把需要修改的条目整份交给官方客户端，包含其他分区的值。先确认读写整条记录的权限、历史恢复能力并停止其他写入者。客户端没有原子版本比较，复查无法彻底排除并发覆盖。不会改写本地文件、创建新条目、向部署目标发布或自动回滚。

## 准备和核实

先按[单条目要求](op-push.md#准备与范围)准备签名客户端、独立核对的 ID、正式 shipkey.json 映射和私有文件。仅限交互终端，不能通过 MCP、管道或 sudo 执行。选择、ID 和名称可见，确认语隐藏。不要录屏或分享私人终端。

示例中项目 demo 已有三个服务商，各有 demo-dev 分区。第一个服务商还有 demo-staging 分区。KEY_NAME、SECOND、THIRD 需要更新，EXTRA 需要新增。把下面的虚构值保存到测试目录新建的 .env.dev，权限设为 0600 并确认 Git 已忽略它。

```dotenv
KEY_NAME=SYNTHETIC_FIRST
EXTRA=SYNTHETIC_ADD
SECOND=SYNTHETIC_SECOND
THIRD=SYNTHETIC_THIRD
NOT_SENT=LOCAL_ONLY
```

使用 zsh 或 Bash。替换 ID 占位符，并按实际分区修改每一组的 --preserve 参数。每组只能声明该条目的其他现有分区。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
selection=(dev .env.dev ACCOUNT_ID VAULT_ID
  --item FIRST_ID update:KEY_NAME add:EXTRA --preserve staging
  --item SECOND_ID update:SECOND
  --item THIRD_ID update:THIRD)
"$helper" vault op-verify-many "${selection[@]}"
```

先看 READ ITEMS 提示中的每个条目、ID、版本、分区和字段。回车取消，输入显示的完整确认语才读取文件与条目。核实命令不写密钥库。第一次核实时若还有差异会返回非零退出码，按 items 的 position 对照数组中的条目顺序。报告只显示位置、字段数和状态，不含名称或值。

## 写入和中断

确认差异符合预期后再单独执行以下命令。

```sh
"$helper" vault op-push-many "${selection[@]}"
```

1. 核对 READ ITEMS 提示。若某条目全部选定值已一致，将跳过整条，包括此前成功的 add。其余条目必须满足全部动作条件，add 对应不存在的字段，update 对应存在且值不同的字段。同一条目混有无需更改和待更改的字段时，整批预检失败。核对原始记录后，另行选择确实要修改的字段。
2. 需要写入时核对行号、动作和将提交的条目数。输入 PUSH ITEMS 确认语后重新检查整批，各条提交前再次检查该条。每次提交后读取完整条目，核对版本恰好加一、所选值、其余字段及应保留的元数据。没有需要修改的条目时无需第二次确认。
3. 核对 verifiedSubmissions 和每个位置的状态。独立检查历史、其他分区与本地原件。NOT_SENT 不应被写入。complete 表示各位置在相应检查时一致，不保证其他客户端此后未修改。

| 状态 | 含义 |
| --- | --- |
| matches | 所选值均相同，跳过 |
| different | 只读检查发现缺少字段或值不同 |
| verified | 本次提交后已读回核实 |
| unconfirmed | 提交结果不明，必须先核实 |
| not-submitted | 未提交，可能是前面一条失败或检查发现变化 |

**中断、超时或回执丢失后不要直接重发。** 先在官方应用独立检查历史，等待同步。保留项目位置、账号、用户、配置、文件和原参数顺序。使用开头的 op-verify-many 命令核实。

- 例如第一条 verified、第二条 unconfirmed、第三条 not-submitted。待核实记录与单条目操作共用 [本机保护文件](op-push.md#中断后核实)，并绑定本次所有分组和顺序。记录存在时禁止重新提交。不要删除文件或改用单条目命令解除保护。
- 仅当待核实条目版本恰好加一、字段布局和 ID 相符、所选值与当前文件一致、整批复查稳定时，才清理本机记录。报告中的 recoveredPosition 为 2 表示第二条已核实。若第三条仍有差异，complete 为 false，退出码仍非零。确认前两条 matches、第三条 different 且符合预期，再主动运行原写入命令，只同意提交第三条。
- 没有记录时也可以比较当前值，recoveredPosition 为空。无法根据当前值证明历史写入者、当时的文件内容或其他字段的原值。出现版本未变、跳版、记录损坏或来源不明时停止，独立查阅历史与备份。

核实本次写入后，另可[一次核对多个条目的同步历史](ledger-status.md#一次核对多个-1password-条目)。短指纹相同不能证明远端部署值相同。

## 离线复测

在仓库根目录运行 `cargo test --locked --manifest-path devkey/Cargo.toml --bin devkey op_push_many`。三个 Rust 用例覆盖分组边界、整批预检、变化时停止和第三条续写。独立进程用例在隔离目录中检查参数、标准输入、保留分区和丢失回复后的核实。均不需要登录。

如需直接对照原版，按[上游样本复测说明](op-push.md#可复现测试)核实检出版本和依赖后运行 checks/shipkey-replace.py。原版 OnePasswordBackend.writeMany 与 Rust 进程测试使用同一个虚构接收程序，核对两条完整模板、预发布分区、提交顺序和标准输入管道。仅在 Rust 场景中模拟第二条提交后丢失回执。
