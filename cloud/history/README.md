# 可选的云端审批历史

默认关闭。每个站点可以单独为模型列表和计费生成开启记录。只适用于已配置对应审批功能的独立部署。此功能不申请权限、不启用付费通道，也不追溯已有决定。

## 记录范围与隐私

- 账户本人首次将待审申请改为批准或拒绝时，同一笔数据库更新触发记录。该账号的其他有效登录也能读取。撤销某个登录只取消它的查询权限，不删除该账号的历史。
- 每类表存储完整的本站账号 ID、账号内序号、服务器 UTC 秒、决定以及申请和客户端编号的前 12 个字符。这些信息可关联到账号与活动时间。启用前应告知用户、限制 D1 和备份访问并明确保留期限。历史表不复制正文、凭据、签名或会话标识。原业务表与备份各自的保留要求仍适用。
- 每个账号每类至多 48 条，读取限最近 7 天。写入时清理该账号该类的旧记录，账号停用时删除两类记录。**长时间没有新决定时，过期行仍可能留在数据库中**。可按下文启用定时清理或手动删除。删除不影响历史备份或时间点恢复副本。
- 后续撤回、领取、执行、复核和扣费不会改写这条决定。此表不能证明最终结果，也无法防止数据库管理员修改记录。请用[实时回执](../README.md#核对尚未领取的批准)和服务商账单核对。

## 安装与验证

先备份并在无生产数据的本地实例验证。使用同一版本的账号 Worker、devkey-accounts 和 iPhone 客户端。旧版管理工具会拒绝未识别的触发器。脚本位于源码 cloud/history 或完整预览包 source/cloud/history，不在独立 Worker 压缩包中。默认四个迁移保持不变。

在源码 cloud 目录中，先按[账号部署说明](../README.md)运行至 0004。确认对应队列可用。下列命令都使用本地 DB 绑定，与本地 Worker 共用配置。每类脚本只安装一次。计费队列需已按[计费审批说明](../../deploy/grant/REVIEWED.md)单独安装 review-schema.sql。

```sh
wrangler d1 execute DB --local --config wrangler.local.toml --file history/catalog.sql
# 仅在另行启用计费审批且需要其历史时执行
wrangler d1 execute DB --local --config wrangler.local.toml --file history/paid.sql
```

远程试用前确认账号、数据库与配置路径，在维护窗口把所需命令的 --local 换为 --remote，将配置改为目标账号服务的 wrangler.toml，保留脚本的正确路径。不要直接在生产库试装。安装不完整或写入失败可能阻断审批。先运行[站点检查](../../deploy/admin/README.md#站点检查与备份恢复)，再在隔离测试站点完成以下核对。

1. 用测试账号拒绝一条模型列表申请，重新登录，在[本站审批历史](../../docs/bridge.md#在-iphone-查看本站审批历史)中核对时间和两段短编号。换另一账号查询，确认无法读取前者的记录。
2. 已配置计费队列的测试站点可同样拒绝一笔测试申请，无需批准消费。未启用的队列应提示无法核实，已启用但无记录的队列应显示空页。退出、后台切换和网络超时后核对页面行为。
3. 两类查询分别复用 POST /v1/grants/next 和 /v1/streams/next 以及原有访问和限流配置。每页最多 8 条，按序号从新到旧读取，连续翻页期间若有新决定或过期清理，重新读取首页可刷新范围。

## 让闲置账号的历史按时清理

默认关闭。启用历史表后，如果不再有新决定，读接口仍然只返回最近 7 天的内容。要主动删除过期记录，可为**账号 Worker** 单独启用以下任务。此操作会删除指定队列中所有用户的过期记录，先在隔离数据库上验证。

1. 在实际运行的账号 Worker 配置中，将以下设置合并到已有的表中。请保留 devkey-site 生成的管理计划原件，单独维护审批服务的运行配置。逐项核对两份配置的域名、DB 绑定与 D1 UUID 一致。设置不需要签发密钥，也不会启用新的审批队列。
2. 选择和已安装历史表一致的范围。只处理模型列表用 `expired-catalog`，只处理计费生成用 `expired-paid`，两类都处理用 `expired-both`。示例适用于只处理模型列表并且尚未设置其他定时任务的服务。

```toml
[vars]
HISTORY_CLEANUP = "expired-catalog"

[triggers]
crons = ["17 * * * *"]
```

3. **已有计费清理时保留原来的每分钟任务**。在原来的 [triggers] 中使用 `crons = ["* * * * *", "17 * * * *"]`，其他已有任务也逐项保留。不要修改 REVIEW_CLEANUP。不要在网关上设置历史清理。
4. 先在实际构建目录运行 `wrangler deploy --dry-run --config wrangler.toml`，再按站点的部署流程更新测试 Worker。检查 Cloudflare 的定时事件执行结果，配合下方只读命令核对数据库。定时事件失败会报告错误，不含账号、密钥或数据库行。
5. 关闭时将 HISTORY_CLEANUP 设为 `off`，移除专属的每小时任务，保留原有其他任务。确认生效后再卸载历史表。停用清理本身不会停止记录新决定。

每小时 UTC 第 17 分钟，每个选中队列按时间从早到晚最多删除 500 条。由 D1 当前时间判断是否已满 7 天，调用者提供的时间无效。两个队列共用一次事务，选中的表、索引或触发器不完整或定义不匹配时均不删除。意外的配置值会使本次任务失败。任务不会删除待审申请、会话或账单。

**保留上限**　每小时任务可能有延迟。高流量、任务失败或长期停用会产生积压，不能保证恰好满 7 天就物理删除。出现积压时先检查配置和触发器，必要时按下文手工清理。时间点恢复和备份需另外管理。

### 只读检查积压

按[管理工具说明](../../deploy/admin/README.md#本地演练)准备相同版本的 devkey-accounts 和指向相同数据库的管理计划。示例使用本地演练的 admin 和 trial 参数，只运行已安装的队列。远程检查使用 --remote 和对应站点的完整计划参数。

```bash
"$admin" check-history --local --catalog "${trial[@]}"
"$admin" check-history --local --paid "${trial[@]}"
```

工具只读所选队列的结构和过期数量，按索引最多查 501 条。输出 `expired=0` 代表此刻没有过期记录，`expired=501+` 代表至少 501 条。非零数量也能成功完成检查，监控时请核对输出。缺表、结构异常、计划被改动或查询失败会返回非零退出码，不能按无积压处理。该命令不会检查 Cloudflare 的定时设置，查到零也不能证明定时任务在运行。

### 在本地验证定时事件

使用 Wrangler 4.173.1 和不含真实数据的本地 D1。将运行配置 history.toml 放在管理计划的 accounts 目录内，与管理配置使用相同的本地状态目录、数据库名称和 UUID。确认它指向同版构建的 build/index.js。仅在本地测试中启用定时事件调试入口。

```bash
wrangler dev --local --config history.toml --ip 127.0.0.1 --port 8989 --test-scheduled
```

另一终端先运行上方的只读检查。触发一次清理，停止本地 Worker 后再核对积压。

```sh
curl --noproxy '*' -fsS -G --data-urlencode 'cron=17 * * * *' http://127.0.0.1:8989/__scheduled
```

从完整源码自动演练时，使用 Node.js 24 和 miniflare@5.20261208.1，确保 Node 可加载该依赖。从仓库根目录执行 `node cloud/check-history-cleanup.cjs cloud`，最后的路径参数也可以指向解压后的独立账号 Worker。测试在临时 D1 写入虚构数据并运行定时任务，不连接站点。

## 清理与退出

只清除已过期行，按已安装的表选用。

```sh
wrangler d1 execute DB --local --config wrangler.local.toml --command "DELETE FROM decision_catalog WHERE recorded<=unixepoch()-604800"
wrangler d1 execute DB --local --config wrangler.local.toml --command "DELETE FROM decision_paid WHERE recorded<=unixepoch()-604800"
```

**以下操作将永久删除所选队列在该库中所有账号的历史**。先确认目标和数据处置要求，暂停相关流量，按需执行。仅回滚 Worker 不会停止数据库触发器。卸载后重新检查站点，确认原队列和审批仍可用。恢复到另一站点之前也需在隔离副本上移除历史，check-restore 会拒绝仍带历史表的副本。

```sh
wrangler d1 execute DB --local --config wrangler.local.toml --file history/remove-catalog.sql
wrangler d1 execute DB --local --config wrangler.local.toml --file history/remove-paid.sql
```
