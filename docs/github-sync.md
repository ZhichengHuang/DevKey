# 从 1Password 同步一个测试字段到 GitHub Actions

这是 [ShipKey sync](https://github.com/chekusu/shipkey/blob/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/src/targets/github.ts) 的部分 Rust 实现。只用于本人管理的独立私有测试仓库和虚构值。**create 与 replace 会写入真实的仓库级 Actions secret，具有权限的工作流可使用它，直到你删除或替换。** 请使用没有协作者、工作流或第三方自动化的空仓库。不要用于生产。公开的 DevKey 仓库会被拒绝。

只核对配置可用[本地名称检查](destinations.md)。以下命令不经过 Codex、手机、特权服务或 DevKey 云端。Mac 普通用户须在可信终端中操作，不支持重定向。终端检测无法证明操作者在 Mac 前。不要在远程控制、录制、共享或自动化会话中使用。名称与 ID 会出现在进程参数和历史中。需要留存回执时，请在写入前改用[单目标同步与历史](sync-run.md#单目标同步与历史)。下方直接写入命令不会生成任务记录。多个目标可用[分步同步](sync-run.md)。

## 准备

1. 在 Apple Silicon Mac 上按[新建条目](op-create.md)准备专用测试库，使用已核实的官方 1Password CLI 和桌面登录。保留该例的 helper、account、vault_id，在 1Password 中核对并记录条目 ID 为 item_id。只用一个分区和一个隐藏测试字段，遵守[条目结构与长度限制](op-replace.md#适用范围)。不支持 Bitwarden。
2. 通过可信来源安装并核实 Homebrew 的 GitHub CLI。只使用 /opt/homebrew/bin/gh 指向的 Cellar/gh 下的实际二进制。可用 `/usr/bin/shasum -a 256 /opt/homebrew/bin/gh` 查看文件摘要，将独立核对过的 64 位小写十六进制值记作 gh_sha。不要从项目配置或脚本取摘要。计算摘要本身不能证明来源。升级后重新核实。只用可信的个人主目录、Homebrew 安装、CLI 配置和默认登录。校验不能防御已控制本机或能替换安装文件的进程。
3. 核对 github.com 当前个人登录名、仓库所属账号和数字 ID。可在可信目录用已核实的 `/opt/homebrew/bin/gh api repos/owner/repository --jq '[.full_name,.id,.visibility]'` 查看。登录需有读取仓库、读取和写入 Actions secrets 的权限。DevKey 调用时会清空继承的令牌和代理变量，使用本机默认登录。不要向 DevKey 传令牌或密码。
4. 在已审查的临时项目设置正式 shipkey.json。以下为完整示例，把 owner/repository 改成测试仓库的精确名称。将相同名称和数字编号分别记作 repo 和 repo_id。名称大小写须与服务端一致。

```json
{
  "project": "demo",
  "vault": "Demo Vault",
  "providers": {"Test Provider": {"fields": ["KEY_NAME"]}},
  "devkeyGitHubSources": {"owner/repository": "dev"},
  "targets": {"github": {"owner/repository": {"ALIAS": "KEY_NAME"}}}
}
```

示例用 [devkeyGitHubSources](scan.md#限制-github-仓库的密钥来源) 限制此仓库只能从 dev 取值。若误选 prod，check、create、replace 都会在调用外部客户端前停止。未填写此表的旧配置继续沿用原映射规则。

只接受当前用户拥有并有管理员权限、未被禁用或归档、非 fork 的私有仓库。一次核对不超过 100 个仓库级 secret 的完整清单。不支持组织和环境级密钥。同一字段需要多个 Actions 名称时，可用[分步同步](sync-run.md#同一仓库的多个别名)分别核对、确认和复查。

## 分步试验

只读检查需要联网。检查两个账号、库和条目身份、条目版本、目标权限、映射与名称清单。此步不读取隐藏值，无法判断条目内的字段结构或内容。

```sh
"$helper" vault sync-github check dev "$repo" "$repo_id" ALIAS KEY_NAME "$account" "$vault_id" "$item_id" "$gh_sha"
```

仅当报告中 exists 为 false，且愿意将该虚构值交给上述测试仓库时，才单独执行下列命令。

```sh
"$helper" vault sync-github create dev "$repo" "$repo_id" ALIAS KEY_NAME "$account" "$vault_id" "$item_id" "$gh_sha"
```

- 第一次核对两个目的地标识和来源。输入提示中的 REVIEW、条目 ID 后六位与版本号，授权读取两次**整个指定条目**。第一次读到的数据暂存在进程内。
- 第二次核对操作、仓库全名、编号、目标名与已有时间戳。输入完整确认短语，授权提交一次。任一步输入不匹配都会停止。程序再次读取条目，对照两次快照和最新配置、GitHub 身份及元数据。只将选中字段经标准输入交给 gh secret set。不会改动 1Password 或本地环境文件。
- 如需测试替换，只针对自己刚建且确认可丢弃的测试项。先按[替换示例](op-replace.md)改成另一个虚构值，重新 check 确认 exists 为 true，再将上例的 create 换成 replace。结束后自行在 GitHub 仓库设置删除测试项，清理测试库与临时项目。DevKey 不提供远程删除。

## 结果与边界

需要留存本地同步历史时，在上面的 create 或 replace 前加 `--record`，按[直接同步回执](sync-run.md#给直接同步保存回执)准备项目并核对任务报告。请在写入前选好一种方式。下面的字段说明适用于不带该选项的写入。

submitted 和 metadataConfirmed 为 true 表示客户端成功返回，并观察到该名称出现或更新时间前进。GitHub 不提供值回读，valuesVerified 始终为 false。没有原值备份，无法自动恢复。GitHub 的创建和覆盖共享同一写接口，检查与提交之间仍可能发生账号切换、仓库转移或并发覆盖。请勿同时编辑或切换账户。

若收到 outcome uncertain、发生超时或提交中断，请停止并使用 GitHub 界面核对名称、更新时间及可用的审计记录。时间戳分辨率和延迟都可能影响判定。不要自动重试。怀疑误发时，先停止相关工作流，在来源端撤销受影响的凭据，再检查目标并清理。

## 无账号回归

在仓库根目录运行。最后一步要求普通 Linux 用户、gh、OpenSSL、libsodium、Python 3 和已缓存的 Rust 依赖。测试构建仅允许回环地址，使用临时证书、独立 HOME、虚构登录和虚构 1Password 条目。在服务端用临时密钥解密比对，验证三轮查询与一次加密写入。正式构建不提供测试地址或客户端路径选项。

```sh
cargo test --locked --manifest-path devkey/Cargo.toml github_sync
cargo build --locked --manifest-path devkey/Cargo.toml --bin devkey
python3 -I checks/op-terminal.py "${CARGO_TARGET_DIR:-devkey/target}/debug/devkey"
python3 -I checks/github-sync.py
```

此验证覆盖了 Linux 上的 GitHub CLI 2.46.0。真实 Mac 登录、1Password 返回的条目兼容性、GitHub 账号写入和工作流实际使用均待独立验收。
