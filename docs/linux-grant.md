# DevKey 云开发客户端 · Linux x86_64

此预览包只含普通用户命令行工具 devkey-grant，不含站点配置、设备身份或访问授权。仅供受信任的独立 Linux x86_64 环境使用。需要 glibc 和 libgcc，最高引用的 glibc 符号版本见 BUILD.json。不要在 macOS、iPhone、ARM 或仅提供 musl 的环境中直接运行。

## 先核实文件

从[公开仓库的 Linux 构建](https://github.com/ZhichengHuang/DevKey/actions/workflows/linux-grant.yml)选择目标提交的成功运行。下载对应的 DevKey-Grant-Linux-x86_64 工件，在新目录解开外层 ZIP。先在可信页面核对工作流日志公布的内层 ZIP 摘要。以下命令在含有 SHA256SUMS 的目录执行。若单独下载内层 ZIP，先在其所在目录用 sha256sum 比较公开的摘要，再从 mkdir 开始。

```bash
set -eu
sha256sum -c SHA256SUMS
mkdir client
unzip -q DevKey-Grant-Linux-x86_64.zip -d client
cd client
sha256sum -c SHA256SUMS
cat REVISION BUILD.json
```

核实 REVISION 对应可信的完整提交。工具未签名，摘要只能帮助核对内容。使用当前普通用户，不需要 sudo。

## 验证路由和身份

先阅读包内 GRANT.md 的「云开发环境」，独立核对公开路由。不要把私钥或令牌写进 route.json、初始化脚本或镜像。

```bash
./devkey-grant cloud-route < route.json
```

管理多条路由时，先用 `./devkey-grant cloud-routes < routes.json` 核对同名环境，按 GRANT.md 中的「跨目标核对同名环境」选择完整路由编号。清单不含设备密钥，不能证明身份。

在已有私有目录和独立保存的指纹时，可按「重建后核实原客户端」执行离线检查。dir 是原客户端目录的绝对路径，PIN 是从原登记记录核对的 dc1- 指纹。

```bash
./devkey-grant cloud-client "$dir" "$PIN" check
./devkey-grant cloud-client "$dir" "$PIN" status
```

独占的可信主机可按 GRANT.md 的「独立只读密钥目录」将原设备密钥与持久申请记录分开。示例为 `./devkey-grant cloud-client "$dir" "$PIN" --key-dir "$keys" check`。这要求原状态目录不含 client.key，另一个 0500 私有目录中仅有 0400 的 client.key。升级、更换挂载或重新创建容器后先核对原申请记录。

如需在 Codex 重连后核实旧申请，按 GRANT.md 的「Codex 重连后核对原申请」用 get_status 的 resumeId 离线比对原编号。已单独开启 --allow-watch 时，可用 wait_for_approval 的 maxChecks 设为 1 只查一次手机决定。新连接不继承旧连接的领取资格。

若上次模型列表申请中断，用原回执中的完整编号执行 `./devkey-grant cloud-client "$dir" "$PIN" check-resume "$GRANT_ID"`。单独挂载密钥时在 PIN 后加 `--key-dir "$keys"`。它只核对本地记录能否继续，不联系站点。记录缺失也能通过普通 check，但不能通过 check-resume。失败时请按 GRANT.md 的「离线核对中断的申请」排查，不要自动重发。

需要向已启用登记查询的站点核实设备时，再按「联网核对登记和网关」运行 probe。它不会申请模型读取权限。检查失败时停止，不要自动新增设备。共享容器或临时任务只做公开路由检查。此流程无法授予任何 Mac 权限。

若 Codex 在另一台可信机器上，按包内 GRANT.md 的「通过 SSH 连接远程 MCP」先做只读测试。mcp-http 仅绑定回环地址。在端口后单独加 --allow-window-status 可只查手机授权的时段与剩余次数，无需开启申请。专用申请模式必须启用一次性 OAuth 兑换，无法领取或读取模型。

使用 Gemini CLI 时，按包内 GRANT.md 的「接入 Gemini CLI」准备专属用户设置。gemini-config 生成配置，gemini-check 核对设备与工具。默认只允许三项本地查询，不自动信任工具。

同一站点下的两个用户可能有相同的公开路由编号。登记后可按[生成并核对 Codex 云端客户端配置](../deploy/grant/README.md#生成并核对-codex-云端客户端配置)操作。用 codex-config 输出配置，再把 Codex CLI 选中的条目传给 codex-check。两步都使用独立保存的设备指纹。

如需让同机的 Codex 发起申请，按包内 GRANT.md 的「从 Codex 申请云端模型列表」配置。默认仅能查询本地记录和配置，提交申请和联网核对决定有各自的开关。只查询审批结果用 watch，wait 会在获批后实际读取。若 Codex 需要直接拿到模型 ID，可在申请前按 GRANT.md 的「由 Codex 读取一次获批的模型列表」另行开启 --allow-model-read。实际读取可能产生费用。单独开启 --allow-window-status 可查手机开启的五分钟时段、剩余次数和最早可用时间，不发起读取。另加 --allow-window-read 可在同一时段内由本机 Codex 读取一次。这个组合必须单独使用，详见 GRANT.md 的「由 Codex 使用一次手机时段授权」。

专属测试站点可按 GRANT.md 的「平台工作负载断言」启用 WAG。先用 `./devkey-grant cloud-client "$dir" "$PIN" check-wag` 做本地核对。此命令不验签，平台签名由站点核实。只接受专用的短期凭证，不能代替手机决定。不要向代理提供凭据原文。

若站点启用了 catalog-oauth-test，改用 GRANT.md「一次性 OAuth 兑换」的 check-oauth 离线检查，再按需用 request-oauth 或 Codex 的 --exchange-wag 提交。不要混用两种受众的凭证。客户端不会输出或保存兑换出的令牌。

若要在 Codex 提交新的模型列表申请前核对设备仍然有效，在原 MCP 进程增加 `--require-probe`。按包内 GRANT.md 的「让 Codex 在申请前核实设备登记」操作。只有同一连接的签名登记查询与网关健康检查都通过，才可取得申请码。工具不会自动登记或重新申请。

若只想在 Codex 核对已绑定的云网关，请按包内 GRANT.md 的「从 Codex 单独核对网关」接入 devkey_gateway。默认只核对本地配置。加 --allow-health 后可查一次公开在线标记，无需启用模型申请或读取。

## 从公开提交复建

在 Linux x86_64 的可信仓库副本中选定目标提交，准备 Python 3.12 或更高版本、稳定版 Rust、Git、Bash、GNU coreutils、tar、binutils 和系统编译工具。以下命令读取 HEAD 中的构建来源，输出目录必须尚不存在。不要使用带有未审核修改的检查脚本。

```bash
git rev-parse HEAD
python3 -I checks/linux-grant.py "$PWD/linux-release"
```

首次引导编译可能下载锁定的依赖。已准备好依赖缓存时可在末尾加 --offline。核对脚本会对同一提交生成安装计划，用两个新 HOME 分别从本地仓库离线安装，一个路径含空格。两个客户端和完整 ZIP 必须逐字节相同。解包后会再次校验摘要，并运行六类安装计划、同名环境检查与客户端身份测试。检查不会使用真实账号、站点或凭据。

### 跨主机对比

先比较两份 BUILD.json 的 revision、lockSha256、rustc 和 cargo。再核对 nativeTools 中的发行版、发行版版本、构建主机 glibc 版本，以及成品 ELF 中可识别的 GCC、Clang 和 LLD 版本。可运行 `readelf -W -p .comment devkey-grant` 在本地查看标记。空列表或 null 表示相应信息不可用。elfGcc 等列表只反映文件中保留的记录，不能证明每个依赖使用的编译器。hostGlibc 描述构建主机，highestGlibcSymbol 则来自二进制引用的符号。

若两次构建的 sha256 不同，请先检查发布包的可信摘要和源码版本，再在相同构建环境复查。工具链差异本身不足以解释所有字节差异，不应据此接受未经核验的包。

安装程序只在临时目录建立 Cargo 工作区，使本地依赖使用一致的相对路径。依赖版本沿用 deploy/grant/Cargo.lock。路径一致性测试只比较同一构建主机和工具链中的两次构建。编译器、目标系统、标准库或链接器变化仍可改变结果。对比其他机器时请先核对 BUILD.json 和锁文件。升级、回退和卸载步骤见 GRANT.md，不要把设备私钥随工具分发。
