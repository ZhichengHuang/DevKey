# 管理独立站点的账号与数据库

`devkey-accounts` 是供站点管理员在可信终端使用的 Rust 命令。可执行[站点检查与备份恢复核对](#站点检查与备份恢复)，也可给一个核实过身份的新用户开通 15 分钟注册窗口、收回尚未使用的批准，或在手机遗失时停用原账号。命令调用 Wrangler 的 D1 接口，没有新增公网管理路径。不要把它配置成 Codex MCP 服务或放进面向用户的 Worker。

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
example_id="$(printf '%043d' 0)"
printf '%s\n' "$example_id" | "$admin" status --local "${trial[@]}"
printf '%s\n' "$example_id" | "$admin" approve --local "${trial[@]}"
printf '%s\n' "$example_id" | "$admin" cancel --local "${trial[@]}"
```

新库的五个汇总值应全部为 0。后续单账号操作依次应为 unregistered 且 approval=none、approval=pending 并显示剩余秒数、approval=none。相同计划下 Wrangler 默认把本地状态放在 accounts/.wrangler/state。请勿把演练目录或示例 ID 用于真实账号。单独指定过 --persist-to 的实例与此演练使用的本地存储不同。

## 远程管理

1. 按[按设备生成配置](../README.md#按设备生成配置)建立真实私有计划。初次部署保持注册关闭，核对 D1 迁移至 0003、三个触发器和备份。使用 `wrangler whoami` 与控制台独立核对 Cloudflare 账号、数据库名称及完整 UUID。使用所需最小权限。不要发送凭据给他人。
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
| status | 已核实 ID | 输出账号状态、注册批准剩余时间或过期标记、有效会话数 |
| approve | approved 模式中尚未注册且无有效批准 | 从 D1 写入时起允许首次注册 900 秒。有效批准不能续时。用户点击「注册并登录」，成功后批准由触发器消耗 |
| cancel | 仍有未使用的批准或已过期记录 | 只移除预查所见到期时间匹配的记录。如果用户已注册，先查状态，再决定是否停用 |
| disable | enabled | 将该账号设为 disabled，数据库触发器撤销它的现有会话。核实有效会话为 0。其他账号不受影响 |

站点关闭注册后，保留关闭模式的计划参数即可执行 status、cancel、disable。关闭注册不会删除待用批准。该工具不接受 open 模式。若注册刚好在批准与复查之间完成，工具可能报告未确认，此时以重新查询及用户实际登录结果为准。

公开 ID 在操作期间会出现在本机 Wrangler 子进程的 SQL 参数中，也可能出现在数据库侧审计、工具日志或终端回显。避免共享终端和录屏，勿把原始输出提交到公共仓库。管理员命令不会读取手机私钥。数据库管理权限仍由 Cloudflare 账户控制。

## 站点检查与备份恢复

两个检查都只执行一条汇总查询，不读取标准输入中的账号 ID，不改变注册模式，不操作账号、批准或会话。终端显示所选站点和数据库标识，成功时再显示数量。检查可能扫描整张表，远程 D1 可能按读取行数计费。请使用与数据库版本匹配的管理工具。

### 上线前核对

上面的本地演练已运行 `check-site`。独立站点在补齐迁移后、接入流量前，使用已核实的完整计划参数数组 args。在可信终端核对 Cloudflare 身份、账号域名、D1 名称和 UUID，再选择远程查询。

```sh
"$site" check "${args[@]}"
wrangler whoami
"$admin" check-site --remote "${args[@]}"
```

核对迁移历史、四张业务表、两个索引与三个触发器，检查设备和会话是否存在对应账号、停用账号是否遗留未撤销的会话，以及已注册账号是否残留批准。查到同名但定义不同的触发器也会失败。单账号操作在预查和写入时都重新核对触发器。定义按仓库迁移文本严格对照，除了 CRLF 换行差异，手工重写的等价 SQL 也可能被拒绝。请在隔离副本比对差异，不要为通过检查而修改生产表。

| 汇总项 | 含义 |
| --- | --- |
| accounts | 全部账号，包含已停用账号 |
| disabled | 已停用账号数 |
| sessions | 保留的全部会话记录，包含已撤销或过期的记录 |
| unrevoked_sessions | 未标记撤销的记录数，包含已经过期的会话。单账号 status 的 active_sessions 只统计仍有效的会话 |
| approvals | 尚存的全部注册批准，包含已经过期的记录 |

### 恢复后放行前核对

1. 按[备份恢复演练](../../cloud/PACKAGE.md#备份恢复演练)先隔离恢复环境。保留原库。用备份时的独立清单和备份后停用记录确定预期账号总数、停用总数和保留会话总数。请勿照抄待验库自己报告的数值。若业务仍在写入，备份与查询可能来自不同时间，应按对应快照核对。
2. 恢复到独立数据库并补齐迁移。使用该库自己的计划数组 restore_args，保持注册关闭，不带 `--registration approved`。核对实际 Worker 注册模式和流量隔离状态。核实身份、数据库 UUID 与原库不同，核对账号和公钥并执行外键检查。重放停用记录、撤销全部历史会话且保留摘要、删除所有待注册批准。
3. 在任何测试登录之前运行 `check-restore`。以下是**本地演练示例**，假定已恢复两个账号，补记一名停用用户，原快照共三条会话。实际操作时替换三个数值。查远程隔离库时明确选择 `--remote`，并先核对 Wrangler 登录身份。

```sh
"$site" check "${restore_args[@]}"
"$admin" check-restore --local --expect-accounts 2 --expect-disabled 1 --expect-sessions 3 "${restore_args[@]}"
```

4. 上例应返回 `check-restore verified. accounts=2 disabled=1 sessions=3 unrevoked_sessions=0 approvals=0`。三个数值只接受不带前导零的非负十进制整数。任一预期不符、未撤销记录或残留注册批准都会阻止通过。失败时保持隔离，检查原始记录及备份，切勿调低预期数或删除会话行来通过检查。
5. 清单数量相同无法证明每个账号、公钥和会话都正确，也不能判断是否仍有旧登录证明可以重放。按[恢复演练](../../cloud/PACKAGE.md#备份恢复演练)从最后一次接受外部写入起等待超过 180 秒，再在隔离环境用新签名测试可用账号、停用账号和旧会话。核实后方可切换流量。新登录会增加会话，之后使用 check-site 复查。

## 验收边界

本地 D1、预编译 Worker 与临时签名模拟手机可验证两人注册、批准消耗、停用及会话隔离。验证包还使用 SQLite 和模拟 Wrangler 验证输入、过期、并发更新、响应丢失及终端确认。远程接口、真实 D1 时钟和权限、边缘规则、iPhone 生物识别及真实跨网登录仍需按[验收清单](../../docs/acceptance.md#按账号注册验收)在独立预发布站点验证。
