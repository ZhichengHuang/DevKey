# 向多个目标分步同步一个测试字段

Mac 的 `vault sync-run` 支持 2 到 8 个不同目标。每条 `send` 只发送一次，必须由操作者重新核对并确认。一次任务使用一个专用 1Password 条目的一个隐藏字段。可以组合本人私有仓库和现有 Worker，也可以使用同类目标。暂不支持组织仓库、Bitwarden、批量自动执行、跨项目续办或 iPhone 代签同步。

**只用虚构值和自己控制的隔离测试资源。** 写入的仓库密钥可能被工作流使用。更新 Worker 可能立即发布新版本并影响全部流量。不要对生产、公开仓库、DevKey 账号服务或网关试验。开始前备好独立恢复方案。若只是要检查映射，请用[离线检查](destinations.md)。

## 无账号验收

在源码根目录执行以下测试。它们用模拟目的地、虚构条目和一次性项目目录测试并发、崩溃、丢失回执、版本变化、进度损坏和拒绝非交互操作。测试输出中的 ignored 是由父测试单独启动的子进程入口。

```sh
cargo test --locked --manifest-path devkey/Cargo.toml sync_run
```

## 先检查全部目标

按 [GitHub 准备步骤](github-sync.md#准备) 和 [Worker 准备步骤](worker-sync.md#前提)核实官方客户端、本人登录、仓库数字 ID、gh 文件摘要、测试 Worker 的账号与脚本 tag。沿用两篇文档中的变量，另将测试脚本名记为 worker。Cloudflare 的短期受限令牌只在本机隐藏提示中输入，预检与发送时分别提供，用完撤销。不要把令牌或字段值放进参数、配置、环境、日志或聊天。名称和 ID 会出现在进程列表与历史中。请使用普通用户可信 Mac 本地终端，避免共享、录屏、远程控制和重定向。

在自己拥有、其他用户不可写的临时项目中使用如下 shipkey.json，把两个目标改为实际测试名称。把 `.devkey-sync*.json` 加入该项目的 Git 忽略规则，避免同步到云盘或打包。

```json
{
  "project": "demo",
  "vault": "Demo Vault",
  "providers": {"Test Provider": {"fields": ["KEY_NAME"]}},
  "targets": {
    "github": {"owner/repository": {"GH_ALIAS": "KEY_NAME"}},
    "cloudflare": {"demo-worker": {"CF_ALIAS": "KEY_NAME"}}
  }
}
```

以下 bash 或 zsh 示例假设 GitHub 尚无 GH_ALIAS，Worker 已有可替换的 CF_ALIAS。请先按单目标文档分别执行 check。每组以 --github 或 --worker 开头，紧接 create 或 replace。每个仓库或脚本只能选一次，多个仓库须使用同一份 gh。

```bash
scope=(dev KEY_NAME "$account" "$vault_id" "$item_id"
  --github create "$repo" "$repo_id" GH_ALIAS "$gh_sha"
  --worker replace "$worker" "$cf_account" "$script_tag" CF_ALIAS)
"$helper" vault sync-run start "${scope[@]}"
"$helper" vault sync-run status
```

start 会联系服务核对元数据，检查每个动作与目标现状是否匹配，并复核来源版本。此步不读取字段值，不提交远程写入。所有检查通过后才在项目生成权限为 0600 的 .devkey-sync.json。保留原参数和顺序。记录含任务 UUID、操作、进度及项目、参数、来源身份与目标元数据的摘要，不保存令牌、字段值或字段值摘要。公开元数据仍可能被猜测，勿分享记录。

## 每次只推进一步

从 status 的 run 手工核对任务 UUID 并赋给 run 变量。next 从 1 开始。下面每行都应单独执行，先检查上一条结果，再决定是否继续。每次 send 复查当前目标与来源，两次确认分别允许读取完整测试条目和提交一个字段。取消确认后用 status 检查进度。

```bash
"$helper" vault sync-run send "$run" 1 "${scope[@]}"
"$helper" vault sync-run status
```

仅在第一项目标已确认、next 为 2 且准备好发布测试 Worker 时继续。

```bash
"$helper" vault sync-run send "$run" 2 "${scope[@]}"
"$helper" vault sync-run status
```

status 仅查看本地记录。metadata-confirmed 表示提交时已取得预期响应并通过远端元数据复查。两个服务都无法读回实际密钥，valuesVerified 始终为 false。其他目标之后的变动不会被本步发现。请分别在受控测试环境验证实际功能，不要回显值。确认 complete 为 true 后执行 `"$helper" vault sync-run archive "$run"`。它会保留 .devkey-sync-任务UUID.json，已有同名文件时拒绝覆盖。随后按各服务的测试计划清理测试资源。

## 中断或结果不明

- 重新打开终端后在原项目运行 status。只有 next 指向对应序号且状态明确时，才可用相同参数继续。切勿用脚本重试。项目、配置、来源用户、条目版本或当前目标不匹配时停止。未归档期间该目录中的单目标写操作也会被拒绝，仍可 check。
- 每次发送前先写入待确认状态。进程崩溃、返回丢失、远端核对失败都有可能留下 uncertain 为 true 和 next 为空。即使请求可能没有送达，也不得直接重发。先查服务端历史、部署和本地记录，逐个目标核实或手工恢复。记录丢失、损坏或写盘失败时同样处理。不要删除记录或复制旧版本来解锁。
- 确需结束未完成任务时，在独立核实所有受影响的目标后运行 `"$helper" vault sync-run abandon "$run"`，按提示手工输入 ABANDON 加空格和任务 UUID。只归档本地记录，已经写入的值和部署不会回滚。重新开始前按当前实际状态重新选择动作。
- 目录锁与校验和只能协调同一项目内遵守协议的客户端并检测意外损坏。无法防范同用户恶意篡改、删除或恢复记录，亦无法阻止另一项目或其他客户端并发修改远端。服务不提供跨目标事务或条件更新保证。
