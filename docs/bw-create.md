# 在 Mac 上新建 Bitwarden 安全笔记

`bw-create` 只在已有的专用个人文件夹里新建一条安全笔记，包含一个隐藏自定义字段。需要本机普通用户在终端确认。创建成功后，笔记正文包含形如 `devkey-bw-随机编号` 的核对标记。此命令不修改已有条目（另见[单字段编辑](bw-edit.md)），不自动创建文件夹，不同步到部署目标，也不向 Codex、iPhone 或系统服务开放此命令。

**这是写入操作。** 目前只用虚构客户端和测试值验证了流程。请先用隔离测试账号，不要用于生产密钥。官方 CLI 读取文件夹时会返回其中的字段值，包括其他项目、环境、归档和回收站里的条目。专用文件夹中不要混放个人资料。不要把密码、密钥、会话、真实目录清单或终端录屏发给他人或助手。

## 不登录就可以复测

在 Apple Silicon Mac 上解压预览包中的 Mac 应用，在同一版源码根目录运行以下测试。请把路径换成已核验的预览应用位置。脚本用临时 HOME、虚构 bw 和合成字段，自动检查取消、归档冲突、隐藏输入、成功创建、回复丢失和仅核实原操作。无需修改本机的 Bitwarden 配置。

```sh
python3 -I checks/bw-create.py /absolute/path/DevKey.app/Contents/Helpers/devkey
```

有 Rust 开发环境时，可在 Linux 和 Mac 运行以下隔离测试。需要 Python 3 和已就绪的 Cargo 依赖。

```sh
cargo test --locked --offline --manifest-path devkey/Cargo.toml --bin devkey bw::create
```

如已备好可信且依赖齐全的 [ShipKey 参考版本](https://github.com/chekusu/shipkey/tree/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac)，可另运行 `python3 -I checks/shipkey-bw-create.py /absolute/path/bun /absolute/path/shipkey`。它给上游 write 和 Rust 编码器使用同一组虚构字段，分别核对 52 个条目在三个环境中的写入结构。共同核对的部分包括文件夹、标题、笔记类型、隐藏字段名称、类型和值。上游使用模板内容，DevKey 在正文放入随机标记，其余模板默认字段不在对照范围内。

## 首次测试写入

1. 按 [Bitwarden 核对指南](bw-list.md#准备) 准备独立 CLI、可信程序摘要、已解锁的测试账号、专用文件夹和经过核对的 shipkey.json。请使用支持 `--folderid`、`--archived` 和 `--trash` 的官方独立程序。在可信终端自行同步，确认用户、服务器、文件夹和可见的归档与回收站记录。期间关闭对同一文件夹的其他写入。
2. 在可信项目根目录，沿用核对指南的示例配置。把三个大写占位符替换为自行核实的用户 UUID、文件夹 UUID 和独立 bw 程序的 SHA-256。不要在参数中填写密钥。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
"$helper" vault bw-create dev DEMO_TEST USER_UUID FOLDER_UUID BW_SHA256
```

3. 先核对账号、文件夹、笔记标题和完整字段名。输入提示中的 READ 短语，允许检查现有记录。程序按活动、归档、回收站和归档后删除四种筛选查询指定文件夹。发现同名标题或其他笔记已含相同字段时停止，包括只差 ASCII 大小写的情况。CLI 的可见范围由账号权限和本地缓存决定，部分账号不能查看归档。未发现重名不能保证其他设备没有并发创建。
4. 输入 CREATE 确认短语，再输入相同的测试值两次。所有输入均隐藏。仅支持 1 至 512 字节、不含空格的可打印 ASCII，拒绝以 op:// 开头的引用。再次检查后，程序通过标准输入将一次 Base64 编码的请求交给 `bw create item`。Base64 不提供保密性。不会把值写入参数、报告或本地恢复记录。
5. 输出中 submitted、receiptVerified 和 fieldMetadataVerified 均为 true 时，表示已提交，并从当前客户端读回匹配的唯一活动笔记、标记和字段元数据。valueVerified 保持 false。请在官方客户端中独立同步并核实，不据此判定密钥可用于服务商。测试结束后锁定账号，清除专用终端会话。

## 中断后核实

提交前，程序会在 `$HOME/.local/devkey-bw-create.pending` 写入仅本人可读写的记录，包含目标摘要和随机编号。摘要绑定服务器、用户、文件夹、条目和完整字段名。同一 HOME 的后续新建操作会被未解决的记录阻止。不要删除记录后直接重试。此保护仅覆盖同一台机器的此目录。

若创建结果不明，请先在官方客户端独立同步并核实原笔记，再在原项目使用相同参数运行下面的命令。

```sh
"$helper" vault bw-recover dev DEMO_TEST USER_UUID FOLDER_UUID BW_SHA256
```

只输入 READ 确认短语。此命令仅核实已有标记，不要求原值，不调用创建或更新命令。回读匹配后会清除对应的本地待核实记录。成功报告中 recovered 为 true、submitted 为 false。若存在多个匹配项、身份不符、笔记已编辑或结果不可见，会保留未解决的记录。

只有在本人独立确认实际结果、排除仍在执行的请求并解决冲突后，才可在本机私有目录中手动归档无法自动核销的记录。程序不会自动回滚、删除远程条目或补发请求。遇到链接、权限异常或损坏记录时先排查目录，不要放宽保护。
