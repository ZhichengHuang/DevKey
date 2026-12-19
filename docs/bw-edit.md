# 在 Mac 上修改 Bitwarden 安全笔记中的一个字段

在专用个人文件夹中，`bw-add-field` 只追加不存在的隐藏字段，`bw-update-field` 只替换已有隐藏字段。两者都需要普通用户在 Mac 终端单独授权。无法通过 Codex、iPhone 或系统服务触发写入。需要从一个环境文件批量提交多个字段，请参阅[批量写入](bw-push.md)。首次创建请看[新建笔记](bw-create.md)。

**目前仅用虚构客户端验证。** 官方 CLI 会返回文件夹中其他条目的值，并且修改一个字段需要重新提交整个条目。请使用隔离测试账号和无实际用途的值。不要把秘密、终端录屏、会话或真实清单发给助手。请先在官方客户端同步，暂停其他设备和程序的并发编辑。程序使用 CLI 当前可见的数据，不能保证本地缓存与服务器同步，也不能保证最终读取与写入之间无人修改。

## 先离线复测

在匹配版本的源码根目录运行。第一个脚本仅在 Mac 上使用临时 HOME、虚构 bw 和私有终端。它同时验证首次创建、追加、替换、读回、内容变化和中断核对。第二个命令也适用于依赖已备齐的 Linux 开发环境。

```sh
python3 -I checks/bw-create.py /absolute/path/DevKey.app/Contents/Helpers/devkey
cargo test --locked --offline --manifest-path devkey/Cargo.toml --bin devkey bw::edit
```

另可用已准备好依赖的[上游源码](https://github.com/chekusu/shipkey/tree/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac)运行 `python3 -I checks/shipkey-bw-edit.py /absolute/path/bun /absolute/path/shipkey`。它分别将上游 write 和 Rust 写入请求与相同的预期笔记结构对照，共 52 个条目、三个环境、两种变更。测试涵盖正文、字段类型和值、顺序、收藏及版本元数据，不测试真实服务器。

## 一次修改

1. 按[准备步骤](bw-list.md#准备)核对 CLI 摘要、账号、服务器、测试文件夹和项目配置。在官方应用中核实已有个人安全笔记的 UUID、标题、正文和其他字段。示例沿用该指南的配置。若 dev 环境已有 DEMO_TEST，可先在 test 环境新增，再替换 test 中的值。将下方大写占位符换成本人核实的 UUID 和摘要。
2. 根据需要只运行其中一条命令。没有该条目时请停止，以下命令不会创建笔记或文件夹。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
"$helper" vault bw-add-field test DEMO_TEST USER_UUID FOLDER_UUID ITEM_UUID BW_SHA256
```

```sh
"$helper" vault bw-update-field test DEMO_TEST USER_UUID FOLDER_UUID ITEM_UUID BW_SHA256
```

3. 核对账号、文件夹、条目 UUID 和字段全名后，输入 READ 短语允许读取。检查保留字段清单，输入 ADD 或 UPDATE 短语确认，随后隐藏输入新值两次。新值限 1 至 512 字节的可打印 ASCII，不含空格，不接受 op:// 引用。相同的值不会重复写入。
4. 提交前复读账号、目录和整条支持的笔记。确认内容和版本未变后，经标准输入将 Base64 编码的笔记交给 `bw edit item` 一次。Base64 不提供保密性。值不进入命令参数、报告或待核实记录。历史记录由官方客户端管理，不随请求提交，也不纳入比对。
5. 返回 submitted、targetValueVerified、otherContentsVerified 均为 true 时，当前客户端已读回新版本，目标值、保留字段、正文及支持的元数据符合预期。仍请独立同步，在官方应用中核实服务器结果，测试后锁定账号并清理专用终端会话。

仅接受活动的个人安全笔记。已有 1 至 32 个非空隐藏字段，每个值最多 4096 字节，正文最多 8192 字节。所有字段须属于本项目，且在配置中对应同一标题。追加后最多 32 个字段。重名、字段被遮蔽、重复字段、组织项目、附件、二次验证、未知属性和无法识别的版本均停止处理。检查范围限当前文件夹可见的活动条目。

## 中断后只核对，不补发

提交前会在 `$HOME/.local/devkey-bw-edit.pending` 写入权限为 0600 的记录，只含目标元数据摘要与原版本时间，不保存字段值、正文或其摘要。同一 HOME 的新建与编辑共用目录锁，有待核实记录时禁止继续写入。不同设备或其他客户端不受该锁约束。

请先在官方客户端同步，**独立核对原笔记的正文和所有其他字段**。再用原参数运行下方命令，确认 READ 短语并隐藏输入预期新值一次。

```sh
"$helper" vault bw-verify-edit test DEMO_TEST USER_UUID FOLDER_UUID ITEM_UUID BW_SHA256
```

核对时只读。目标、字段清单、更新后的版本与目标值通过复核才会清除本机记录。报告中 recovered 和 targetValueVerified 为 true，submitted 和 otherContentsVerified 为 false。由于没有保存原内容，恢复时无法判断其他值或正文是否被覆盖，也无法证明是哪次操作写入了新值。

若记录损坏、变更未发生或存在冲突，请保留记录，排查目录权限及同步状态。只有本人独立核对结果、确认没有在途请求并解决冲突后，才可把无法核销的记录移到私有目录存档。不要直接删除后重试。程序不会自动撤销或重发。
