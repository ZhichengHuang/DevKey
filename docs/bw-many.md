# 在 Mac 上向多条 Bitwarden 笔记写入选定字段

`bw-push-many` 从一份私有环境文件选择字段，逐条更新同一个人文件夹中的已有安全笔记。适用于同一项目和环境，支持 2 至 8 条笔记，每条 1 至 8 个字段，总计最多 16 个。只需要一条笔记时请用[单条笔记批量写入](bw-push.md)。

**每条笔记都独立提交。** 如果第二条结果不明，第一条已经提交的内容会保留，第三条不会继续执行。DevKey 不自动重发、回滚、重写源文件或发布到部署目标。真实账号尚待验证，请先使用隔离测试资料。不要提供真实秘密、会话、终端录屏或环境文件给助手。

## 先做隔离测试

在 Apple Silicon Mac 上解压预览包内的 DevKey-preview-kit.zip 及其中的 DevKey-Mac.zip，进入 DevKey 目录，按实际应用路径运行以下脚本。脚本使用临时 HOME、合成资料、私人终端和虚构 bw，无需登录或管理员权限。

```sh
python3 -I source/checks/bw-create.py "$PWD/DevKey.app/Contents/Helpers/devkey"
```

测试包含一个三条笔记、四个字段的任务。模拟第二条已写入但 CLI 丢失回执，确认第三条未提交。接着只读核实第二条，重新运行时只提交第三条。最后再次运行，三条都不再提交。

## 准备测试项目

先阅读 [CLI 与账号准备](bw-list.md#准备)、[笔记限制](bw-edit.md#一次修改)和[环境文件条件](bw-push.md#使用专用测试账号)。只在普通用户的本机终端操作。请在官方客户端中自行同步并核对账号、服务器、文件夹、各条笔记 UUID 和现有字段。停止其他设备或程序的并发编辑。官方 CLI 会返回文件夹里其他条目的值，更新时要重新提交整条笔记。

以下示例使用经过本人检查的 shipkey.json 和权限为 0600、排除在 Git 之外的 .env.dev。请使用独立的测试目录，保留已有文件。

```json
{
  "backend": "bitwarden",
  "project": "example-devkey",
  "vault": "Demo Vault",
  "providers": {
    "Note 1": { "fields": ["KEY_1", "EXTRA"] },
    "Note 2": { "fields": ["KEY_2"] },
    "Note 3": { "fields": ["KEY_3"] }
  }
}
```

```dotenv
KEY_1=PRIVATE_NEW_1
EXTRA=PRIVATE_MORE
KEY_2=PRIVATE_NEW_2
KEY_3=PRIVATE_NEW_3
```

例中三个标题各对应一条已有个人安全笔记，每条都有至少一个合规的隐藏字段。例如可预先保留各自的 `example-devkey-prod.KEY_1`、`example-devkey-prod.KEY_2`、`example-devkey-prod.KEY_3` 测试字段。dev 环境在第一、三条中已有 KEY_1 和 KEY_3，要替换为不同的值。第一条还需新增 EXTRA，第二条需新增 KEY_2。

## 先核对，再决定是否提交

在独立的测试终端使用下方参数。把用户、文件夹、程序摘要和三个笔记编号占位符换成本人核实的 UUID 与可信独立程序 SHA-256。参数只包括标识、文件名与操作，不包含值。下列命令使用当前 shell 的位置参数。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
set -- dev .env.dev USER_UUID FOLDER_UUID BW_SHA256 \
  --item FIRST_UUID update:KEY_1 add:EXTRA \
  --item SECOND_UUID add:KEY_2 \
  --item THIRD_UUID update:KEY_3

"$helper" vault bw-verify-many "$@"
```

核对目标与字段后输入 READ 短语。核实命令只读取密钥库。它比较当前字段，返回 matches 或 different。存在差异时退出码为非零。没有待核实记录时，不会新建记录。只有决定执行变更时才单独运行下一条。

```sh
"$helper" vault bw-push-many "$@"
```

1. 输入 READ 短语允许读取源文件和密钥库。所有笔记均需通过身份、标题、字段归属和唯一性检查。若整条笔记的选定值完全一致，会跳过这一条。若仅部分一致，程序停止，需重新选择有变化的字段。add 要求目标不存在，update 要求已有值且新值不同。
2. 核对每项的行号、操作、字段全名、保留字段、笔记 UUID 和提交数量。按提示输入 PUSH NOTES 短语，数量指本次需要修改的笔记数。确认后会复查整组笔记，首次写入前发现冲突则全部停止。
3. 提交每条之前，再核对文件、配置、身份、条目内容和版本。提交后回读新的版本和预期内容。遇到异常即停。最后一次检查与写入之间仍可能有并发修改。成功回读也不能证明其他设备已同步。
4. 在官方客户端中独立同步，核对所有选中字段、保留字段和正文。测试完毕后锁定账号并清理专用终端会话。

## 看懂结果并处理中断

报告按 --item 的顺序从 1 编号。不会列出文件名、笔记标题、账号、字段名或值。complete 只有在所有位置都为 matches 或 verified 时才为 true。verifiedSubmissions 只计算本次提交后成功回读的条目。各位置表示当时客户端观察到的结果。

| state | 含义 |
| --- | --- |
| matches | 选中值全部相同，本次跳过。无法据此判断原先由谁写入 |
| different | 核实时至少一项缺失或不同 |
| verified | 本次已提交，CLI 读回的版本和内容通过检查 |
| unconfirmed | 提交过程未能核实，可能已经写入。不要直接重发 |
| not-submitted | 本轮未向该位置发起写入 |

遇到 unconfirmed、意外退出或进程中断，请保持源文件和参数顺序不变。先在官方客户端同步并人工核实，再使用原参数运行 `"$helper" vault bw-verify-many "$@"`。若换了终端，请先按原顺序重新设置参数。

程序与单笔记写入共用目录锁和 `~/.local/devkey-bw-edit.pending`。记录只含元数据摘要及旧版本时间，绑定原项目、文件名、账号、文件夹、笔记编号、顺序、字段和动作。不会保存原值或值摘要。只有对应条目版本更新、所选字段与当前文件一致、整组再次读取稳定时才会清除对应记录。recoveredPosition 是本次核实的位置。其他条目仍有差异时，报告可能已经核实该位置，同时 complete 为 false。

核实不会重发任何写入。原值和正文仍需独立检查。确认没有未决操作后才能重新运行写入命令，审阅新计划后单独确认。没有保存完整任务历史，重跑时依据当前文件与笔记重新比较。若待核实记录始终无法匹配，请按[中断处理](bw-edit.md#中断后只核对不补发)排查，不要直接删除后重试。
