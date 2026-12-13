# 在 Mac 上替换 1Password 专用条目的一个隐藏值

`vault op-replace` 更新一个已有 API Credential 条目。它会在确认后**读取整个指定条目**，再次确认后向同一个 ID 提交一次 JSON 模板，最后读回检查。只在专用测试库中试用，不能用于多人或多设备并发更新。没有在真实登录账号上验证，不要用生产凭据。

条目含多个字段或分区时，另见[按分区新增或更新一个字段](op-fields.md)。原 op-replace 不接受额外字段或分区。

如果只是要检查项目映射，用 [vault plan](vault.md)。如果目标还不存在，单独按[新建条目](op-create.md)操作。找不到条目或读写失败时不会自动新建、回滚或重试。

## 适用范围

- 只允许 Mac 普通用户在交互式终端运行。沿用[官方客户端、签名检查和登录要求](op-create.md#准备)。不接受 sudo、输入输出重定向、访问令牌或客户端路径参数。终端属性无法识别远控，避免共享会话、会话录制与不可信终端。
- 只操作当前正式 shipkey.json 映射的环境和字段。必须同时指定账号 ID、库 ID、条目 ID。三个 ID 各为 26 位字母或数字，区分大小写。它们和字段名可见于命令历史与进程参数。不要将任何密码或密钥放入参数。
- 要求活动清单及含归档清单中该标题均唯一，且条目 ID、类型、版本、账号、用户和库吻合。大小写不同的同名条目也会阻止提交。
- 只接收一个分区、一个自定义隐藏字段的 API Credential。分区和字段 ID 各为 13 或 26 位字母数字。可有空白的内建 notesPlain，保留标签与收藏标志。拒绝非空备注、额外分区或字段、URL、附件、通行密钥和未知属性。官方 CLI 提醒 JSON 模板可能覆盖通行密钥，勿选择此类条目。程序只能核对客户端返回的结构，无法发现被客户端省略的内容。
- 旧值和新值均限 1 至 512 字节可见 ASCII，不含空格，不能以 op:// 开头。两次新值须一致且与旧值不同。仅支持不超过 32 KiB 的条目和提交模板。
- 不经 MCP、手机、系统服务或云端中继审批。不会更新 .env、GitHub Actions、Cloudflare Workers 或服务商，也不会撤销旧凭据。要管理后续步骤可参考[轮换清单](rotation.md)。

## 用虚构数据验收

在专用的空测试库按[新建条目](op-create.md#先检查再单独决定是否写入)创建 Test Provider，确认只有 demo-dev 下的 KEY_NAME，其值为 SYNTHETIC_123。**先不要清理它**。在同一个终端和临时项目目录中继续，保留 helper、account、vault_id 三个变量。如果库中有其他人在操作，请停止。

1. 在官方客户端核对账号、库、条目及其 ID 和版本。也可使用已验证的官方程序查看测试库的名称清单。清单含私人元数据，请勿上传。不要运行会在终端显示完整条目的命令。

```sh
/usr/local/bin/op item list --account "$account" --vault "$vault_id" --format=json
```

2. 将 item_id 换为该测试条目的 id。先检查本地配置，再主动启动替换。下列命令不会把新值写入历史。

```sh
item_id='替换为测试条目的id'
"$helper" vault plan dev &&
  "$helper" vault op-replace dev KEY_NAME "$account" "$vault_id" "$item_id"
```

3. 第一处确认前只查询账号、库和条目清单。核对终端显示的所有 ID、条目标题、版本号、分区和字段。在提示处直接按回车应取消，不读取条目详情。确认要读取时按屏幕输入 REVIEW、条目 ID 末六位和版本号，以空格分隔。即使后续结构检查拒绝，客户端也已将整条记录交给本机 DevKey 处理。
4. 第二处确认前，DevKey 已重新查询并检查条目结构。按回车应取消写入。确认覆盖时输入 REPLACE、字段名、条目 ID 末六位和版本号，以空格分隔。两次输入新虚构值 SYNTHETIC_456。确认词与值均关闭终端回显。不要输入真实密钥、管理员密码或 1Password 主密码。
5. 成功报告只给出 replaced、valuesRead、valueVerified 和新 version。请在官方应用中独立核对新值、版本变化、条目 ID、分区和字段都正确。测试结束后仅清理确认属于本次测试的条目。

## 发生冲突或中断

- 提交前，DevKey 持有当前目录锁，复核项目配置、账号、条目版本和完整模板。内容有变立即停止。看到 Replacement stopped before submission 表示没有调用编辑操作，可能已经读取过条目。
- 编辑时，DevKey 通过标准输入传入只替换目标值的模板，丢弃官方 CLI 的输出和错误。读取和写入数据在内存中处理。对输入、原始响应、字段值和提交缓冲区做清零处理，不承诺能擦除系统、解析器和官方程序内部的副本。
- 官方 CLI 没有提供原子版本条件写入。其他写入者仍可能在最后检查与提交之间修改条目，事后检查不能消除覆盖风险。不要让其他人在此期间修改条目。
- 提交后要求 ID、账号、用户和库一致，版本恰好增加一，读回的值和其余支持的字段与提交模板一致。允许最后编辑者和更新时间变化。若返回 Replacement outcome uncertain、命令中断、失去网络或官方程序超时，**不要直接重试**。在官方应用中等待同步并核对历史，必要时由库管理员确认和恢复。若已确认写入，仍需自行完成下游分发与旧凭据撤销。

## 开发复测

在仓库根目录以普通用户运行。Rust 测试使用内存数据和独立的虚构客户端。终端测试以无效 ID 在客户端发现前结束。最后一项为可选的上游对照，需可信的 Bun 和准备好依赖的 ShipKey 5f0f7d6 源码。

```sh
cargo test --locked --manifest-path devkey/Cargo.toml --bin devkey replacement_
cargo test --locked --manifest-path devkey/Cargo.toml --test vault op_replace_
cargo build --locked --manifest-path devkey/Cargo.toml --bin devkey
python3 -I checks/op-terminal.py "${CARGO_TARGET_DIR:-devkey/target}/debug/devkey"
python3 -I checks/shipkey-replace.py /path/to/bun /path/to/shipkey
```

[上游对照](../checks/shipkey-replace.py)使用一份虚构的 7 版条目，原版 mergeConcealedFields 和 Rust 输出都交给[同一个测试接收程序](../devkey/src/scan/project/vault/op/replace/fixture.py)核对。它只接受保留条目、分区和字段 ID、标签、收藏及空备注的目标替换。回读使用模拟的 8 版条目。以上均不能证明真实 1Password 的返回格式或账号写权限。
