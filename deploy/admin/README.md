# 管理独立站点的账号与数据库

`devkey-accounts` 是供站点管理员在可信终端使用的 Rust 命令。可执行[站点检查与备份恢复核对](#站点检查与备份恢复)，也可给[一批](#批量批准和撤回首次注册)或单个核实过身份的新用户开通 15 分钟注册窗口、收回尚未使用的批准，或在手机遗失时停用原账号。除[离线分享站点地址](#离线分享站点地址)和[公开 HTTPS 检查](#检查公开-https-入口)之外，管理命令调用 Wrangler 的 D1 接口，没有新增公网管理路径。不要把它配置成 Codex MCP 服务或放进面向用户的 Worker。

账号和 Mac 配对独立。**停用账号不会阻止旧手机审批 Mac 任务。** 手机遗失时，请先在每台相关 Mac 上[撤销手机配对](../../docs/devices.md)，再处理账号与未使用的注册批准。工具不提供重新启用、删除账号、账号找回或跨设备转移。

## 准备管理终端

使用 macOS 或 Linux、稳定版 Rust、Node.js 24 和 Wrangler 4.173.1。以下示例在校验过的开发验证包 DevKey 目录中用 Bash 或 zsh 运行。Git 仓库用户去掉 source/ 前缀并另外[获取匹配的账号包](../../cloud/README.md#直接使用预编译包)。安装 npm 工具和首次编译管理命令需要下载依赖。无需 sudo。

```sh
shasum -a 256 -c SHA256SUMS
tools="$HOME/.cache/devkey-admin"
npm install --prefix "$tools" --no-save wrangler@4.173.1
export PATH="$tools/node_modules/.bin:$PATH"
wrangler --version
cargo build --locked --manifest-path source/deploy/Cargo.toml --target-dir "$tools/target"
cargo build --locked --manifest-path source/deploy/admin/Cargo.toml --target-dir "$tools/target"
site="$tools/target/debug/devkey-site"
admin="$tools/target/debug/devkey-accounts"
```

请确认 PATH 首个 wrangler 来自可信安装目录，私有计划、登录配置、终端历史与日志均受保护。工具按完整参数重新计算并[检查计划](../README.md#检查范围和回退)，要求配置中的 DB、限流命名空间、账号域名和注册模式一致。命令使用已核对配置中的 DB 绑定。不得在运行过程中编辑或移动计划。它不能独立确认线上绑定、Worker 已部署的模式或 D1 数据库归属。

## 本地演练

下面创建新的本地计划和空的本地 D1 实例。使用虚构的站点、数据库编号与公开账号 ID。先完成这一节，再考虑远程操作。每步检查退出状态，失败时停止。

```sh
drill="$(mktemp -d)"
trial=(example.org "$drill/plan" --accounts demo demo-db 5af7c798-bbdc-4a71-9a11-d3c2e1b81bd2 28170 --registration approved)
"$site" prepare "${trial[@]}"
unzip -n DevKey-accounts.zip -d "$drill/plan/accounts"
(cd "$drill/plan/accounts" && shasum -a 256 -c SHA256SUMS)
"$site" check "${trial[@]}"
wrangler d1 migrations apply DB --local --config "$drill/plan/accounts/wrangler.toml"
"$admin" check-site --local "${trial[@]}"
printf 'devkey-roster-v1 https://devkey-accounts.example.org 0\n' | "$admin" check-site --local --roster-stdin "${trial[@]}"
example_id="$(printf '%043d' 0)"
printf '%s\n' "$example_id" | "$admin" status --local "${trial[@]}"
printf '%s\n' "$example_id" | "$admin" approve --local "${trial[@]}"
printf 'devkey-approvals-v1 https://devkey-accounts.example.org 5af7c798-bbdc-4a71-9a11-d3c2e1b81bd2 1\n%s\n' "$example_id" >"$drill/approvals.txt"
"$admin" review-approvals --local "${trial[@]}" <"$drill/approvals.txt"
printf '%s\n' "$example_id" | "$admin" cancel --local "${trial[@]}"
```

新库的五个汇总值应全部为 0。空名单核对应额外显示 roster=verified。后续单账号操作依次应为 unregistered 且 approval=none、approval=pending 并显示剩余秒数、approval=none。中间的批量核对应显示 records 为 1，第一项为 pending，三种 unlisted 计数均为 0。相同计划下 Wrangler 默认把本地状态放在 accounts/.wrangler/state。请勿把演练目录或示例 ID 用于真实账号。单独指定过 --persist-to 的实例与此演练使用的本地存储不同。

## 离线分享站点地址

沿用上面的演练计划，任选一条命令。实际使用时换成该站点执行 devkey-site check 时的完整参数，保留所有桥接配置、自定义子域和注册模式。已有工具和私有计划即可离线生成，无需 Wrangler、账号 ID 或 Cloudflare 凭据。

```sh
"$admin" site-link "${trial[@]}"
"$admin" site-link --qr "${trial[@]}"
```

工具先重新核对本地计划，只选择账号 Worker 的域名。第一条在标准输出给出 `devkey-pair://accounts/v1/devkey-accounts.example.org`，终端另显示 `https://devkey-accounts.example.org` 和 `F343-7C88-0253`。第二条在私有前台终端显示同一链接的二维码，按回车或等待 60 秒收起。通过 SSH、Codex、重定向或小窗口时请用第一条。二维码消失后，链接仍可用。只分享这条公开地址，勿分享命令行、计划目录或数据库配置。

1. 请先独立核实线上部署和证书。链接只含小写 ASCII 域名，不含用户、密钥、注册批准或 Mac 配对码。核对码由域名公开计算，无法验证运营者、证书或服务是否在线。
2. 在 iPhone 打开「独立部署账号设置」，保持未登录且账号域名为空。用系统相机扫码并选择在 DevKey 打开，或点「粘贴账号站点链接」手动粘贴原文，再点「核对站点链接」。若系统未交付扫码链接，请使用粘贴方式。
3. 通过另一条可信渠道向管理员核对完整 HTTPS 地址和核对码。任何一项不同都应取消。切后台、收起设置或等待两分钟会清掉未确认的预览。第二条链接不会覆盖预览或已填域名。
4. 点「仅填入账号域名」仍不联网。复核后再按需要点「复制本站账号 ID」「注册并登录」或「登录已有账号」。站点要求限时批准时仍需管理员按下文单独开通。此流程不改变 Mac 权限。

用户可以在已核实的站点上[检查自己的注册状态](../../cloud/README.md#在-iphone-检查自己的注册状态)，确认是否已有批准及剩余时间，无需反复尝试注册或让管理员代为查询。该检查会联系站点，须使用更新后的账号 Worker 和手机应用。

## 远程管理

1. 按[按设备生成配置](../README.md#按设备生成配置)建立真实私有计划。初次部署保持注册关闭，核对 D1 迁移至 0004、三个触发器和备份。使用 `wrangler whoami` 与控制台独立核对 Cloudflare 账号、数据库名称及完整 UUID。使用所需最小权限。不要发送凭据给他人。
2. 小范围开放时，只将该站点私有 accounts/wrangler.toml 中的 `REGISTRATION = "closed"` 改为 `REGISTRATION = "approved"`，保留原有格式及权限。给原来的参数数组追加 `--registration approved`，用 check 完整复核，按[首次上线](../../cloud/PACKAGE.md#首次上线)预演、重新部署并确认模式。也可以在新的空目录用追加后的参数生成候选配置，切勿用演练计划替代。仅改本地文件不会让线上模式生效。
3. 使用原计划的参数数组 args，包含所有桥和资源参数。下例在原数组仍为关闭注册的情况下追加一次选项。若已包含该选项，不要再次添加。用户在 iPhone 的「独立部署账号设置」核对账号域名，点击「复制本站账号 ID」，通过信任的私密渠道交给管理员。核实申请人身份、域名和完整 ID。工具只接受 43 字符的规范 Base64URL 编码，无法仅凭 ID 判断归属。不要粘贴密钥、签名、登录证明或会话凭据。

```sh
args+=(--registration approved)
"$site" check "${args[@]}"
wrangler whoami
"$admin" status --remote "${args[@]}"
```

4. 每次在提示符输入完整的公开账号 ID。根据实际需要选择下表中的**一个**动作，替换上例中的 status。远程写操作要求交互终端，先显示站点、数据库、账号及影响。逐项核对后手动键入动作名、空格和本次随机码。取消可按 Control-C。预查后的写入窗口为 120 秒，按数据库时钟判断。成功时会核对写入回执和后续查询。若出现未确认、断网或中断，先查 status 和 D1 记录，避免重复操作。

| 动作 | 适用状态 | 预期结果 |
| --- | --- | --- |
| status | 已核实 ID | 输出账号状态、注册批准距生效或到期的秒数、已过期或无记录标记、有效会话数 |
| approve | approved 模式中尚未注册且没有批准或批准已过期 | 从 D1 写入时起允许首次注册 900 秒。有效批准不能续时。用户点击「注册并登录」，成功后批准由触发器消耗 |
| cancel | 仍有未使用的批准或已过期记录 | 只移除预查所见的开始和到期时间都匹配的记录。可用下方 --reviewed 进一步限定撤销目标。如果用户已注册，先查状态，再决定是否停用 |
| logout-all | enabled 且有有效会话 | 退出目标账号执行时的全部有效会话。保留账号和公钥，允许重新登录 |
| disable | enabled | [停用并复核](#停用账号并核对撤销结果)。数据库触发器撤销它的现有会话，包括已过期但尚未清理的记录。其他账号不受影响 |

站点关闭注册后，保留关闭模式的计划参数即可执行 status、cancel、logout-all、disable。关闭注册不会删除待用批准。该工具不接受 open 模式。若注册刚好在批准与复查之间完成，工具可能报告未确认，此时以重新查询及用户实际登录结果为准。

公开 ID 在操作期间会出现在本机 Wrangler 子进程的 SQL 参数中。对已注册账号执行 logout-all 或 disable 时，SQL 参数还会包含该账号公钥。这些信息也可能出现在数据库侧审计、工具日志或终端回显。避免共享终端和录屏，勿把原始输出提交到公共仓库。管理员命令不会读取手机私钥。数据库管理权限仍由 Cloudflare 账户控制。

## 单独核对已注册账号

用户在 iPhone 完成首次登录后，用同一份计划、已通过独立渠道核实的本站公开账号 ID 和预期状态复查。两条命令均只读，每次按提示输入一个 ID。第二条仅用于已经停用的账号。将 `--remote` 改成 `--local` 可核对本地 D1。

```sh
"$admin" check-account --remote --expect-enabled "${args[@]}"
"$admin" check-account --remote --expect-disabled "${args[@]}"
```

一次查询只取目标账号的公钥、状态和相关计数，核对三个触发器及注册批准是否已消耗。工具用计划中的 HTTPS 地址和公钥重新计算 ID。账号不存在、状态不符、公钥错配、会话时间范围异常或停用后仍有未撤销会话时均返回非零。查询使用的公开 ID 可能出现在 Wrangler 子进程参数和数据库日志中。工具不打印 ID 或公钥，终端仍会显示部署目标，请勿公开记录。

- `active_sessions` 是查询时仍有效的会话数。`unrevoked_sessions` 包含过期但尚未清理的未撤销记录。停用后后者必须为零。
- `unrevoked_devices` 统计目录服务未撤销的客户端记录。停用账号不会删除这些记录，也不会撤销 Mac 配对。
- 成功只说明本次 D1 读数符合预期。还需在真机核对实际登录或拒绝结果。全站迁移与名单一致性请另用 [check-site](#站点检查与备份恢复)。

## 按账号核对和撤销云端客户端

适用于云开发机退役、原客户端遗失或核查手工登记记录。需要管理该站点 D1 的权限、已核对的账号计划和独立保管的登记清单。命令按账号核对 devices 表，包含手工添加、通过邀请登记及邀请记录已归档的客户端。只要登记在同一站点同一账号下，一次撤销就会影响该客户端使用的**全部路由**。请先核实覆盖范围。其他账号即使登记了同一个公钥，也有独立记录。

### 只读核对

从已核实的登记资料取出完整账号 ID 和各客户端的公开 device 编号。两者均为 43 个字符。请勿使用登录令牌、邀请、私钥、dc1- 指纹或 Mac 配对码。清单首行依次是格式标识、完整 HTTPS 站点、D1 UUID、账号 ID 和设备数量。其后每行一个设备编号，按便于本人核对的顺序排列，不加空格或注释。

```text
devkey-devices-v1 https://devkey-accounts.example.org 5af7c798-bbdc-4a71-9a11-d3c2e1b81bd2 ACCOUNT_ID 2
FIRST_DEVICE_ID
SECOND_DEVICE_ID
```

替换全部示例值，在可信本机保存为仅管理员可读的文件。使用上文的远程计划 args，或用 `--local` 和本地计划在隔离库演练。清单不能直接粘贴进命令提示符。

```bash
list_file="$HOME/private/devkey-devices.txt"
"$admin" review-devices --remote "${args[@]}" < "$list_file"
```

命令在一次只读查询中核对账号公钥、状态、会话计数、设备总数及每条设备公钥和站点编号。每个账号最多 1024 条记录，包含已撤销的登记。无效公钥、超限、重复编号或站点和数据库不匹配都会导致失败。账号 ID 会进入 Wrangler 的查询参数，设备清单仅在本机比对。请保护管理员终端和 Wrangler 日志。

- `entries` 按清单顺序返回，`position` 从 1 开始。状态为 unrevoked、revoked 或 absent。只有未撤销的条目有 `reviewSha256`。报告不列原始编号和公钥。账号 disabled 时仍可排查未撤销的历史登记。
- `matched=true` 表示每个清单项都能找到，且没有遗漏未撤销的登记。允许省略已撤销的历史记录，数量见 `unlisted.revoked`。核查空清单时数量填 0，省略设备行。
- 若有缺失项或 `unlisted.unrevoked` 大于 0，仍会输出比对结果并以非零码退出。先核实登记来源和账号范围。清单不会自动扩充、批量停用或恢复任何设备。

### 只撤销一台

这是不可通过本工具撤回的写入。请只在决定退役该设备后执行。先按原清单位置找回同一编号，独立核实归属。把 `review` 设置为该条目的完整小写核对摘要。远程写入须在私人交互终端中进行。

```bash
"$admin" revoke-device --remote --reviewed "${review:?}" "${args[@]}"
```

按提示分别输入原账号 ID 和设备编号。再次核对站点、库名、UUID、账号及设备，然后键入本次随机确认短语。本地测试可通过管道按同样的顺序提供恰好两行，使用本地查询得到的摘要。

```bash
printf '%s\n%s\n' "${owner:?}" "${device:?}" |
  "$admin" revoke-device --local --reviewed "${local_review:?}" "${trial[@]}"
```

- 摘要绑定站点、数据库、注册模式、本地或远程、账号状态、账号与设备的编号和公钥。它是核对值，不能用来登录。其他设备的变化不改变此条目的摘要。每次执行都会重新查询。写入时必须仍为原登记、未撤销、账号状态和触发器符合预期，且距离此次写前查询不超过 120 秒。
- 只有收到一条匹配回执且独立复查确认已撤销时，才显示 `revoke-device verified`。中断或结果不明时在同一库重新执行 review-devices，不能凭超时判断写入未发生。若确需重新登记，先建立新的客户端密钥再复核。
- 该动作不退出登录、不撤销 Mac 配对、不删除本地密钥或修改网关快照。账号实时检查会阻止后续核对。只使用 KV 的网关仍需[按已发令牌编号发布撤销记录](../grant/README.md)，已发出的上游请求可能继续执行。紧急情况下先隔离网关。

## 只停用单台设备的计费文本生成

适用于已经按[计费生成指南](../grant/REVIEWED.md)安装可选表的账号库。沿用上一节的私有设备清单和账号管理计划，先核实站点、账号库名与 UUID 完全一致。请勿选用网关库、替换管理计划中的配置或重新部署账号 Worker。普通账号库缺少可选表时，以下检查会失败，不会自动建表。

```bash
"$admin" review-text-access --remote "${args[@]}" < "$list_file"
```

按清单中的位置核对每台设备。报告只读取登记和权限元数据，不读取申请正文或票据。请保护管理员终端、Wrangler 参数和日志。

- `registration` 表示登记状态。`textAccess` 分别用 `notGranted`、`enabled`、`disabled` 表示无许可记录、许可开启和已停用。设备未登记时为 null。
- `enabled` 统计开启的许可，包括已撤销设备或已停用账号下尚未清理的许可。实际调用仍要通过账号、设备、手机审批和网关检查。
- 清单必须覆盖所有开启的许可。若遗漏、清单有未登记设备或查询遇到异常，命令以非零码退出，不提供停用摘要。用 `unlistedEnabled` 排查遗漏。可以略去没有开启许可的设备。
- 仅在核对通过后，取目标条目的 `disableSha256` 作为下方的 `text_review`。摘要绑定账号、设备、登记状态和管理目标，不能与整机撤销摘要或本地演练摘要混用。摘要仅用于核对，仍需 D1 写权限。

**此项停用不可撤回。** 再次开通需要新设备密钥和重新登记。确认只需阻止该账号下该设备的计费文本生成后，在可信交互终端分别输入账号 ID 和设备编号，核对目标并键入本次随机确认短语。

```bash
"$admin" disable-text-access --remote --reviewed "${text_review:?}" "${args[@]}"
"$admin" review-text-access --remote "${args[@]}" < "$list_file"
```

写入前的即时核查有效期为 120 秒。程序校验写入回执并重新读取状态。若断线或结果不明，先单独重跑只读检查，确认该条目显示 `disabled`。设备登记、普通目录访问权限、其他账号、其他设备和登录会话保持原状。已交给供应商的请求仍可能产生费用。设备遗失时另按上一节评估撤销全部路由。

## 停用账号并核对撤销结果

在[远程管理](#远程管理)中先核对 Cloudflare 身份、计划、站点和 D1 UUID。用独立渠道核实目标用户在此站点的账号 ID。**停用后本工具不能重新启用账号。** 如果仅需退出登录，请用[保留账号并退出全部会话](#保留账号并退出全部会话)。

```sh
"$admin" check-account --remote --expect-enabled "${args[@]}"
"$admin" disable --remote "${args[@]}"
```

1. 每次按提示输入同一份完整账号 ID。确认前检查站点、数据库、公开 ID、有效会话数和仍有登记的客户端数。若有疑问，按 Control-C 取消。停用范围包括写入前新建的会话，不限于预查的数量。
2. 工具用计划中的 HTTPS 站点和数据库公钥重新计算账号 ID。确认后执行单条条件更新，再次检查同一公钥、账号启用状态、触发器定义和 120 秒时限。公钥在确认期间变化时不会按旧信息停用。
3. 核对 `disable verified.` 后的 `account=disabled`、`site_key=matched`、`active_sessions=0` 和 `unrevoked_sessions=0`。最后一项包含已过期但尚未清理的记录。若未收到确认或出现错误，先单独执行下方只读命令，核实站点和账号后再决定下一步。不要凭超时判断操作失败或直接重试。

```sh
"$admin" check-account --remote --expect-disabled "${args[@]}"
```

`unrevoked_devices` 仍可能大于零。停用不会删除客户端登记、撤销 Mac 配对、取消邀请或收回已交付的数据。请另行[核查客户端](#按账号核对和撤销云端客户端)并确认网关使用的撤销状态。手机遗失时还需在每台 Mac 上[撤销旧手机](../../docs/devices.md)。仅需更新管理员工具，无需更改 Worker 或 D1 表结构。

## 保留账号并退出全部会话

适用于确定账号公钥仍可信、只需要让用户重新登录的情况。用户自己仍能登录时，也可在 iPhone 上选择「退出所有会话」。若手机丢失或签名密钥可能不再安全，请另行停用账号并在每台 Mac [撤销配对](../../docs/devices.md)。本命令不会撤销 Mac 配对、结束 Codex 任务或收回已经发出的短期网关凭据。

沿用上文已经核实的 `args`。先查状态，核对完整账号 ID、站点、数据库及有效会话数。只有确实需要全部退出时才执行第二条命令。远程写入要求本人在交互终端输入随机确认码。无需任何用户会话凭据。

```sh
"$admin" status --remote "${args[@]}"
"$admin" logout-all --remote "${args[@]}"
```

- 范围是写入时该账号全部有效会话。预查和复查均按站点公钥核实账号 ID。写入条件再次检查账号仍启用、公钥一致、触发器定义、120 秒时限和有效会话数量。数量变化则不执行。即使数量相同，期间新登录替换了旧登录时也会退出新会话。若要只退出指定会话，请用 iPhone 的会话管理。
- 成功示例为 `logout-all verified. revoked_sessions=2 account=enabled approval=none active_sessions=0`。工具逐行核对撤销回执数量并重新查询。原记录保留，旧登录证明不能再创建同一会话。已过期的会话不在本次范围内。
- 手机会在下一次访问受保护的账号接口时发现旧会话失效。用户可以随时重新登录，包括撤销后和复查之间。中断、回执缺失或复查发现有效登录时，请重新查 status 并与用户核实，避免重复退出新会话。
- 本地演练可使用 `logout-all --local`，需已有登录会话，输入与 status 相同。预览包测试会用两个临时账号和独立重建的 Worker 验证旧会话、旧登录证明、另一个用户以及重新登录。若已按源码构建管理工具和账号 Worker，可额外在 Node.js 24、Miniflare 5.20261208.1 和 Wrangler 4.173.1 环境中从源码根目录执行 `node deploy/admin/check-logout.cjs cloud --wrangler`。请将 CARGO_TARGET_DIR 设为包含两个 debug 程序的构建目录，将 NODE_PATH 指向安装了 Miniflare 的 node_modules。脚本只使用临时本地 D1。

## 批量核对注册批准

适用于核对哪些人还可以首次注册、哪些批准已过期，以及发现名单之外的记录。只检查独立站点的账号注册批准。客户端邀请码、Mac 配对、权限申请和已登录会话各自独立。

使用管理员独立保留的申请名单，放在仓库外的私有目录，文件权限设为 0600。首行依次写固定版本、账号站点 HTTPS 地址、D1 UUID 和十进制人数，用单个空格分隔。人数允许 0 至 4096，不加前导零。之后每行一个不重复的完整本站账号 ID，按核对顺序排列。请勿添加空行、姓名或密钥。以下示例只适用于本地演练。

```text
devkey-approvals-v1 https://devkey-accounts.example.org 5af7c798-bbdc-4a71-9a11-d3c2e1b81bd2 1
0000000000000000000000000000000000000000000
```

远程操作前完成上节身份和资源核对。使用实际计划 args，把 list_file 设为实际名单路径。只读查询从标准输入接收名单，在本机匹配。SQL 不含输入名单。Wrangler 会取回数据库中的公开 ID 和时间，工具输出只列位置、状态、时间、摘要和统计。请保护好终端、名单、报告和工具日志。

```sh
"$admin" review-approvals --remote "${args[@]}" <"${list_file:?}"
```

JSON 的 checkedAt、approvedAt、expires 都是 D1 的 Unix 秒数。entries 的 position 从 1 起算，按名单顺序，不计首行。registrationPlan 来自已核对的本地配置，仍需独立确认线上模式。注册关闭时，即便在时间范围内也不能注册。

| state | 如何判断 |
| --- | --- |
| scheduled | 开始时间还没到 |
| pending | 已至开始时间，尚未到期 |
| expired | 已到或超过到期时间 |
| absent | 没有批准记录。可能已完成注册、已撤销或未获批，另查 status 区分是否已注册 |

unlisted 按状态汇总名单外的记录。如果有任何一条，命令打印 JSON 后以非零状态退出。先核对缺失申请，避免只按数量判断。只写人数 0 的首行可检查全站是否已清空。站点或 UUID 不符、结构或时间数据异常、库内超过 4096 条批准时，检查失败且不输出部分报告。

如需撤回一条批准，核实 position 对应的完整 ID，并把该行的 reviewSha256 赋给 pin。在交互终端逐个执行，按提示输入同一 ID 并复核目标后确认。不要从名单重定向输入给远程写命令。

```sh
"$admin" cancel --remote --reviewed "${pin:?}" "${args[@]}"
```

摘要绑定站点、数据库 UUID、计划的注册模式、本地或远程、账号 ID 及两个时间值。摘要不授予权限，也不会因自然到期而失效。若原批准已消耗或时间改变，请重新核对。相同账号在同一秒删除重建且两个时间完全相同时，现有表无法区分这两次记录。普通 cancel 仍可用，只核对本次预查之后的变化。两种撤销都受预查后 120 秒限制。撤销后用 status 和新报告核实结果。

## 批量批准和撤回首次注册

适用于同一独立站点一次邀请 1 至 32 人。只处理名单上的首次注册资格。其他账号、登录会话、云端客户端和 Mac 配对保持原状。每个 ID 都要按[远程管理](#远程管理)核实身份和完整公钥标识。多人试用时，建议先在本地用演练 ID 走完批准和撤回。

沿用[上节名单格式](#批量核对注册批准)，将 list_file 设为绝对路径。文件应由当前用户持有，权限 0600，不能使用符号链接或硬链接。名单外的记录不阻止本次操作。若需要查全站遗漏，先单独运行 review-approvals。**批量计划和执行会把所选公开 ID 传给 Wrangler 和 D1**，它们可能出现在进程参数及日志里。请只在受信任的管理员终端执行。

在同一套 args 下选择环境。下面默认本地演练。远程操作时须先核对线上配置和备份，将 mode 设成 --remote，然后从计划步骤重新开始。批准要求本地计划和实际站点均已启用 approved。撤回可在注册关闭后执行。

```sh
mode=--local
"$admin" plan-approve-list "$mode" --list "${list_file:?}" "${args[@]}"
```

逐行对照 entries 的 position 和原名单。只有全部人员均未注册且没有批准记录或原批准已到期，才可整批批准。已有账号显示 enabled 或 disabled。有人不符合条件时，命令以非零状态退出并返回 ready 为 false、review 为 null。没有自动跳过或续期。需要调整名单时，请另存新名单，重新核对。

当 ready 为 true，核对 action、remote 和 reviewUntil，将 review 的完整值（时间戳、点和 64 位摘要）粘贴到下面 read 的输入。摘要绑定环境、站点、数据库、注册模式、动作、名单顺序和原批准时间。按 D1 时钟自 checkedAt 起 120 秒内有效，不能代替管理权限。远程写入还要在交互终端逐个核对 ID 并手动输入本次随机确认口令。

```sh
read -r pin
"$admin" approve-list "$mode" --reviewed "${pin:?}" --list "${list_file:?}" "${args[@]}"
```

成功时核对 verified、count 和共同到期时间 expires。每人从写入时起有 900 秒在 iPhone 完成首次注册。若要收回尚未使用的名额，单独准备撤回名单。每人必须仍有批准记录，允许尚未生效或已过期的记录。先运行下列计划。

```sh
"$admin" plan-cancel-list "$mode" --list "${list_file:?}" "${args[@]}"
```

再次逐项核对，只使用上一步新的 review 值。

```sh
read -r pin
"$admin" cancel-list "$mode" --reviewed "${pin:?}" --list "${list_file:?}" "${args[@]}"
```

每批用一条有条件的 SQL 执行。确认时有人已经注册、批准时间发生变化、触发器不符或超时，整批不写入。若记录被删除后恢复成完全相同的状态，现有表无法识别这段变化。每次执行前都应重新生成计划。执行后会核对所有回执并复查每一条记录。遇到 Change unconfirmed、网络中断或用户恰好已完成注册，**写入可能已经生效**。先用 status 和 review-approvals 检查原库，再决定是否还需操作。不要自动重试。

## 检查公开 HTTPS 入口

账号 Worker 已部署、域名证书就绪后，在可信电脑上用部署时的完整参数数组 args（包括自定义子域和注册模式）运行。使用预编译工具时，这一步只需 devkey-site、devkey-accounts 和原计划，无需安装 Wrangler 或登录 Cloudflare。

```sh
"$site" check "${args[@]}"
"$admin" check-https --remote "${args[@]}"
```

默认只检查登录和会话列表。首次部署、更改防火墙或遇到手机无法注册、退出等问题时，可改用以下命令一次检查全部 8 条标准账号路由。无需先跑默认检查。

```sh
"$admin" check-https --remote --all-routes "${args[@]}"
```

命令按计划中的账号主机名依次发送 HTTPS POST，请求体均为 `{}`。不读取标准输入，不发送账号、密码、会话或 Cloudflare 凭据。使用系统信任的证书和环境代理设置，拒绝含用户名或密码的代理，不跟随重定向。请求前后都会重新核对本地计划。只对已获授权的站点运行，访问会留下常规请求记录。登录和注册各占用一次共享限额，默认检查只占用一次。

| 路径（按检查顺序） | 预期 HTTP 状态 | 预期正文 |
| --- | --- | --- |
| /v1/session | 400 | Bad login |
| /v1/sessions | 403 | Account or session unavailable |
| /v1/register | 400 | Bad registration |
| /v1/me | 403 | Account or session unavailable |
| /v1/revoke-session | 403 | Account or session unavailable |
| /v1/logout-others | 403 | Account or session unavailable |
| /v1/logout | 403 | Account or session unavailable |
| /v1/logout-all | 403 | Account or session unavailable |

每条响应都必须带有单一的 `Cache-Control: no-store`。成功时显示主机名和前两个状态码，全量检查另显示 `account-routes=8`。意外成功、重定向、额外 Cookie、正文不符或计划变化都会使检查停止。请求失败时会显示首条异常路径。若显示 `Failed account route: /v1/register`，先核对该路径的防火墙规则和 Worker 路由。遇到 429 等限流窗口结束后再查。命令不会自动重试或显示响应正文。

通过只表示这些入口按预期拒绝空请求。空请求不会注册用户、创建会话或撤销设备登录。关闭注册和需批准注册的站点都可通过。继续运行下方的 check-site 核对数据库，按[真机账号验收](../../docs/acceptance.md#按账号注册验收)验证隔离账号。Mac 配对与可选的云端目录、计费审批使用各自的入口，需另行验收。

## 站点检查与备份恢复

两个检查默认只执行一条汇总查询，不读取标准输入中的账号 ID。可选的[逐个核对账号与公钥](#逐个核对账号与公钥)在同一条查询中增加公开注册数据。两种模式都不改变注册模式、账号、批准或会话。终端显示所选站点和数据库标识，成功时再显示数量。检查可能扫描整张表，远程 D1 可能按读取行数计费。请使用与数据库版本匹配的管理工具。

### 上线前核对

若启用[云端审批历史](../../cloud/history/README.md)，请使用同版管理工具。站点检查与管理写入会校验两套可选表、索引和触发器的定义，拒绝不完整的安装及历史表上的额外触发器。恢复检查不接受带历史表的副本。请先在隔离副本中按文档移除历史。

已安装历史表的站点可用 `check-history --local --catalog` 或 `check-history --local --paid`，后接完整计划参数。[核对过期积压](../../cloud/history/README.md#只读检查积压)不返回任何个人记录。退出码表示检查是否成功，监控时还要读取 expired 数量。远程只读检查请使用 --remote。

上面的本地演练已运行 `check-site`。独立站点在补齐迁移后、接入流量前，使用已核实的完整计划参数数组 args。在可信终端核对 Cloudflare 身份、账号域名、D1 名称和 UUID，再选择远程查询。

```sh
"$site" check "${args[@]}"
wrangler whoami
"$admin" check-site --remote "${args[@]}"
```

核对迁移历史、五张业务表、两个索引与三个触发器，检查设备和会话是否存在对应账号、停用账号是否遗留未撤销的会话，以及已注册账号是否残留批准。查到同名但定义不同的触发器也会失败。单账号操作在预查和写入时都重新核对触发器。定义按仓库迁移文本严格对照，除了 CRLF 换行差异，手工重写的等价 SQL 也可能被拒绝。请在隔离副本比对差异，不要为通过检查而修改生产表。

| 汇总项 | 含义 |
| --- | --- |
| accounts | 全部账号，包含已停用账号 |
| disabled | 已停用账号数 |
| sessions | 保留的全部会话记录，包含已撤销或过期的记录 |
| unrevoked_sessions | 未标记撤销的记录数，包含已经过期的会话。单账号 status 的 active_sessions 只统计仍有效的会话 |
| approvals | 尚存的全部注册批准，包含已经过期的记录 |

### 恢复后放行前核对

1. 按[备份恢复演练](../../cloud/PACKAGE.md#备份恢复演练)先隔离恢复环境。保留原库。用备份时的独立清单和备份后停用记录确定预期账号总数、停用总数和保留会话总数。请勿照抄待验库自己报告的数值。若业务仍在写入，备份与查询可能来自不同时间，应按对应快照核对。
2. 恢复到独立数据库并补齐迁移。使用该库自己的计划数组 restore_args，保持注册关闭，不带 `--registration approved`。核对实际 Worker 注册模式和流量隔离状态。核实身份、数据库 UUID 与原库不同，核对账号和公钥并执行外键检查。重放停用记录、撤销全部历史会话且保留摘要、撤销所有历史设备、清空 catalog_grants、更换云端签发密钥（如已启用）、删除所有待注册批准。
   若启用过[团队只读环境](../grant/TEAM.md#恢复团队站点)，关闭团队入口和网关，若为双人模式，在隔离恢复副本先移除 catalog_cosigns 及其触发器，再移除 devkey_cosign_session 索引。两种团队模式都需要移除 catalog_team 及其触发器。即使无活跃设备或团队表为空也要处理，旧 owner 角色可能覆盖将来登记的设备。核对通过后用新资源编号重新分配，禁止重放旧语句。

   若启用过五分钟环境授权，先关闭时段入口并在隔离副本移除 catalog_windows，勿导入旧时段。若启用过一次性登记码，先关闭邀请入口，核实并归档审计资料，在隔离恢复副本中移除可选表 catalog_invites。即使是空表也会阻止恢复检查通过。旧邀请和激活语句不得重新导入。
3. 在任何测试登录之前运行 `check-restore`。以下是**本地演练示例**，假定已恢复两个账号，补记一名停用用户，原快照共三条会话。实际操作时替换三个数值。查远程隔离库时明确选择 `--remote`，并先核对 Wrangler 登录身份。

```sh
"$site" check "${restore_args[@]}"
"$admin" check-restore --local --expect-accounts 2 --expect-disabled 1 --expect-sessions 3 "${restore_args[@]}"
```

4. 上例应返回 `check-restore verified. accounts=2 disabled=1 sessions=3 unrevoked_sessions=0 approvals=0`。三个数值只接受不带前导零的非负十进制整数。任一预期不符、未撤销记录或残留注册批准都会阻止通过。失败时保持隔离，检查原始记录及备份，切勿调低预期数或删除会话行来通过检查。
5. 清单数量相同无法证明每个账号、公钥和会话都正确，也不能判断是否仍有旧登录证明可以重放。按[恢复演练](../../cloud/PACKAGE.md#备份恢复演练)从最后一次接受外部写入起等待超过 180 秒，再在隔离环境用新签名测试可用账号、停用账号和旧会话。核实后方可切换流量。新登录会增加会话，之后使用 check-site 复查。

### 逐个核对账号与公钥

汇总只比较数量。两个人的停用状态对调、同名站点导入了其他公钥，数量仍可能正确。对最多 4096 个账号的站点，使用 **--roster-stdin** 比对独立保存的完整名单。管理员可在开通后确认用户实际完成注册，再记录用户在 iPhone 上核实的账号 ID，单独维护停用记录。不要把待用批准或尚未完成注册的申请算作已注册账号。

- 从已核实的登记记录和停用台账准备名单。恢复时以快照内的账号为准，合并备份后应补记的停用。备份之后新注册但未恢复的账号应单独核查。不要从待验数据库直接生成预期名单。
- 名单是私有管理数据。请在受保护的本机目录保存，仅管理员可读，不要提交到仓库或粘贴到聊天中。文件使用 ASCII 文本，支持 LF 或 CRLF 换行。首行由版本、完整 HTTPS 站点和十进制账号数构成。域名必须与计划完全一致，无末尾斜杠。每个账号一行，状态和 43 字符 ID 间只有一个普通空格。顺序不限，不允许重复、空行、注释或行尾空格。
- 下面是两个虚构账号的格式示例。实际名单必须替换为本站的域名、数量和已核实的账号。

```text
devkey-roster-v1 https://devkey-accounts.example.org 2
enabled zE7OwLWMbZsic8vPfCpwTjpRqQLhBKwwmSEEOpaBuog
disabled 1bGkLN95k-0L6Jeqk5za68Ln6pVOpkJtxarSLRF3DFA
```

以下两条命令在上节的本地恢复库执行。假定准备好的私有文件位于 $HOME/private/devkey-roster.txt。仍须使用独立核实的恢复数量。若改用 --remote，先核实 Cloudflare 账号和实际目标库，并确认允许在本机处理该站点的全部公开注册数据。

```sh
roster="$HOME/private/devkey-roster.txt"
"$admin" check-site --local --roster-stdin "${restore_args[@]}" < "$roster"
"$admin" check-restore --local --roster-stdin --expect-accounts 2 --expect-disabled 1 --expect-sessions 3 "${restore_args[@]}" < "$roster"
```

两项检查都必须正常退出并显示 `roster=verified`。使用该选项时，只能通过重定向或管道提供名单。命令将原有汇总和账号 ID、公开注册公钥、停用状态放在一次只读查询中。使用与 Worker 相同的 P-256 公钥校验和站点专用 ID 算法，在本地逐项核对。预期名单不会进入 SQL。管理命令不打印成员、密钥或数据库原始回复。Wrangler 子进程会在本机处理公开注册数据，需保护日志和终端。该查询不提取会话摘要或设备公钥。

若有任何差异、无效公钥、数据截断、清单不全或超限，核对失败。不要拆成若干小名单分批绕过完整性检查。保持隔离，按管理员记录追查。若站点更大，默认汇总检查仍可使用，但没有逐项核对证据。此功能不能证明手机持有相应私钥、登录通道可达或每条历史会话记录正确。完成恢复检查后再用两部测试手机分别发起全新的登录证明，检查停用和正常账号的结果。

## 验收边界

本地 D1、预编译 Worker 与临时签名模拟手机可验证四人批量批准、选择性撤回两人、其余两人注册、批准消耗、停用及会话隔离。验证包还使用 SQLite 和模拟 Wrangler 验证输入、过期、并发更新、响应丢失及终端确认。远程接口、真实 D1 时钟和权限、边缘规则、iPhone 生物识别及真实跨网登录仍需按[验收清单](../../docs/acceptance.md#按账号注册验收)在独立预发布站点验证。
