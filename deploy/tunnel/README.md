# Mac 登录用户的 Cloudflare Tunnel

`devkey-tunnel` 让 Mac 登录用户选择前台运行或登录后自动启动一条本机管理的 Cloudflare Tunnel。适用于 Apple Silicon Mac。预览与系统桥必须分别配置，连接器始终以普通登录用户运行。只在已授权的专用测试域名启用。不要把工具交给 Codex、后台模型或其他不受信任的调用方。

## 查看 iPhone 安装指南

在已核验的独立 Mac 工具包目录，以普通用户运行下面任一条。无需站点、隧道计划、凭据或已配对手机。

```sh
./devkey-tunnel app
./devkey-tunnel app --json
./devkey-tunnel app --qr
```

第一条说明[开发签名与真机安装](../../docs/apple.md#iphone-真机)。第二条供脚本读取。installUrl 为空，approvalUniversalLinks 和 deviceChecked 均为 false。本版本只支持开发者自行构建到指定真机，审批在手机收件箱内完成。这里报告随包功能，不查询远程站点或判断手机是否已经安装。

第三条只在本地交互终端显示指向公开仓库 main 分支安装指南的二维码，不能用来配对或批准。请核实域名和项目，实际构建时以已验证版本的 docs/apple.md 为准。命令不接受自定义网址，不启动浏览器。配对另见[按计划扫码](#按计划扫码)。

## 从 TCP 计划升级

从 2860d96 升级时，先用原版本停用登录项和前台 cloudflared，确认原域名已不能访问本机。只更新磁盘上的程序不会改变已运行的进程。保留旧工具、计划和凭据供核查。升级两个 Mac 工具及 DevKey.app，并重新启动对应的手机桥。用新的计划目录重新生成配置和登录项。若原域名与专用隧道的归属和用途完全一致，可以复用原有隧道与 DNS，不必重复创建。

新版受管工具要求 `--private-home "$HOME"`。它拒绝旧的 TCP 计划和其他用户的路径。私有入口仅使用固定的 `~/.devkey-bridge/preview.sock` 或 `~/.devkey-bridge/system.sock`。切勿把 control.sock 或其他服务填入 cloudflared。旧登录项含旧参数，不能直接配合新工具使用。

## 准备

1. 按 [Mac 安装](../../docs/install.md)完成预览初始化。预览应用固定为 `$HOME/Applications/DevKey.app`。系统桥仅用于已按正式流程核对签名、公证、系统策略和恢复的 `/Applications/DevKey.app`。先在 Mac 开启对应的授权服务和手机桥，确认安装检查及本机加密检查通过。
2. 从可信来源用 Apple Silicon Homebrew 安装 cloudflared，检查 `/opt/homebrew/bin/cloudflared` 指向 Homebrew Cellar 中的 cloudflared。核实来源、签名和更新。工具仅核对路径和基本权限，不能替代软件来源验证。不要关闭 Gatekeeper。
3. 参考[独立站点部署](../README.md)创建**本机管理的命名隧道**，核实 UUID 和域名归属。运行目录仅存放该隧道的 UUID.json，不需要账号管理证书或 API Token。使用专属目录和私有权限，不要把文件提交到 Git。远程管理的 Token 隧道不适用。首次运行前应核对 WAF、限流、证书、DNS 与禁用缓存设置。
4. 核对工具包的外层及内层校验，选择稳定的私有目录保存两个工具。也可在仓库根目录以普通用户从源码构建以下程序。

```sh
cargo build --locked --manifest-path deploy/Cargo.toml --target-dir "$HOME/.cache/devkey-bridge"
cargo build --locked --manifest-path deploy/tunnel/Cargo.toml --target-dir "$HOME/.cache/devkey-bridge"
tools="$HOME/.cache/devkey-bridge/debug"
```

使用独立 Mac 工具包时，在解压后的工具目录设置 `tools="$(pwd -P)"` 即可跳过构建。登录项记录可执行文件的绝对路径，安装后不要移动。示例使用 Bash 或 zsh，请在同一终端逐步核对结果，任何步骤失败先停止。

## 单桥检查

以专用预览隧道和测试子域名为例。先将 zone 换成自己的区域，id 使用 Cloudflare 提供的 UUID。凭据目录需已存在，示例对应 `$HOME/.devkey-preview-tunnel/隧道UUID.json`。此目录不应存放管理证书。计划目录必须是新路径。已生成时保留原参数并跳过 prepare。单个登录项只接受独立的一条桥，不能混入其他 Mac、系统桥或账号 Worker。

```sh
site="$tools/devkey-site"
guard="$tools/devkey-tunnel"
zone=example.org
printf '预览隧道 UUID > '
read -r id
plan="$HOME/devkey-private-bridge-preview"
credentials="$HOME/.devkey-preview-tunnel"
args=("$zone" "$plan" --preview studio "$id" "$credentials" --subdomain mac-test --private-home "$HOME")
"$site" prepare "${args[@]}"
"$guard" check "${args[@]}"
"$guard" probe "${args[@]}"
```

| 命令 | 检查内容和影响 |
| --- | --- |
| check | 离线重建计划，核对 YAML、地址、权限、隧道编号及凭据格式。可选 `check --json`。仅读取指定本地文件，不访问 Cloudflare |
| probe | 加查应用安装、恢复记录、cloudflared 入口规则和私有套接字加密回执，不启动公网连接 |
| verify-https | 在已运行的隧道上检查计划指定的 HTTPS 域名，核实只有本机授权服务能回答的加密挑战。不会启动隧道 |
| pair | 本人用私密终端运行。核实 HTTPS 和服务身份后，显示本机生成的 iPhone 配对二维码 |
| wait-inbox | 同样先查 HTTPS，然后观察服务在接下来 60 秒内是否接受新的手机签名刷新。不会申请权限或代替手机批准 |
| run | 重做 probe，成功后在前台运行指定隧道。禁用进程自动更新，指标仅绑定回环，子进程不继承 TUNNEL_TOKEN、代理、DEVKEY_HOME 等环境变量 |
| agent | 在独立暂存目录新建登录项文件，不覆盖、不加载、不改 DNS |
| check-agent | 按相同的程序路径和参数重建并核对文件字节，不能证明登录项已加载 |

请先核对 tunnel.yml 的 service 行指向本机对应模式的 unix 路径。hosts.tsv 只显示 unix 和文件名，省略了用户目录。套接字绝对路径需少于 104 字节。路径需为规范绝对路径，计划和凭据目录归登录用户、权限 0700，计划文件和登录项文件权限 0600，隧道凭据可为 0400 或 0600。保留 cloudflared 创建的只读权限。避免符号链接、硬链接和共享可写目录。目录检查允许标准 macOS 管理员组可写的 /Applications 与 Homebrew 安装树。另请核对 ACL、软件来源与目录写入权限。不要并发修改配置。工具对凭据做大小和字段检查，在内存中解析后清理读取缓冲区，不打印或复制密钥。离线检查无法验证凭据是否有效、远端路由或实际授权。

### 离线排查凭据

在可信的本机终端中沿用上面的单桥参数。以下命令适合首次配置和升级前复查。无需启动桥、安装 cloudflared、联网或提供 API Token。只读取本地计划和指定的凭据文件，不改文件权限，不启动进程。

```sh
"$guard" check --json "${args[@]}"
```

每次输出一行 JSON。退出码 0 表示本地核对通过，mode 为 preview 或 system，issue 为 null。失败返回 1，mode 为 null，issue 标明第一个未通过的检查。示例中凭据的隧道编号与计划不符。

```json
{"schema":1,"status":"failed","mode":null,"issue":"tunnelId","networkChecked":false,"bridgeChecked":false,"tunnelStarted":false}
```

| issue | 下一步 |
| --- | --- |
| user | 用本人登录账户运行，不要使用 sudo |
| plan | 对照原参数、目录和文件权限重跑 devkey-site check，检查是否仅有一个桥及其配置是否改变 |
| home | 确认当前用户、主目录和 `--private-home`。旧 TCP 计划需重新生成 |
| credentialDirectory | 确认凭据目录属于当前登录用户、权限为 0700，所有父目录可信 |
| credentialFile | 检查 UUID.json 是否存在、归属、权限、文件大小和链接。只支持 1 至 16384 字节的普通文件 |
| credentialFormat | 选用 cloudflared 创建的本机管理隧道 JSON。不要使用管理证书、远程 Token 或含附加字段的配置 |
| tunnelId | 从管理端核对计划、文件名和隧道编号，勿手工修改文件内容 |
| endpoint | 当前连接器只支持默认网络。Endpoint 应为空字符串或缺省。非空值包括 fed 均不支持，请勿删除或修改该字段 |
| accountTag | 本版要求 AccountTag 为 32 位十六进制账号 ID。请向管理员核对凭据来源 |
| tunnelSecret | 确认凭据由 cloudflared 完整生成。不要粘贴、手改或上传密钥 |

**升级注意事项**　旧版可能拒绝官方生成的只读文件或空 Endpoint，也可能把非空占位字符串当作有效配置。新版参照 cloudflared 的[凭据结构](https://github.com/cloudflare/cloudflared/blob/00b084f2a66c8035b0028b416c57b784f5a5bd08/connection/connection.go#L71-L76)、[文件写入方式](https://github.com/cloudflare/cloudflared/blob/00b084f2a66c8035b0028b416c57b784f5a5bd08/cmd/cloudflared/tunnel/subcommands.go#L300-L304)和[隧道创建流程](https://github.com/cloudflare/cloudflared/blob/00b084f2a66c8035b0028b416c57b784f5a5bd08/cmd/cloudflared/tunnel/subcommand_context.go#L139-L165)，检查标准 Base64 格式及解码后至少 32 字节。原始读取和解码缓冲区用后清零。报告不包含路径、域名、账号、编号或密钥。

在切换登录项前，用新工具检查现有私有计划。若失败，保留旧计划和原始凭据，先核实原因。通过后仍须核实账号归属、现场运行 probe、在前台连接并用 verify-https 和 wait-inbox 实测。离线结果不能证明远程密钥仍有效或 iPhone 已连接。

## 前台验证

先按[绑定和停用](../README.md#绑定预览域名和停用)核对自己的专用主机名，使用 `hosts.tsv` 的实际名称。首次测试不要与其他隧道进程同时运行。确认可以开启外部访问后执行以下命令。

```sh
"$guard" run "${args[@]}"
```

保持前台进程运行。在另一个终端重新设置 tools、guard 和「单桥检查」中的变量与 args 数组，使用同一个 UUID 和计划目录，无需再次 prepare。先执行下面的在线检查，再在 iPhone 蜂窝网络核对指纹、手动刷新并测试拒绝、批准、撤回及恢复。完成后在运行隧道的终端按 Control-C。工具隐藏 cloudflared 原始日志，排错先运行 probe，再按[桥检查](../../docs/bridge.md#手机收不到申请时)区分本地和公网故障。

### 核实域名和手机刷新

**以下三个命令会从 Mac 访问计划里的公网域名。** 先核对 hosts.tsv 和 DNS。只对自己管理的单桥使用。它们均先核对计划、专用隧道凭据、本机安装、路由和私有桥，再调用对应模式的 DevKey 辅助程序，向该域名的 /devkey/v2 发送一次加密挑战。命令不接收额外网址，不改 DNS、系统网络、服务状态或手机配对，不提交审批。未启动外部入口时使用离线 check 或本机 probe 即可。

```sh
"$guard" verify-https "${args[@]}"
```

成功时退出码为 0，输出的 private 和 https 均为 true。preview 必须符合所选模式。freshSignedInbox 为 null，表示没有等待手机。它证明从这台 Mac 通过该域名收到了当前服务的加密回执，不能确认外部网络的可达性、请求经过哪条隧道或手机已连接。

#### 按计划扫码

先在 Mac 登记 iPhone 上的两把公钥并核对手机指纹。服务已撤销、需要恢复或尚未登记时，先按[设备说明](../../docs/devices.md)处理。首次预览请先使用专用测试域名。选择自己正在操作的 Mac，在单独的私密终端执行。建议窗口至少 100 列、55 行，使用支持 UTF-8、真彩色和备用屏幕的等宽终端。

```sh
"$guard" pair "${args[@]}"
```

1. 工具检查本机私有桥和计划中的 HTTPS 域名，重新核对计划以及检查前后的 Mac ID 和桥接公钥。失败时不显示二维码。使用已安装的预览或系统辅助程序，不接收额外链接和配对码。不启动隧道、不登记公钥、不保存连接。
2. 让 iPhone 上的 DevKey 停在空白连接页，用系统相机扫码，在 DevKey 中逐项核对域名、模式、完整 Mac ID 和六段连接指纹。全部一致再填入，按[手机说明](../../docs/bridge.md#扫码连接-mac)刷新确认。如果终端字体导致无法扫描，改用 Mac 桌面版并手动核对域名。
3. 按回车隐藏，正常运行约 60 秒也会自动隐藏。二维码只含公开连接信息，隐藏不会使其失效。不要录屏或转发。终端检查会拒绝重定向、后台进程及带常见 SSH、Codex、CI 标志的环境，无法甄别所有录制或远程会话。切勿委托 Agent 代跑。窗口切换、休眠、异常退出后如仍显示，请关闭该终端窗口。显示结束不能证明手机已保存连接。

#### 验证新的手机刷新

要验证手机刷新，请先在 iPhone 选中正确连接，关闭前台自动等待及其他刷新，切到蜂窝网络。执行以下命令。看到刷新提示后，等两秒再点手机上的「刷新申请」。本命令包含 HTTPS 检查，可以直接使用。

```sh
"$guard" wait-inbox "${args[@]}"
```

1. 提示后开始计时。工具每隔约两秒通过本机私有桥独立核对加密回执，读取服务上一次接受有效签名刷新距今的整秒数。HTTPS 自测和本机检查不会产生手机刷新。只有能确定刷新发生在提示之后、回执在 60 秒观察期内返回时，freshSignedInbox 才会为 true。成功信息不包含域名、UUID、手机标识、时间戳或配对材料。
2. 只有 Mac 接受签名请求的证据。其他自动刷新也可能产生记录，工具不能确认是哪条网络路径，不能证明手机收到了回复、推送已送达或用户已经批准。还需在 iPhone 查看实际结果，并按[真机测试](../../docs/paired.md)验证申请和撤销。
3. 未确认时退出码非零。先看错误处在哪一步。私有桥失败时核对服务模式、恢复和停用状态。HTTPS 失败时检查域名、证书、隧道及 WAF。只有等待失败时，核对手机连接、设备时间、网络和最新配对指纹，按需重新运行检查。接近计时边界的刷新会保守忽略。休眠、时钟明显跳变或检查超时后请在唤醒且时钟稳定时复测。此时不得据此判断审批成败。
4. 如果手机已经有待确认的审批，优先核实原编号和状态，不为检查而创建新请求。上述三条命令不会自动重试公网请求，也不会停止前台隧道或登录项。

**手机桥停止后，私有路由不会转发到重新占用 8791 或 8792 的进程。** cloudflared 进程和域名仍可在线，期间请求可能得到网关错误。手机桥重启后会重新监听同一私有地址。用下列命令确认状态，再通过 HTTPS 与真机复查。不要把网关错误当作已注销外部通道的证据。

```sh
"$HOME/Applications/DevKey.app/Contents/Helpers/devkey" bridge-check --private
```

成功时 status 为 verified，route 为 private。检查仅在工具启动时进行，不能防御已经控制相同登录用户的程序。回环端口保留给本机检查和旧版手动接入。紧急停止会撤销本机授权，不会撤销域名、隧道或登录项。关闭、升级或卸载手机桥前仍应先停止外部入口。

## 可选的登录项

仅在前台验收通过并停止后选择。先创建私有暂存目录，核对生成内容。plist 中仅涉及本地路径、主机参数和资源编号。请勿公开。它调用固定工具的 run 子命令，无 shell 或账号凭据。预览和系统模式各限一个登录项。

```sh
stage="$(mktemp -d "$HOME/devkey-login.XXXXXXXX")"
label=dev.devkey.tunnel.preview
file="$stage/$label.plist"
"$guard" agent "$file" "${args[@]}"
plutil -lint "$file"
"$guard" check-agent "$file" "${args[@]}"
plutil -p "$file"
```

下一组命令会让当前用户登录时自动开启外部连接。先确认同名任务未加载，目标文件不存在。不要替换他人的登录项。以下函数使用独占创建，遇到已存在的文件或链接就停止。若系统提示审批，请核对程序与登录项后由本人决定。

```sh
jobs="$HOME/Library/LaunchAgents"
job="$jobs/$label.plist"
domain="gui/$(id -u)"
launchctl print "$domain/$label"
```

首次添加前上一条命令应显示找不到该服务。若服务已存在，先核实来源，按下文处理原版本。仅在确认创建新服务时运行。

```sh
install_devkey_login_item() {
  "$guard" check-agent "$file" "${args[@]}" || return 1
  "$guard" probe "${args[@]}" || return 1
  mkdir -p "$jobs" || return 1
  [ ! -e "$job" ] && [ ! -L "$job" ] && [ ! -L "$jobs" ] || return 1
  ln "$file" "$job" || return 1
  unlink "$file" || return 1
  "$guard" check-agent "$job" "${args[@]}" || return 1
  launchctl bootstrap "$domain" "$job"
}
install_devkey_login_item
```

暂存区和目标应位于同一文件系统。验证成功后重新登录，查看 `launchctl print "$domain/$label"`，用加密 HTTPS 检查及 iPhone 刷新确认。任务仅在当前用户的图形登录会话有效。登录时启动，若进程已退出，按 90 秒周期再试，启动节流 60 秒。Mac 睡眠、退出登录、系统限制或手机桥未就绪都会影响可用性。

## 停止、升级和卸载

先在 Mac 撤回任务并核实网络恢复。检查加载的程序和参数属于本安装。下面的 bootout 仅停止本次任务。要防止下次登录重启，在核实文件后将它移出登录目录。若配置、凭据或工具已损坏，仍可直接停用已核实的任务，手动核实文件身份后再移走。不要只删除程序。

```sh
launchctl bootout "$domain/$label"
launchctl print "$domain/$label"
```

确认任务不再加载且外部桥已无法连接，再执行以下操作。只移动能通过核对的原文件。

```sh
retired="$(mktemp -d "$HOME/devkey-retired.XXXXXXXX")"
"$guard" check-agent "$job" "${args[@]}" && mv -n "$job" "$retired/"
```

使用新版 Mac 应用可在「接入设置 → 升级与卸载检查」复查登录项，或按[只读核对隧道登录项](../../docs/install.md#只读核对隧道登录项)用应用内的辅助程序检查。工具只核对当前用户及模式，无法确认前台连接器已停止或域名已停用。

升级前保留旧工具和计划。新工具重新执行 check、probe、前台和登录验收。回退时先停用新任务，再按原版本检查。彻底下线还要在 Cloudflare 核实并解除对应 DNS、撤销专用隧道和凭据、在 Mac 撤销手机配对。最后清理私有副本。

系统模式需要独立专用计划、UUID、凭据目录和域名。把示例的 `--preview` 换成 `--system`，使用 `system-test` 等不同标签和 `dev.devkey.tunnel.system`，改用系统应用与 `--system bridge-check`，确认指向 system.sock，8792 仅用于本机回环检查。不要给连接器 sudo 或系统守护权限。Apple 签名、公证、登录项授权、重启、真实网络切换和蜂窝网验收必须在目标设备完成。
