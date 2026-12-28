# 从 1Password 同步一个字段到现有 Worker

`vault sync-worker` 在 Mac 普通用户终端中操作已登记的 Cloudflare Worker。只在自己控制的隔离测试账号、测试 Worker 和专用测试库中试用。**新建和替换密钥可能立刻发布新版本、影响整个 Worker 的流量。** 具备访问权限的代码可以使用该值。不要选择生产 Worker、DevKey 的账号服务或网关，也不要使用真实业务密钥。此功能尚未在已登录的 Mac 和真实 Cloudflare 服务上验收。

如果只需检查映射，请使用[离线名称核对](destinations.md)，无需 Cloudflare API 令牌。GitHub Actions 使用[独立同步入口](github-sync.md)。需要留存回执时，请在写入前改用[单目标同步与历史](sync-run.md#单目标同步与历史)。下方直接写入命令不会生成任务记录。多个目标可用[分步同步](sync-run.md)。

[已绑定环境的 Worker](scan.md#分开配置多个-worker-环境)只能使用配置指定的来源环境。比如 demo-live 绑定 prod 时，用 dev 请求 check、create、replace 都会在访问密钥库或 Worker 前停止。分步同步也使用这一检查。直接使用其他工具仍需自行控制作用范围。

同名脚本跨账号部署时，可先在本地[绑定账号和脚本](scan.md#绑定-worker-的账号和脚本)。一旦正式配置含该 Worker 的绑定，check、create、replace 和带 --record 的同步均会先检查原有参数中的账号和脚本 tag。无需追加参数。若二者不匹配，命令在打开客户端、索取令牌或创建回执之前终止。匹配后仍会独立核实远端服务身份、部署版本和绑定。未绑定的目标仍沿用原流程。

## 前提

- 已核实的 Apple Silicon Mac 辅助程序与官方 1Password CLI。按[新建测试条目](op-create.md)准备 Demo Vault 的 Test Provider、分区 demo-dev、字段 KEY_NAME，只使用虚构值。沿用 helper、account、vault_id 三个变量。另在官方客户端核实并记下条目 ID 为 item_id。条目遵守[单字段限制](op-replace.md#适用范围)。
- 一台已部署、无外部访问者的测试 Worker。核对当前脚本代码、日志、路由、协作者、自动部署及测试期间的访问权限，确保能手工恢复。程序无法判断 Worker 是否公开或是否属于生产环境。
- 从可信的 Cloudflare 账号记录核实账号 ID 与脚本 tag，分别记为 cf_account 和 script_tag。两者都是 32 位小写十六进制。脚本 tag 是 Cloudflare 服务元数据的 default_environment.script.tag，区别于脚本名、版本 UUID 和部署 UUID。可通过已授权的只读 API 客户端，在对应账号的 workers/services/脚本名 查询。不要将整个响应或令牌发给他人。
- 使用短期、仅授权目标测试资源的 Cloudflare API Token。需要读取 Worker 服务、版本、部署和密钥名称。提交还需写入 Worker 密钥。优先使用单脚本权限。无法限制到测试范围时请停止。命令不会创建、更新或撤销令牌。只在可信本地终端的隐藏提示中输入，不要放入参数、环境变量、配置或聊天。用完后在 Cloudflare 端撤销。终端检测无法防止远程控制或录屏。
- 在自己拥有且已审查的临时项目目录中准备正式 shipkey.json。把以下 demo-worker 改成已有测试 Worker 的准确名称，命令中也保持一致。账号 ID、tag、字段名和条目 ID 可见于命令历史和进程参数。

```json
{
  "project": "demo",
  "vault": "Demo Vault",
  "providers": {"Test Provider": {"fields": ["KEY_NAME"]}},
  "targets": {"cloudflare": {"demo-worker": {"ALIAS": "KEY_NAME"}}}
}
```

## 先做只读检查

```sh
"$helper" vault sync-worker check dev demo-worker "$cf_account" "$script_tag" ALIAS KEY_NAME "$account" "$vault_id" "$item_id"
```

此命令连接 Cloudflare 和 1Password。检查配置、账号路径、服务名、脚本 tag、部署、版本、绑定、密钥清单和条目身份。版本元数据可能包含普通变量配置，程序不会输出这些内容。不会读取 1Password 隐藏值，也不能确认条目内部结构。报告中 exists 表示密钥名称已存在，valuesVerified 始终为 false。

以下任一情况会阻止提交。

- 服务不存在、名称或 tag 不符、重定向、响应不完整，或 API 的格式不符合预期。
- 当前部署由多个版本分担流量、单一版本未占 100%、最近版本尚未部署或已经回滚至较早版本。
- 存在同名普通绑定、仅大小写不同的冲突、密钥清单存在其他类型，或当前版本的 secret_text 绑定与密钥名称清单不一致。
- 项目被另一个 DevKey 操作锁定，确认期间配置、条目内容或已检查的部署状态变化。

## 明确选择一次操作

只在 exists 为 false、当前测试 Worker 确实允许发布新版本时，才运行以下命令。

```sh
"$helper" vault sync-worker create dev demo-worker "$cf_account" "$script_tag" ALIAS KEY_NAME "$account" "$vault_id" "$item_id"
```

1. 在本地核对账号、脚本、tag、密钥名和来源。按提示输入 REVIEW、条目 ID 后六位和版本号，授权读取两次完整的专用测试条目。
2. 再次核对目标和正在提供服务的部署、版本编号。只有愿意立即影响这个测试 Worker 时才输入包含 PUBLISH、操作、脚本名、字段名和 tag 末八位的完整确认词。输入错误会停止。
3. 提交前再次核对条目与远程状态。程序只向 api.cloudflare.com 的现有 Worker secrets 接口提交一次 PUT，不经过 Wrangler，没有上传脚本或缺失时创建 Worker 的逻辑。未接入手机、Codex、系统特权服务或自动发布任务。
4. 如需测试替换，只选择自己刚创建的可丢弃字段，先按[替换示例](op-replace.md)把来源条目改成另一个虚构值，重新 check 确认 exists 为 true。再将上例 create 换成 replace。完成后在测试账号中手工清理绑定与条目，注意清理操作也可能改变部署。

## 怎样处理回执

需要本地历史时，在上面的 create 或 replace 前加 `--record`，按[直接同步回执](sync-run.md#给直接同步保存回执)准备项目并核对任务报告。该选项不会阻止 Worker 发布，请在写入前选好一种方式。下面的字段说明适用于不带该选项的写入。

submitted 和 metadataConfirmed 同时为 true 表示观察到正确的名称和类型、紧接原部署的新部署、递增一位的版本号及预期绑定名称与类型。Cloudflare 不返回已保存的密钥原值。不能据此证明实际值、代码、外部依赖或所有普通变量保持不变。

Cloudflare 的新建和更新共用一个接口，最后一次检查和写入之间仍有竞争窗口。该操作没有跨服务事务或自动回滚。发生超时、中断、响应异常或元数据滞后时，命令可能报告 outcome uncertain。**此时可能已发布。** 在 Cloudflare 控制台检查版本、部署历史和绑定，先评估恢复或撤销需求。不要自动重试。怀疑误发时，应在来源端及时撤销该凭据。

## 无账号回归

在源码根目录运行，确保没有另一组测试正在使用同一目录。

```sh
cargo test --locked --manifest-path devkey/Cargo.toml worker_sync
cargo build --locked --manifest-path devkey/Cargo.toml --bin devkey
python3 -I checks/op-terminal.py "${CARGO_TARGET_DIR:-devkey/target}/debug/devkey"
```

Rust 测试通过真实 HTTP 客户端访问临时回环服务，1Password、部署与数据均为虚构。测试构建只能选回环地址，正式构建固定 HTTPS 和官方域名，不支持自定义地址或代理。另见[原版 Wrangler 写入行为](destinations.md#原版-workers-写入行为对照)。
