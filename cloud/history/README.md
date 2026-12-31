# 可选的云端审批历史

默认关闭。每个站点可以单独为模型列表和计费生成开启记录。只适用于已配置对应审批功能的独立部署。此功能不申请权限、不启用付费通道，也不追溯已有决定。

## 记录范围与隐私

- 账户本人首次将待审申请改为批准或拒绝时，同一笔数据库更新触发记录。该账号的其他有效登录也能读取。撤销某个登录只取消它的查询权限，不删除该账号的历史。
- 每类表存储完整的本站账号 ID、账号内序号、服务器 UTC 秒、决定以及申请和客户端编号的前 12 个字符。这些信息可关联到账号与活动时间。启用前应告知用户、限制 D1 和备份访问并明确保留期限。历史表不复制正文、凭据、签名或会话标识。原业务表与备份各自的保留要求仍适用。
- 每个账号每类至多 48 条，读取限最近 7 天。写入时清理该账号该类的旧记录，账号停用时删除两类记录。**长时间没有新决定时，过期行仍可能留在数据库中**。需要定时清理时，通过运维任务对已安装的表分别执行下方删除命令。删除不影响历史备份或时间点恢复副本。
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
