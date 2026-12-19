# 用 Bitwarden 核对项目字段

在 Mac 普通用户终端运行 `devkey vault bw-list`，核对一个项目、一个环境在一个 Bitwarden 个人文件夹里的字段。DevKey 不提交修改，不调用登录、解锁、同步、导出或写入命令。这个入口只在本机终端开放，不提供给 Codex MCP、手机或系统服务。

**先选专用测试文件夹。** 官方 CLI 的 `list items` 会把整个文件夹内的条目和字段值交给 DevKey，包括其他项目与环境。DevKey 只解析核对所需的元数据，用完即清零接收缓冲区。它无法保证系统、CLI 或进程内所有副本都已清除。若希望助手完全接触不到原值，请改用[不含值的清单核对](vault-review.md#核对已有的-shipkey-清单)。

## 准备

1. 使用 [Bitwarden 官方 CLI](https://bitwarden.com/help/cli/) 的独立可执行文件。先独立验证下载来源、发行包和解压后的程序，记下可信程序的 SHA-256（64 位小写十六进制）。把已核实的程序放在 `$HOME/.local/bin/bw`。不要从待检查的项目获取程序或摘要。每次升级后重新验证。
2. 使用真实、绝对且已解析的 HOME。HOME、.local 及 bin 目录须由当前用户所有，组和其他用户不可写。bw 须归当前用户所有、可执行、无链接、无 setuid 或 setgid，组和其他用户不可写，最大 256 MiB。DevKey 每次调用前重新核对文件和摘要，不查找 PATH 上的 bw，不接受 npm 启动脚本或 Homebrew 链接作为官方独立程序。期间不要切换用户或安装更新。
3. 在可信的本机终端中按官方说明登录、同步并解锁测试账号，仅给专用终端提供短期 BW_SESSION。不要把会话值写入命令行、项目文件、聊天或 Codex 环境。用官方客户端核实用户 UUID、文件夹 UUID 和文件夹名。两个 UUID 必须不同，使用带连字符的小写格式。DevKey 调用 CLI 时只传 HOME、BW_SESSION、固定系统 PATH 和 BW_NOINTERACTION。自定义 CLI 数据目录、组织共享库和需要代理环境变量的连接不在验证范围内。
4. 在可信项目根目录复查 [shipkey.json 和目录权限](vault.md#正式项目操作)。例如，以下项目需要在 Demo Vault 的个人安全笔记 Example (Test) 中找到名为 `example-devkey-dev.DEMO_TEST` 的隐藏自定义字段。只用虚构资料测试。

```json
{
  "backend": "bitwarden",
  "project": "example-devkey",
  "vault": "Demo Vault",
  "providers": {"Example (Test)": {"fields": ["DEMO_TEST"]}}
}
```

若需要判断当前值与 ShipKey 同步记录是否有差异，请参阅[直接比较 Bitwarden 中的当前值](ledger-status.md#直接比较-bitwarden-中的当前值)。该流程需要本人单独确认。

## 本机核对

将下面的三个占位符换为本人已核实的非密钥参数。确认终端显示的账号、文件夹、项目及环境无误，按提示输入 CHECK、空格和文件夹编号末六位。其他输入会取消。此终端会显示标识信息，请勿共享录屏。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
"$helper" vault bw-list dev USER_UUID FOLDER_UUID BW_SHA256
```

检查结束后，按 Bitwarden 官方流程锁定账号并清除专用终端的 BW_SESSION。请勿在此终端启动其他开发工具。

- 先读 `bw status` 和 `bw list folders`。只接受已解锁、存在同步时间、用户正确且文件夹名与 UUID 唯一匹配的结果。随后仅调用一次 `bw list items --folderid FOLDER_UUID`，再读文件夹和状态。前后用户、服务器、同步时间或配置变化会导致失败。两次观察之间仍可能发生变化，报告不证明云端最新状态。
- 文件夹只接受未删除的个人安全笔记。条目名忽略 ASCII 大小写后必须唯一。匹配使用精确名称，保留括号和空格。目标项的自定义字段须为隐藏类型，遵循 [ShipKey 命名规则](https://github.com/chekusu/shipkey/blob/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/packages/core/src/backends/bitwarden.ts)。其他项目、环境或无关名称跳过。每次读取上限 2 MiB、45 秒，最多 1024 条文件夹记录、1024 个条目、8192 个自定义字段以及 1024 个目标范围字段。
- 结果只显示统计和位置。matchedFields 是放对条目的字段数。missingPositions、wrongItemPositions 和 ambiguousPositions 分别指缺失、条目不对、多个条目出现同一字段。按本地配置中的字段名 ASCII 升序从 1 计数。三项中任意一项非空时退出非零。additionalEntries 只统计当前范围中配置外的字段，不影响退出码。
- cliMayReturnValues 提醒调用时可能接收到明文。valuesVerified 和 sourceVerified 始终为 false。报告不验证值是否非空、有效或刚刚轮换，也不构成授权。遇到不安全输入、重复项、客户端失败或身份变化时不生成报告，先用官方客户端检查。DevKey 不自动重试。

## 首次创建

需要首次写入测试条目时，参阅独立的 [Mac 新建与恢复流程](bw-create.md)。本页介绍的 bw-list 始终只读。

## 无账号复测

从仓库根目录以普通用户运行。脚本使用临时 HOME、虚构客户端和合成值，不触及个人密钥库。

```sh
cargo build --locked --manifest-path devkey/Cargo.toml --bin devkey
python3 -I checks/bw-list.py devkey/target/debug/devkey
```

另可参照 [ShipKey 清单对照](vault-review.md#核对已有的-shipkey-清单) 运行 checks/shipkey-list.py。它用同一组虚构输入执行上游 list() 和 DevKey 的终端命令，在三个环境核对 156 个字段。真实账号、官方独立 Mac 客户端与解锁会话尚待验收。
