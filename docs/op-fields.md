# 在已有 1Password 条目中新增或更新字段

一个服务商在同一项目里可能有多个字段，同一字段也可能分别存在于开发和预发布分区。DevKey 可以在已有的 API Credential 条目中一次修改一个隐藏字段。默认只接受目标分区，其他分区需用 `--preserve` 逐一明确列出。

从私有环境文件一次写入多个字段时使用 [op-push](op-push.md)。有待核实记录时，按原命令选择[单条目核实](op-push.md#中断后核实)或[跨条目核实](op-many.md#写入和中断)。

**这两条命令都会读取并重新提交整个条目，包括其他分区的值。** 只在获准读取和写入整个条目的专用测试库中使用，先用虚构值验证。尚未使用已登录的真实账号验收。不要用于生产凭据、多人同时编辑的条目或包含附件、通行密钥等额外数据的记录。

| 目的 | 命令 | 拒绝条件 |
| --- | --- | --- |
| 为已有条目增加一个隐藏字段 | `vault op-add-field` | 目标分区已有该字段。若整个目标分区不存在，允许同时新增该分区，其他分区都要明确指定 |
| 更新已有隐藏字段 | `vault op-update-field` | 找不到目标分区或字段，或新值与旧值相同 |
| 只允许单分区、单隐藏字段替换 | [vault op-replace](op-replace.md) | 有其他分区或额外字段 |
| 创建第一条记录 | [vault op-create](op-create.md) | 同名条目已存在，包括归档条目 |

## 核对修改范围

- 仅限 Mac 本地普通用户交互终端，使用[已核验的官方客户端和测试账号](op-create.md#准备)。账号、库和条目三个 ID 均须指定，各为 26 位字母或数字，区分大小写。环境、字段、ID 和路径可能出现在终端历史中，不要把密钥或密码放入命令。不能通过 MCP、sudo、输入输出重定向或管道调用。
- 使用当前目录已审查的 shipkey.json。选择的项目和环境决定分区名称，例如 demo-dev。服务商和条目标题使用[字段映射规则](vault.md#兼容范围与复测)。条目中的所有隐藏字段都要列在该服务商的 fields 中，包含仅在其他环境中使用的字段。
- 一次最多接受 8 个分区、32 个隐藏字段，另可有空白的内建备注。只支持同项目分区。每个已有分区至少有一个隐藏字段。每个字段只属于一个分区，分区标签与 ID 必须和字段携带的信息一致。分区 ID、字段 ID 不能重复。不同分区可有同名字段。
- 如果还有 staging 和 qa 两个分区，在条目 ID 之后加 `--preserve staging qa`。只写环境名，不能列目标环境，不能写重复、多余或不存在的环境。程序会在读取整个条目之后检查实际范围。即使遗漏环境导致终止，条目内容也可能已经进入本机内存。
- 限制为 32 KiB 以内的已知 JSON 格式。拒绝未知属性、重复键、显式 null、非空备注、其他字段类型和不符合本地配置的名称。客户端可能省略数据，程序无法核对未返回的内容。所有隐藏值及新值都必须是 1 至 512 字节可见 ASCII，不含空格，不能以 op:// 开头。
- 编辑只向指定条目提交一次完整 JSON 模板。新值通过关闭回显的本地终端输入两次，模板通过标准输入传给客户端。程序不会把字段值、完整模板或客户端原始输出写入报告。终端提示会显示私有名称与 ID，请避免共享屏幕、录屏或不可信会话。操作不更新 .env、GitHub、Cloudflare 或服务商，不会撤销旧值。

## 在专用测试库验收

先按[新建示例](op-create.md#先检查再单独决定是否写入)准备临时项目、测试库和 Test Provider 条目。确认配置列出了 KEY_NAME 和 NOT_SELECTED，条目当前只有 demo-dev 分区及 KEY_NAME 隐藏字段。通过官方应用独立核实 ID，保留已核对的 helper、account 和 vault_id。先停止其他写入者，并确认可以从历史恢复。

**初次试验建议先在每一处提示留空取消。** 第一处确认前仅查询账号、库及活动和归档清单。核对分区、条目 ID、版本和操作意图后输入屏幕提示的 REVIEW 确认语，允许读取整个条目。第二次核对字段数和分区数，确认写入才输入对应的 ADD 或 UPDATE 确认语。所有确认均会关闭回显。

### 给已有分区加一个字段

```sh
item_id='替换为专用测试条目的ID'
"$helper" vault plan dev &&
  "$helper" vault op-add-field dev NOT_SELECTED "${account:?}" "${vault_id:?}" "${item_id:?}"
```

按提示两次输入虚构值 SYNTHETIC_SECOND_1。成功时 added 为 true，preservedFields 为 1。独立核对 KEY_NAME 未变。重复执行新增应在写入前停止。

### 增加预发布分区

在确认上述操作成功后，再使用相同条目，明确保留 dev 分区。在这里测试另一个分区中同名的 KEY_NAME。若测试库中已存在 staging，请停止并重新评估当前状态。

```sh
"$helper" vault op-add-field staging KEY_NAME "${account:?}" "${vault_id:?}" "${item_id:?}" --preserve dev
```

两次输入虚构值 SYNTHETIC_STAGE_1。确认新分区为 demo-staging，preservedFields 为 2。此后对 demo-dev 的操作需要指定保留 staging。

### 只替换开发分区中的字段

```sh
"$helper" vault op-update-field dev KEY_NAME "${account:?}" "${vault_id:?}" "${item_id:?}" --preserve staging
```

两次输入虚构值 SYNTHETIC_DEV_2。成功时 updated 和 valueVerified 为 true，preservedFields 为 2。回到官方应用核对开发分区的 NOT_SELECTED 和预发布分区的 KEY_NAME 都未变化。确认测试结束后，只清理属于本次测试的记录。

## 中断和不确定结果

提交前会锁定当前目录，检查项目配置、账号、用户、库、活动和归档清单、条目版本，以及两次完整读取是否一致。目录锁不能协调其他设备或外部写入者。官方客户端没有原子条件更新接口，最后检查之后仍可能发生并发覆盖。

提交后要求版本恰好加一，回读结果与提交一致。允许更新时间、最后编辑者变化，以及新字段增加指向当前目标的规范引用。已存在的 ID、值、引用、顺序、标签、收藏和其他支持的元数据均须保持一致。回读变化、超时、断网或命令中断后，**不要自动重试**。在官方客户端等待同步，核对历史和全部分区。出现 outcome uncertain 时可能已经写入。即使服务端仅重新排列字段，也需人工核实。

只有一个分区且含 2 至 8 个隐藏字段的专用条目，可以[一次迁移同一文件中的全部对应赋值并撤销](reference.md)。多个分区或只选择部分字段会被拒绝。若计划撤销旧迁移，先恢复原文件并核实，再单独评估是否需要扩展条目。更改条目版本会使旧的撤销记录失效。

## 开发验证

Rust [子进程测试](../devkey/src/scan/project/vault/op/client.rs)和[上游对照](../checks/shipkey-replace.py)共用一个[虚构接收程序](../devkey/src/scan/project/vault/op/replace/fields_fixture.py)。更新字段、增加字段和增加分区时，分别检查完整模板、保留分区内的同名字段、其他字段、ID、标签和收藏。另验证提交前其他字段变化、提交后字段值或 ID 改动和回复丢失。CLI 测试用无效标识或重定向，不接触真实账号。

```sh
cargo test --manifest-path devkey/Cargo.toml --locked --bin devkey multiple_fields_
cargo test --manifest-path devkey/Cargo.toml --locked --test vault multi_field_item
cargo build --manifest-path devkey/Cargo.toml --locked --bin devkey
python3 -I checks/op-terminal.py "${CARGO_TARGET_DIR:-devkey/target}/debug/devkey"
```

仅在独立核对固定版本的 ShipKey 源码和所需依赖后，使用可信 Bun 运行上游对照。

```sh
python3 -I checks/shipkey-replace.py /path/to/bun /path/to/trusted/shipkey
```
