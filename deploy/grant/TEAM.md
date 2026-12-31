# 团队共享只读环境

开发预览，默认关闭。以下为本人审批模式。需要另一账号参与时请先读[双人联签模式](#双人联签模式)。每个站点只绑定一个测试环境。适合多位开发者各自通过 iPhone 批准自己的 Codex 客户端查看模型列表。管理员在受控终端维护授权，手机无法设置角色。

| 身份 | 可申请的范围 |
| --- | --- |
| 已注册、未分配 | 无，登录和登记设备都不会授予环境权限 |
| member | 本人被明确分配的设备，可以有多台 |
| owner | 本人所有有效登记设备，含以后登记的设备 |

两种角色互斥，均需本人有效会话和手机签名。owner 不能查看或代批其他人的申请。没有支出升级审批、计费文本、通用代理或 Mac 管理权限。模型列表也可能产生供应商费用。每次申请仅允许领取一次短期凭证，凭证在有效期内可能被多次使用。

## 在隔离站点准备

1. 使用同一提交构建 [devkey-grant 和账号 Worker](https://github.com/ZhichengHuang/DevKey/blob/main/deploy/grant/README.md#站点管理员准备)。准备全新的站点、四份基础迁移、签发密钥和测试池。先关闭签发，注册选 approved 或 closed。按照[实时检查](https://github.com/ZhichengHuang/DevKey/blob/main/edge/LIVE.md)配置专用网关、私有状态服务和账号 D1 索引。只允许此实时网关接受该签发密钥。快照网关无法保证下次请求就拒绝已撤销的令牌。
2. 核实每个人的站点账号和独立的客户端公钥，按普通客户端流程手工登记设备。为每个账号分别保管 profile.json，里面的 owner 字段始终填写**该账号本人**的编号，包括成员。通过独立可信渠道核对账号和设备。不得执行用户提交的 SQL。
3. 以下示例只写本地测试 D1。在私有目录设置 grant 为工具路径、db 为数据库名、config 为私有配置路径。导出并审阅可选表和三个触发器，整套安装一次。安装失败或触发器不完整时保持签发关闭。

```bash
umask 077
"$grant" team-schema > team-schema.sql
wrangler d1 execute "$db" --local --config "$config" --file team-schema.sql
"$grant" inspect < profile.json
```

4. 对照 inspect 的 site、issuer、audience、provider 和 environment，设置 resource 为返回的完整 resource。它绑定站点、网关受众、环境和签发公钥。account 和 device 分别来自核验过的账号和设备登记。下列操作会生成 SQL，检查后才执行。添加返回且只返回预期的一行，检查返回 assigned=1。检查只反映该条分配，设备是否有效仍由服务端判断。

```bash
"$grant" team-add "$resource" "$account" member "$device" < profile.json > add.sql
"$grant" team-check "$resource" "$account" member "$device" < profile.json > check.sql
wrangler d1 execute "$db" --local --config "$config" --file add.sql
wrangler d1 execute "$db" --local --config "$config" --file check.sql
```

仅当需要覆盖该账号的所有设备时，才将命令末尾的 `member "$device"` 换成 `owner`。角色转换先移除该账号旧分配，逐条检查 assigned=0，再重新分配。重复添加、直接修改分配或角色冲突均会报错。

5. 在私有账号 Worker 保留普通模型列表的 GRANT_LIMIT、目标和密钥设置，在现有 vars 中配置以下两项。替换占位符。不要配置 GRANT_ENROLLMENT、GRANT_INVITERS、GRANT_WINDOWS、GRANT_CLIENT_MANAGERS、GRANT_WAG 或 REVIEW_STATE。可选 GRANT_WATCH 仍使用 catalog-test。团队模式不开放邀请、时段、工作负载交换或付费流。

```toml
GRANT_STATE = "catalog-team-test"
GRANT_TEAM = "替换为完整的资源编号"
```

先在隔离环境复测。实际上线前备份并核实 Cloudflare 账号、数据库 UUID、域名、私有绑定和密钥归属。停用先关闭公网网关和签发，保留 GRANT_TEAM 防止切回普通签发。不得将同一数据库和密钥用于其他模式。

## 撤销与验收

```bash
"$grant" team-remove "$resource" "$account" member "$device" < profile.json > remove.sql
wrangler d1 execute "$db" --local --config "$config" --file remove.sql
wrangler d1 execute "$db" --local --config "$config" --file check.sql
```

核对删除返回的行和 assigned=0。移除分配会同步拒绝对应的待审批和已审批未领取申请。已领取的记录保留领取事实，但实时校验所需的批准截止时间被清空。重新分配不会复活旧申请。完成中的上游请求无法保证撤回，已收到的数据无法收回。旧申请在原有 180 秒窗口结束前仍占用设备名额。移除不撤销登录或设备本身，离职还需停用账号和撤销设备。恢复 D1 备份后先重新核对全部分配及失效记录。

按 [本地测试说明](https://github.com/ZhichengHuang/DevKey/blob/main/deploy/grant/README.md) 设置 Node 和 Worker 路径，执行 `node deploy/grant/check.cjs "$ACCOUNTS_DIR" "$EDGE_DIR" --enrollment`。本地使用测试密钥、模拟上游和非 iOS 审批组件。正式验收需要两部真机、两位独立账号和至少三台客户端，验证未分配设备拒绝、同环境隔离、授权前后撤销、重新分配、实时网关拒绝旧凭证和其余成员继续工作。

## 双人联签模式

在一个专用的只读测试站点，可要求**另一位所有者先联签，成员再批准**。例如，为团队测试网关分配一位维护者和一台 Codex 客户端。客户端只登记在成员名下。成员无法独自批准，维护者也拿不到客户端的领取凭据。该模式不能批准文本生成、支出或 Mac 管理操作。

### 站点配置

1. 使用新的账号 D1、签发密钥和专用实时网关，按上文完成四份基础迁移、实时索引、team-schema 和账号登记。保持网关及签发关闭。给成员逐台分配设备，给另一位账号分配 owner。双人模式下 owner 专职联签，不允许以 owner 身份提交自己的读取申请。一份申请只接受首位作出有效决定的 owner。若需要指定唯一审批人，只分配一位 owner。
2. 在测试库保持外键和触发器启用，审阅并安装一次附加结构。下面只操作本地 D1。数据库仍由管理员控制，手机无法修改角色。

```bash
"$grant" team-cosign-schema > cosign.sql
wrangler d1 execute "$db" --local --config "$config" --file cosign.sql
```

3. 按下一节核对独立名单。将上文的 GRANT_STATE 改为 `"catalog-team-dual-test"`，GRANT_TEAM 仍为同一个完整资源编号。只用同版账号 Worker、管理工具及 iPhone 应用。沿用普通团队站点的路由、限流和排除项。联签复用 POST /v1/grants/next 与 /v1/grants/decide。勿向公网开放私有校验服务。
4. 缺少联签表或触发器时无法签发。安装了联签结构的库也会拒绝普通团队模式的签发写入。不要在现有单人审批站点热切换模式、直接删除联签结构或回滚到不识别联签的 Worker。停用时先停止网关和签发，隔离库并轮换密钥。

### 两人操作步骤

1. 管理员将独立核实过的成员设备指纹交给所有者。可用 `"$grant" cloud-pin "$account" "$device" < route.json` 计算，账号参数必须是成员本人。核实原登记和完整路由，勿仅凭本次申请临时提供的指纹放行。
2. 成员运行 `"$grant" request "$dir"` 或使用 Codex 的 request_grant。仅将本次 cg- 完整编号、核对码和任务背景通过可信渠道交给所有者。不共享登录会话、设备密钥、申请目录或领取凭据。完整编号能让本站有权限的所有者查看该笔申请的账号、设备和目标，请勿公开。
3. 所有者在 iPhone 打开独立部署账号的「所有者联签成员申请」。填入 cg- 编号和独立保存的 dc1- 指纹，选择「核对指纹并查找成员申请」。指纹只在手机比对。核实成员账号、客户端、核对码、环境、签发公钥和地址，然后选择「已核对成员，联签读取」和「确认所有者联签」。也可拒绝并二次确认。不会展示其他账号的队列。若正在查看其他会话，先刷新会话返回账号操作。
4. 所有者联签后，成员再在自己的 iPhone 按编号查找原申请，核实后独立签名批准。联签前可能看到待处理数量，但无法打开批准页面。客户端在双签前只会收到等待或拒绝结果。成员使用 `"$grant" wait "$dir" "$gid"` 完成领取和实际读取。gid 和 dir 必须来自原申请。领取凭证只能成功一次，读取可能产生服务商用量。
5. 申请总时限为 180 秒，联签不会延长时限。凭证最晚在成员批准后 60 秒、原申请到期、任一审批会话到期四者中最早的时间失效。所有者拒绝后无法由其他人覆盖。丢失提交回执时请核对成员端状态，避免重复创建申请。

### 停止访问与验证

成员可在领取前撤回自己的批准。所有者可退出联签时使用的会话以取消该会话的所有联签。也可以由管理员移除对应角色或成员的设备分配。联签表通过外键关联所有者角色和会话，删除角色、注销会话或清理到期会话会同步作废对应申请。实时网关随后拒绝旧凭证。已发出的上游请求和已返回的数据无法追回。对单笔申请，管理员还可按原授权编号退役凭证。

在已验证的 Worker 包和隔离测试环境执行 `node deploy/grant/check.cjs "$ACCOUNTS_DIR" "$EDGE_DIR" --cosign`。该测试使用真实编译的 Rust Worker 和本地 D1，所有者使用 Native Shell 无界面测试组件，成员和客户端使用临时密钥，上游为模拟服务。正式部署前需在隔离的 Cloudflare 站点用两部真实 iPhone 核对两个账号、联签前拒绝、领取和实时撤权。

## 核对整份分配名单

适用于专用团队库。管理员从独立审批记录准备 roster.json，最多 128 条分配，文件不超过 32 KiB。site 和 target 来自核实过的 profile.json。每台成员设备写一条，owner 按账号写一条，不要同时列出该账号的设备。空名单写成 `"assignments":[]`。下面的占位符都要替换。

```json
{
  "version": 1,
  "site": "https://accounts.example.org",
  "target": {
    "gateway": "catalog.example.org",
    "provider": "openai",
    "environment": "demo",
    "issuer": "签发公钥"
  },
  "assignments": [
    {"role": "owner", "account": "所有者账号编号"},
    {"role": "member", "account": "成员账号编号", "device": "已登记设备编号"}
  ]
}
```

在可信终端用 `shasum -a 256 roster.json` 核对原始文件的 SHA-256。将独立审核确认的 64 位小写十六进制摘要设为 pin，沿用原先核实的 resource。换行和缩进也参与摘要。以下示例只读本地 D1。请使用私有目录，勿把名单、生成的 SQL 或 Wrangler 回执上传到仓库和公共日志。查询会将账号和设备编号交给所选数据库。

```bash
set -eu
umask 077
"$grant" team-audit "$resource" "$pin" < roster.json > audit.sql
wrangler d1 execute "$db" --local --config "$config" --file audit.sql --json > result.json
"$grant" team-verify "$resource" "$pin" < result.json
```

核对成功会显示分配条数。核对失败时检查 result.json 中的汇总项，不要放行。结果应来自刚才选定的可信 Wrangler 进程，回执无签名，无法证明数据库身份。工具拒绝超过 120 秒或本机时钟之后超过 5 秒的结果。名单、数据库或权限发生变化后必须再查。

| 字段 | 预期 | 检查内容 |
| --- | --- | --- |
| schema_ok | 1 | 同版团队表和三个触发器定义完整，没有额外团队或申请表触发器 |
| missing | 0 | 预期名单缺少的分配 |
| unexpected | 0 | 库中额外的分配，包括其他资源的记录 |
| inactive | 0 | 账号缺失或停用，或被分配的成员设备已撤销、缺失或与账号共用公钥 |
| outside_roster | 0 | 名单以外仍在有效期的待批申请或授权 |

该核对只检查一个时间点的分配。owner 范围内新增的设备不会改变分配条数，仍需用 devkey-accounts 逐账号复核设备。提交、决定和领取凭证时，团队模式会在数据库写入中重新检查表和触发器。若结构异常，team-add、team-remove 和 team-check 也可能没有返回行。**无返回行不能当成已撤销**。先关闭网关和签发，隔离排查。旧版工具生成的语句不含这些检查，升级后重新生成。

## 按账号移除团队权限

用于一个专属团队站点。例如成员在三台开发机上登记了客户端，离开项目时可一次移除这三条分配，保留其他成员。移除 owner 会取消该账号在该资源上的所有者权限。双人模式还会作废**由这个所有者联签**的申请和授权。其他成员的设备分配不受影响。

这项操作**不会停用账号、退出登录、撤销设备登记、变更 Mac 权限或追回已返回的数据**。员工离职还要按账号管理指南处理其他访问。需要立即中止访问时先关闭签发和网关，勿依赖一次本地查询。仅适用于启用了实时网关校验的专用测试站点。

### 先只读预检

1. 从上节准备已独立核实的移除前完整名单 roster.json 和它的摘要 pin。另备一份仅删除该账号所有分配的 after.json，独立审阅后将其文件摘要设为 after_pin。两份都要保留。确认本次账号的完整编号 account、完整 resource、站点、数据库 UUID 和审批模式。本人审批选 single，所有者联签选 dual。
2. 以下为本地 D1 演练。沿用本页开头的 grant、db、config。在新的私有目录下操作，避免覆盖旧回执。用同一版命令行工具生成语句和核对结果。只有管理员能执行 SQL，请勿将数据库凭据交给 Agent。

```bash
set -eu
umask 077
policy=single
"$grant" team-impact "$resource" "$pin" "$account" "$policy" < roster.json > impact.sql
wrangler d1 execute "$db" --local --config "$config" --file impact.sql --json > impact.json
```

3. 在私有终端核对 impact.json。只接受成功且恰好一行的结果。核对 resource、roster_sha256、account、policy、observed 和以下字段。没有结果、账号不在名单内、触发器或外键异常、审批模式不符、其他资源混用、任意一台设备被替换时都应停止排查。

| 字段 | 含义 |
| --- | --- |
| removing | 将移除的分配数。成员按设备计，owner 计一条 |
| other_owners | 名单中其他 owner 的数量，不代表这些人当前能审批。双人模式剩零位时无人可联签 |
| own_pending、own_approved、own_collected | 本账号分配范围内尚未到期的待批、已批未领取、已领取记录数 |
| endorsed_pending、endorsed_approved、endorsed_collected | 该所有者联签的成员申请在相应阶段的数量，单人模式均为零 |

统计只按记录状态和期限汇总，无法证明此时凭据可用。预检后申请状态还会变化。移除针对该账号的全部已核实分配，也会处理执行前刚签发的对应授权。

### 移除和核对回执

只有确认影响、备份和账号都正确时才生成下一条语句。审阅 offboard.sql。执行时会在同一条 DELETE 内重新核对**全站完整分配集合**、审批模式、表、触发器和外键开关。任一检查失败会报错或返回零行。SQL 从生成起有效 120 秒，容许数据库时钟最多落后五秒。在时限内恢复相同名单后可能再次生效，切勿重复执行。

```bash
"$grant" team-offboard "$resource" "$pin" "$account" "$policy" < roster.json > offboard.sql
wrangler d1 execute "$db" --local --config "$config" --file offboard.sql --json > removed.json
"$grant" team-verify-offboard "$resource" "$pin" "$account" "$policy" removed.json < roster.json
```

用原名单核对 removed.json。该文件必须是当前用户独占的普通文件，不能是符号链接或硬链接，最多 128 KiB。命令逐项复核资源、账号、审批模式、名单摘要、分配数和完整设备集合，拒绝缺行、重复行、替换设备、混用时间和超过 120 秒的回执。只有看到 Matched team removal receipt 且条数与预检一致时，才能认为回执中的分配与计划相符。回执没有签名，无法证明数据库身份或此后的状态。

最后用**移除后的独立名单**复查数据库。即使上一步中断或回执丢失，也先只读核对，不要重试删除。若使用了 set -e，请在新终端重新核对变量和路径。

```bash
"$grant" team-audit "$resource" "$after_pin" < after.json > after.sql
wrangler d1 execute "$db" --local --config "$config" --file after.sql --json > after-result.json
"$grant" team-verify "$resource" "$after_pin" < after-result.json
```

核实余下分配和实时网关对旧凭据的拒绝结果。未过期且未撤销的会话仍有效，其他未被作废的联签可能继续有效。验收覆盖单人模式下一个账号的多设备同时移除，以及双人模式下联签人重新加入后原凭据仍被拒绝。自动测试使用本地 D1 和模拟上游，实际站点还需核对 Cloudflare 执行回执、两台设备及真实网关。

## 恢复团队站点

1. 关闭网关、签发、注册和外部访问。只在隔离恢复副本操作，保留原库及审计资料。按同版账号管理指南撤销历史设备与会话，清空旧申请，在双人模式的隔离副本中先移除 catalog_cosigns 表及其触发器，再移除 devkey_cosign_session 索引，最后移除 catalog_team 及其触发器。即使表为空，devkey-accounts check-restore 也会拒绝放行。
2. 完成账号恢复检查并核对独立账号清单。轮换签发密钥，更新实时状态服务和网关的受信公钥，重新核对新的 resource。勿复用原分配表、原分配 SQL 或旧摘要。
3. 从 team-schema 建空表，双人模式再安装 team-cosign-schema，先以新目标的空名单核对。用新设备重新登记，按最新的独立审批记录逐条分配，再核对完整名单。隔离验证旧凭证拒绝、撤销生效和其他成员的正常审批后才能重新开放。
