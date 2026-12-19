# 在 Mac 上向 1Password 新增一个字段

这是一条会写入远端的实验性路径。请先用专用测试账号、空测试库和无实际用途的虚构值验收。尚未在已登录的真实账号上验收。仅需本地检查或生成引用时，用[离线映射](vault.md)即可。

需要从环境文件批量新建时，请使用[按服务商分组创建](op-create-many.md)。

本页的 op-create 仅支持在已存在的库中新建一条 API Credential，包含一个隐藏字段。若条目已经存在，即使只是想补另一个字段、换个环境或更新原值，也会停止。需要更新符合条件的单字段测试条目时，使用单独的[替换流程](op-replace.md)，它会在确认后读取条目。不会自动创建库、修改 .env、同步至部署目标或撤销旧密钥。Bitwarden 使用[独立的新建流程](bw-create.md)。

## 准备

1. 在普通用户的 Mac 终端中使用已核对来源的 DevKey。不要使用 sudo、会话录制、远程共享、管道或重定向。标准输入、输出和错误都要连接终端。程序检查终端属性，无法识别远控或伪终端的实际操作者。这两条命令不接入 MCP、iPhone 审批和系统服务。
2. 使用官方 1Password 桌面应用和 CLI 2，开启[桌面应用集成](https://developer.1password.com/docs/cli/app-integration/)，自行在官方应用中完成登录和授权。DevKey 不接收主密码、登录令牌、服务账号令牌或管理员口令。
3. 使用官方安装包提供的 /usr/local/bin/op。DevKey 会检查路径所有者、写权限、链接、文件类型及 Apple 代码签名。要求标识 com.1password.op、开发团队 2BUA8C4S2C 及 Developer ID Application 证书。组或其他人可写的目录、符号链接和其他安装位置均不支持。若检查失败，请核对官方安装方式，不要放宽目录权限。信任本机用户和系统管理员，签名检查无法抵御同一用户在检查后替换程序。
4. 在官方应用中准备一个名为 Demo Vault 的空测试库。用已验证的官方 CLI 在本机查看所选账号和库的标识。下面的输出包含账号或库的元数据，不要发到聊天或工单。

```sh
/usr/local/bin/op whoami --format=json
```

将返回的 account_uuid 填到下面的 account 变量中，再查看库列表。若有多个账号，先在官方客户端选择测试账号。账号和库标识会出现在进程参数和可能保存的命令历史中。不要代入任何密码或密钥。

```sh
account='替换为测试账号的account_uuid'
/usr/local/bin/op vault list --account "$account" --format=json
```

## 先检查，再单独决定是否写入

将 vault_id 改为 Demo Vault 对应的 id。两个 ID 均为 26 位字母或数字，保留大小写。在单独的终端窗口中逐段运行。只在成功进入新建临时目录后继续。

```sh
vault_id='替换为测试库的id'
helper=/Applications/DevKey.app/Contents/Helpers/devkey
umask 077
lab="$(mktemp -d)" && cd "$lab" &&
  printf '%s\n' '{"project":"demo","backend":"1password","vault":"Demo Vault","providers":{"Test (Provider)":{"fields":["KEY_NAME","NOT_SELECTED"]}}}' >shipkey.json &&
  "$helper" vault plan dev &&
  "$helper" vault op-check dev KEY_NAME "$account" "$vault_id"
```

- plan 仅在本地核对配置。使用当前目录正式的 shipkey.json，忽略扫描草稿。详见[配置限制](vault.md)。
- op-check 会通过官方 CLI 访问账号、库和条目清单，可能弹出解锁请求。只看元数据，包含归档条目。要求账号匹配、库名和 ID 唯一对应、所有返回项均属于指定库，且没有同名标题，比较标题时忽略 ASCII 大小写。
- 成功返回 available 为 true、created 和 valuesRead 为 false。它只说明当前可见清单允许尝试创建，无法确认写权限、其他设备未在同时操作或本地缓存已同步。

只有在上述检查成功且确认测试库允许新增时，才单独输入下面这条命令。可先在确认时直接按回车取消，用官方客户端核对没有新条目。

```sh
"$helper" vault op-create dev KEY_NAME "$account" "$vault_id"
```

核对屏幕上的账号、库、标题 Test Provider、分区 demo-dev 和字段 KEY_NAME。输入提示中完整的确认词，由 CREATE、字段名和库 ID 末六位用空格连接。确认词和两次新值输入都关闭回显。本次只用虚构字符串 SYNTHETIC_123。新值限 1 至 512 字节的可打印 ASCII，不含空格，不能以 op:// 开头。不要将值写在命令行、配置文件或环境变量中。

提交前再次检查正式配置、用户、库和标题。在当前项目持有目录锁后提交一次。子进程不继承项目环境变量，使用指定账号、关闭 CLI 缓存，接收标准输入中的 JSON。DevKey 不输出创建命令的响应或错误详情。单次客户端调用最多 90 秒，清单输出限制为 2 MiB。多个项目、不同设备和其他客户端之间没有全局锁。

## 核对结果与清理

- 成功时 created 和 titleAndTagVerified 为 true，valuesRead 和 valueVerified 为 false。后查仅确认唯一标题、类型及本次随机 devkey- 标签。请在官方应用中核对分区、字段、隐藏类型和虚构值，确认没有 NOT_SELECTED。再次运行 op-check 应拒绝同名条目。
- 如果在提交前拒绝，请先检查账号、库权限、应用授权、路径和配置。不要为绕过同名检查而删除或重命名既有条目。
- 若看到 Creation outcome uncertain，或者提交期间断网、退出、超时，**不要直接重试**。等同步完成后在官方应用中检查活动和归档条目。可能已写入，DevKey 不自动重试、覆盖、回滚或删除。若状态不明，保留现场并请库管理员核查。
- 测试结束后，只在官方应用中手动清理已确认属于本次测试的新条目。归档后仍会触发同名拒绝。不要用正式凭据测试，不要上传库截图或终端记录。

## 开发复测

在仓库根目录用普通用户运行。Rust 测试使用临时的虚构客户端，生产版本不接受替换路径。[终端测试](../checks/op-terminal.py)用无效 ID 和虚构项目检查七条命令各自的八种输入输出组合，在客户端发现之前停止。最后一条为可选对照，需本地可信的 Bun 和已准备依赖的 ShipKey 源码 5f0f7d6。它仅调用原版标题和新建条目函数，不运行密钥库客户端。

```sh
cargo test --locked --manifest-path devkey/Cargo.toml --bin devkey vault::op::
cargo test --locked --manifest-path devkey/Cargo.toml --test vault op_commands_
cargo build --locked --manifest-path devkey/Cargo.toml --bin devkey
python3 -I checks/op-terminal.py "${CARGO_TARGET_DIR:-devkey/target}/debug/devkey"
python3 -I checks/shipkey-create.py /path/to/bun /path/to/shipkey
```

[对照程序](../checks/shipkey-create.py)将原版的 13 位随机 ID 统一为 26 位并补入测试标签，用与 Rust 测试相同的接收程序检查一个虚构字段。另由 [Mac 工作流](../.github/workflows/check.yml)下载固定摘要的 1Password CLI 2.43.0 安装包，解包后检查程序签名并拒绝不相关程序。该步骤不安装或执行官方客户端。上述检查都不验证真实库的权限、同步或写入结果。
