# 团队共享只读环境

开发预览，默认关闭。每个站点只绑定一个测试环境。适合多位开发者各自通过 iPhone 批准自己的 Codex 客户端查看模型列表。管理员在受控终端维护授权，手机无法设置角色。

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
