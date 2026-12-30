# 从 Mac 环境文件批量写入 Bitwarden

`bw-push` 将一个环境文件中的 2 至 8 个指定字段提交到同一条已有个人安全笔记。用户要明确选择每个字段是新增还是替换。它只调用一次 `bw edit item`，不会创建笔记、改写原文件、同步部署目标或自动重发。源文件里的原值会保留，请继续按敏感资料保护。

如果还没有笔记，可直接[从环境文件新建一条笔记](bw-create.md#从环境文件一次新建多个字段)。如果字段属于不同标题，请使用[跨笔记批量写入及核实](bw-many.md)。

**写入只在 Mac 普通用户的本机交互终端开放。** 目前用虚构客户端验证，请先用隔离测试资料。不要把真实 .env、登录会话、CLI 输出或屏幕录制发给助手。Codex MCP、iPhone 和系统服务没有这个写入入口。

## 不登录即可测试

解压开发预览包里的 DevKey-preview-kit.zip 和其中的 DevKey-Mac.zip，在 DevKey 目录中运行以下命令。若已移动应用，请替换程序路径。

```sh
python3 -I source/checks/bw-create.py "$PWD/DevKey.app/Contents/Helpers/devkey"
```

测试脚本用临时 HOME、虚构 CLI、合成环境文件和私人终端。它覆盖新建、单字段编辑、批量提交、取消、链接拒绝、内容变化及只读恢复。无需启动系统服务或登录密钥库。

## 使用专用测试账号

1. 按[Bitwarden 准备步骤](bw-list.md#准备)核实程序、摘要、账号和专用文件夹。先在官方客户端同步，核实服务器和笔记 UUID，暂停其他编辑。只接受满足[单字段编辑限制](bw-edit.md#一次修改)的个人安全笔记。官方 CLI 会返回文件夹中的值，编辑一个条目需提交整条笔记。两次读取之间或最后读取之后仍可能有并发变更，无法保证服务器级原子性。
2. 在可信项目根目录核对 shipkey.json 中的映射。例如下面的测试配置要求 Demo Vault 中的 Example (Test) 已含 `example-devkey-dev.DEMO_TEST`，且没有 `example-devkey-dev.DEMO_EXTRA`。若还没有笔记，先单独[创建首个测试字段](bw-create.md)，使用与下面不同的虚构初值。

```json
{
  "backend": "bitwarden",
  "project": "example-devkey",
  "vault": "Demo Vault",
  "providers": {"Example (Test)": {"fields": ["DEMO_TEST", "DEMO_EXTRA"]}}
}
```

3. 先核实环境文件已从 Git 跟踪和共享目录中排除。在自己的临时测试项目中准备权限为 0600 的 .env.dev。以下只展示文件内容。不要覆盖已有文件。

```dotenv
DEMO_TEST=SYNTHETIC_ONLY
DEMO_EXTRA=PRIVATE_ADDED
```

4. 检查参数。以下大写占位符依次指本人核实的用户、文件夹、笔记 UUID 和独立 CLI 程序摘要。不要将值写到参数里。使用标准的 .env 或 .dev.vars 环境专用文件名，例如 .env.dev、.env.development.local、.dev.vars.prod。传入文件名本身，不带路径。没有指定环境的共享文件、模板及其他环境的文件均不接受。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
"$helper" vault bw-push dev .env.dev USER_UUID FOLDER_UUID ITEM_UUID BW_SHA256 \
  update:DEMO_TEST add:DEMO_EXTRA
```

5. 核实目标、来源和字段数量。输入 READ 短语允许读取，检查每项行号、完整字段名、操作及保留字段清单，再输入 PUSH 短语。输入隐藏。若操作不符或来源存疑，请取消。提交前复读文件、配置、身份、文件夹、条目内容和版本。
6. 返回 submitted 为 true、selectedFieldsVerified 为 2、otherContentsVerified 为 true 时，当前 CLI 已读回更新的版本、选定值以及支持的保留内容。再次独立同步，在官方客户端核实结果。完成后锁定账号并清除专用终端会话。

同一文件中的名称不可重复或仅大小写不同。文件须属于当前用户，权限为 0400 或 0600，最大 128 KiB，不允许符号链接或多重硬链接。选中的值限 1 至 512 个 ASCII 字母、数字或 `_./:+~=-`，可用简单引号包裹。拒绝空值、op:// 引用、变量展开和转义表达式。未选中的字段不导入。若提交的替换值与旧值相同、新增字段已存在、替换字段缺失，或有字段属于另一条笔记，整批停止。

## 提交结果不明

请保留原文件和参数顺序，先在官方客户端同步并独立核实正文、其他字段及所有变更。不要重复推送。以下命令只核对这一批，不发起写入。

```sh
"$helper" vault bw-verify-push dev .env.dev USER_UUID FOLDER_UUID ITEM_UUID BW_SHA256 \
  update:DEMO_TEST add:DEMO_EXTRA
```

核实命令要求原来的文件名、目标、字段、操作顺序和更晚的版本。逐项与当前文件中的值比较并再次读取条目，没有缺项或差异才清除待核实记录。成功时 recovered 为 true，submitted 和 otherContentsVerified 为 false。恢复时无法借此证明原始文件未曾改变，也无法判定保留的正文和其他值是否被覆盖。必须自行核对。

同一 HOME 下，新建、单字段编辑和批量提交共用目录锁。未确认的操作会阻止后续写入。`~/.local/devkey-bw-edit.pending` 只保存元数据摘要和原版本，不含文件内容、字段值或其摘要。单字段核实无法清除批量记录，反之亦然。遇到冲突或记录损坏时请按[编辑中断处理](bw-edit.md)排查，不要直接删除后重试。

## 复核迁移范围

在源码根目录和依赖齐全的开发环境中运行以下命令。第二条命令会执行指定的[上游版本](https://github.com/chekusu/shipkey/tree/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac)代码。上游先替换再新增，测试将首次编辑结果传给第二次读取。对照 52 个条目在三个环境下的最终笔记结构，包含正文、其他字段与顺序。此测试不比较真实服务器的版本生成和历史记录。

```sh
cargo test --locked --offline --manifest-path devkey/Cargo.toml --bin devkey bitwarden_batch
python3 -I checks/shipkey-bw-edit.py /absolute/path/bun /absolute/path/shipkey
```
