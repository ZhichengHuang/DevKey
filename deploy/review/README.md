# 在 iPhone 离线审批账号服务发布包

适用于自己维护 DevKey 账号 Worker 的管理员。Rust 工具在一台可信的发布机上管理审批，手机在 Native Shell 的「离线发布审批」中用专用密钥决定是否允许导出一次指定的 DevKey-accounts.zip。传递申请和签名需要已有的可信渠道。可以异地操作，无需把发布机暴露到公网，无需账号登录、Mac 配对或管理员密码。

**开发预览**。只控制本工具导出的副本。原 ZIP 仍可读取，有 Cloudflare 凭据的人仍可直接部署。审批没有验证 GitHub OIDC，也不会签发云令牌、修改站点或验证部署结果。请在隔离测试站点演练，不要将这里的状态接入自动上线流程。已有 ShipKey 签发站点的 [check_deploy](../../docs/deploy-status.md) 另行运行，不接收这里的编号或签名。

## 先运行本地联调

从可信来源取得开发验证包，在解压后的 DevKey 目录使用稳定版 Rust。首次编译要下载依赖。Linux 的写入中断测试还需要 util-linux 中的 prlimit。此段使用临时目录、Native Shell 无界面测试和固定测试密钥。仓库、运行编号和站点是演示值，提交与 ZIP 来自验证包。它会批准一次，确认第二次导出被拒，再针对同一提交重新申请并拒绝，检查之后无法再申请。没有真实生物识别，也不执行包内代码。

```sh
(
  set -eu
  shasum -a 256 -c SHA256SUMS
  build="$HOME/.cache/devkey-review"
  cargo build --locked --target-dir "$build" --manifest-path source/deploy/review/Cargo.toml
  cargo test --locked --target-dir "$build" --manifest-path source/deploy/review/Cargo.toml
  export DEVKEY_REVIEW_BIN="$build/debug/devkey-review"
  export DEVKEY_REVIEW_ZIP="$(pwd -P)/DevKey-accounts.zip"
  DEVKEY_REVIEW_SHA=$(awk '$1=="DevKey-accounts.zip"{print $2}' BUILDS)
  export DEVKEY_REVIEW_SHA
  work=$(mktemp -d)
  DEVKEY_REVIEW_DIR="$(cd "$work" && pwd -P)/gate"
  export DEVKEY_REVIEW_DIR
  cargo test --locked --target-dir "$build" --manifest-path source/phone/Cargo.toml --lib offline_review_with_cli -- --ignored --nocapture
  cmp "$DEVKEY_REVIEW_DIR"/*.zip "$DEVKEY_REVIEW_ZIP"
)
```

确认输出有 `test release::tests::offline_review_with_cli ... ok`，仅见 0 项通过不能算完成。测试目录和公钥不得转作正式用途。

## 在可信发布机上建立规则

1. 使用本人控制的 macOS 或 Linux 普通用户和本地磁盘。保持系统时间同步。目录及其上级由可信管理员控制，和 Codex 工作区、CI 任务、同步盘及公开仓库隔离。不要让运行待审代码的进程接触该用户、发布机配置、剪贴板或密钥。每个站点只保留一个活动目录。
2. 按[签名安装说明](../../docs/apple.md)准备真机。点「离线发布审批」→「复制专用发布公钥」。首次使用时在 Secure Enclave 创建独立密钥，和 Mac 配对、账号登录使用不同的钥匙串项目。通过可信渠道将公钥送到发布机的剪贴板。手机只显示公钥指纹。不要使用测试密钥或用 Mac 配对公钥代替。
3. 在验证包根目录执行。将示例仓库、域名和 Worker 名替换成实际值，和[站点配置](../README.md#按设备生成配置)逐项核对。示例用 macOS 的 pbpaste。Linux 可从可信文件重定向标准输入。公钥和决定都是单行，末尾可以有一个换行。不得给公钥加引号或空格。

```sh
umask 077
build="$HOME/.cache/devkey-review"
cargo build --locked --target-dir "$build" --manifest-path source/deploy/review/Cargo.toml
tool="$build/debug/devkey-review"
gate="$(cd "$HOME" && pwd -P)/accounts-staging-review"
pbpaste | "$tool" init "$gate" owner/project devkey-accounts.example.org staging-worker
```

4. 用另一条可信渠道逐位核对工具输出与手机上的公钥指纹。指纹为整个 dk-review-1 公钥字符串的 SHA-256。任何不一致都应停止。init 拒绝覆盖，规则固定 GitHub main 分支、.github/workflows/accounts.yml、一个仓库、目标域名、Worker 与审批人。域名和 Worker 使用小写 ASCII，不支持国际化域名。申请时不允许换规则。

## 申请与签名

在独立可信的 GitHub 页面查验成功的账号构建。对照仓库、分支、完整提交、工作流文件、运行 ID、运行尝试次数和构件来源。使用 BUILDS 内 DevKey-accounts.zip 对应行，勿用组包提交或外层构件的 SHA-256。确认 GitHub 原构件下载后内部 ZIP 的 SHA-256 与手机显示一致，并检查该提交的工作流、代码差异及部署计划。仅信任包内清单不能证明来源。示例从 BUILDS 读取完整提交和运行 ID，尝试次数请从原构建页面填写。

```sh
zip="$(pwd -P)/DevKey-accounts.zip"
sha=$(awk '$1=="DevKey-accounts.zip"{print $2}' BUILDS)
run=$(awk '$1=="DevKey-accounts.zip"{print $3}' BUILDS)
run=${run##*/}
printf 'GitHub run attempt > '
read -r attempt
shasum -a 256 "$zip"
"$tool" request "$gate" "$sha" "$run" "$attempt" "$zip" | pbcopy
"$tool" open "$gate"
```

- 在终端核对状态 pending，另记下完整的 ca- 编号。request 的标准输出只有一行申请，摘要另送到标准错误。若管道失败，先查 open。它只列出仍可处理的记录，pending 行的 request 是可恢复的原申请。传递该字段时不带 JSON 引号。不要重复发起申请。
- 经可信渠道将这行申请传到 iPhone 剪贴板。点击「离线发布审批」→「粘贴发布申请」，只核对本人发起且已从独立来源确认的任务。**手机没有验证申请来源**。任何人都可以构造一行待核对的内容。请按屏幕逐项核对，包括站点、构件摘要、运行尝试次数和完整编号。切走前台会清空待签内容。
- 点「签名批准此构件」或「签名拒绝此提交」，由本人完成生物识别。出现复制成功提示后，将决定完整送到发布机剪贴板。申请和签名都含敏感元数据，签名可被持有人原样提交，应避开聊天机器人、共享剪贴板和公共日志。若有疑问，在发布机取消，勿签署互相冲突的决定。

## 登记和导出

```sh
printf '完整申请 ID > '
read -r id
pbpaste | "$tool" record "$gate"
"$tool" status "$gate" "$id"
```

核对 ID、状态、域名、Worker、完整 SHA、运行及 artifactSha256。record 从签名找出原申请，先到的有效决定生效。只在预期编号显示 approved 且仍在期限内时执行导出。输出固定在私有目录，原件保持不变。

```sh
"$tool" export "$gate" "$id" "$sha" "$run" "$attempt" "$zip"
"$tool" status "$gate" "$id"
cmp "$gate/$id.zip" "$zip"
shasum -a 256 "$gate/$id.zip"
```

used 表示这次批准已消耗。必须另查导出文件、大小和独立来源的摘要。工具先把使用状态落盘才发布文件。若断电或写入失败，used 可能没有副本。先核实操作记录和磁盘，确认没有交付后重新发起审批。不要改写数据库或从备份恢复旧批准。若需停止一个 pending 或 approved 申请，运行下列命令并核对 cancelled。已导出的副本不会被撤回。

```sh
"$tool" cancel "$gate" "$id"
"$tool" status "$gate" "$id"
```

## 期限和信任边界

- 申请限 15 分钟。批准从手机签名时间起最多 5 分钟，不晚于原申请截止。决定时间早于申请或晚于发布机当前时间时拒绝登记。过期显示 lapsed。拒绝显示 rejected，在这个目录内持续阻止该提交。已用、取消和过期后可重新申请，需新签名。最多 5 个未结束申请，同一提交仅 1 个。使用本地独占锁和原子替换，状态查询也会保存最近观测的时钟，发现时钟倒退时停止。
- 导出前重新验签，签名覆盖独立的协议标识、操作、规则、审批人指纹、GitHub 完整 SHA、运行 ID、尝试次数、ZIP 摘要、随机申请 ID 和时间。工具只接受当前版本账号构建的 11 个固定条目，检查 REVISION、清单和内容，压缩包上限 8 MiB，展开总量上限 16 MiB。它没有验证实际云端绑定、数据库或配置，包外改动不在批准范围内。
- 主机管理员、时钟和本地磁盘受信任。能替换或回滚目录的人可以绕过本地记录。不可多机复制运行，也不要把导出的副本视作授权凭据。每个目录最多 4096 条记录。升级前先检查 open 并取消待处理申请，停用旧二进制，保留私有目录。换机、换规则、遗失手机或生物识别重录时停用旧目录，重新核对新密钥并独立保留拒绝记录。新目录不会继承旧记录。卸载时停用工具并按本地审计要求归档目录，销毁未用的签名。
- 真机验收需分别验证拒绝、Face ID 取消、切后台、超时、错站点、重新录入生物识别、并发导出和导出中断。核实旧签名不能导出另一版本。当前自动化使用临时密钥和无界面手机界面，未证明真机或线上部署可用。
