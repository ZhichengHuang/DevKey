# 把本地赋值换成 1Password 引用

适用于本机已经有值相同的 1Password 专用测试条目，想让项目改用引用的场景。每次处理一个文件、1 至 8 个条目，每个条目 1 至 8 个字段，每个字段只能有一处赋值。它不会把本地值上传到库，不会创建、覆盖或归档条目。迁移和回退都要访问真实账号、读取整个指定条目并改动本地文件。只在可信的隔离项目里使用虚构值验收。

**迁移后原文件仍以明文保存在恢复目录。** 操作不会清除磁盘、备份或 Git 历史中的值。恢复目录必须在项目之外，位于同一个支持原子交换的本地卷上。使用当前用户独占的 0700 空目录和绝对路径，路径需可打印 ASCII。不使用共享、同步、临时自动清理或受版本控制的目录。请核实父目录和 ACL。命令行中的字段名、文件名、账号标识和路径会出现在进程参数或终端历史中。不要把密码或密钥放入参数。

## 只在本地检查

不需要 1Password 账号，也不会联网。下面命令在新的私有临时项目里演示。helper 应指向可信的已构建工具。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
(
  set -euC
  umask 077
  cd "$(mktemp -d)"
  printf '%s\n' '{"project":"demo","vault":"Demo Vault","providers":{"Test Provider":{"fields":["KEY_NAME"]}}}' > shipkey.json
  printf '%s\n' '# example' 'export KEY_NAME="SYNTHETIC_123"  # keep' > .env.development.local
  "$helper" vault reference-plan dev KEY_NAME .env.development.local
)
```

预期 line 为 2，otherLiterals 为 0，changed、sharedFile 和 vaultChecked 都是 false。预检不输出字段名、原值、摘要、引用或路径。otherLiterals 是其他疑似直接赋值的数量，不包含注释。它不能判断是否还有密钥。sharedFile 为 true 表示该文件也可能被其他环境使用，换成单一环境的引用会影响所有读取它的进程。

- 只处理已审查的正式 shipkey.json、1Password 后端、当前目录中的一个 .env 或 .dev.vars 文件。遵循[环境别名与文件范围](push.md#来源优先级)，拒绝模板和其他环境。源文件须为当前用户所有的单链接普通文件，0600 权限，不超过 128 KiB。
- 拒绝同名键或仅大小写不同的键。目标值为 1 至 512 字节的英文字母、数字或 `_./:+~=-`，可以不加引号或用单、双引号包裹。拒绝已有引用、空值、展开、转义和多行目标。DevKey 不执行文件中的任何命令。不要用 shell 的 source 加载环境文件。
- 只替换目标值及其外层引号。保留 export、缩进、行尾注释、其他行、换行形式和文件末尾是否有换行。新引用用双引号包裹，测试样例对应 `op://Demo Vault/Test Provider/demo-dev/KEY_NAME`。这与 ShipKey 直接重写整条赋值的格式有差异。
- 不要把预检通过当作已核实条目或完成迁移。Bitwarden 不支持相同的内联引用，请用[字段清单](vault.md)。

## 在 Mac 验证单字段迁移

先完成[专用单字段测试条目准备](op-create.md#先检查再单独决定是否写入)，保留字段值 SYNTHETIC_123。在该测试项目目录运行下方命令。测试配置可以列出其他字段，但库中这个条目必须符合[专用单字段格式](op-replace.md)。核实已签名的 /usr/local/bin/op 和账号、库、条目 ID。检查磁盘空间，停止编辑器自动保存、构建、同步和其他写入。使用普通用户的本机交互终端，不能通过 MCP、sudo、重定向或管道执行。

```sh
item_id='替换为核实过的条目ID'
(
  set -euC
  umask 077
  printf '%s\n' '# example' 'export KEY_NAME="SYNTHETIC_123"  # keep' > .env.development.local
  "$helper" vault reference-plan dev KEY_NAME .env.development.local
)
```

成功后单独创建恢复目录，核实路径和权限。若项目位于主目录之外的其他卷，改用同一卷上私有且不受版本控制的位置。**只在愿意读取整个专用条目并交换文件时继续。**

```sh
recovery="$(mktemp -d "$HOME/DevKey-recovery.XXXXXXXX")"
printf '%s\n' "$recovery"
```

```sh
"$helper" vault op-reference dev KEY_NAME .env.development.local "${account:?}" "${vault_id:?}" "${item_id:?}" "${recovery:?}"
```

1. 首先通过官方客户端核对当前用户、账号、库、唯一条目、版本和归档清单。核对终端显示的字段、文件、行号、恢复目录和条目。输入屏幕要求的 REVIEW 确认语后，程序读取整个条目并逐字节比较目标值。回车留空可取消。
2. 匹配后再次确认 REFERENCE 才会继续。工具锁住项目和恢复目录，复查文件、配置、身份及条目版本，再次读取整个条目，核对结果未变。目录锁只能协调遵守同一约定的进程，无法阻止其他程序写文件，1Password 也不提供跨设备事务。
3. 在恢复目录创建私有候选文件和检查记录。程序使用同一卷上的一次文件交换，随后同步两个目录并回读。若文件系统不支持交换则停止，不会退回到复制覆盖。成功时 localFileChanged、valueMatched 为 true，restored、vaultChanged 为 false。
4. 此时 DevKey.swap 是**完整明文原件**，DevKey.check 是私有校验摘要。两者都不能分享或提交。新项目文件为 0600，其他扩展属性和 ACL 不会从原件复制。手动核对剩余明文、注释和 Git 忽略设置。只在确认所用客户端、账号以及项目代码可信后让应用解析引用，普通 dotenv 加载器不会自动读取 1Password。

## 撤销一次迁移

保留原来的目录和参数，在相同项目中操作。回滚需要原账号、原条目及其原版本，且项目配置、已迁移文件及恢复目录内容不能变化。确认要让项目重新包含原始明文时才运行。

```sh
"$helper" vault op-undo-reference dev KEY_NAME .env.development.local "${account:?}" "${vault_id:?}" "${item_id:?}" "${recovery:?}"
```

重新核对并按提示确认 REVIEW 和 RESTORE。程序再次比较恢复原件与库中值，只把恢复目录中原有的文件交换回项目，不从库中值生成明文文件。成功时 restored 为 true，DevKey.swap 现在是含引用的文件，仍可能含其他敏感信息。再次迁移需新的空目录。

若失败或意外中断，**不要自动重试，也不要删除恢复目录**。关闭所有写入，在本机私下核对两个文件、条目版本和项目配置。交换前后都可能有文件留在恢复目录中。DevKey.check 只能发现常见改动，不能防止同一用户恶意伪造。若已轮换密钥、恢复目录丢失或文件被编辑，停止自动回滚并单独核实当前有效值。确定不再需要回滚后，按自己的安全留存策略处置明文备份。

## 一次迁移多个字段

在三个命令末尾使用同一组 `--also FIELD ...` 参数。主字段和附加字段合计最多 8 个。每个字段必须映射到同一个条目的同一个环境分区。预检会检查本地配置和文件，不知道库中还有哪些字段。实际交换要求该条目只包含这一个分区，选中**全部**隐藏字段，每个字段与本地原值逐字节相等。允许一个空的备注字段。不支持跨文件、跨条目或只迁移部分库字段。

以下离线示例使用虚构值，特意让参数顺序和文件顺序不同。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
(
  set -euC
  umask 077
  cd "$(mktemp -d)"
  printf '%s\n' '{"project":"demo","vault":"Demo Vault","providers":{"Test Provider":{"fields":["KEY_NAME","PEER"]}}}' > shipkey.json
  printf '%s\n' 'PEER=SYNTHETIC_PEER' '# example' 'KEY_NAME=SYNTHETIC_123' > .env.development.local
  "$helper" vault reference-plan dev KEY_NAME .env.development.local --also PEER
)
```

预期 selected 为 2，lines 为 [3,1]，依照命令中字段的顺序返回。otherLiterals 为 0，changed 和 vaultChecked 为 false。单字段命令仍返回 line，旧版单字段恢复标记仍适用。

要在 Mac 上实测，在另一个已审查的隔离项目准备同样的配置与文件，以及[同值的多字段测试条目](op-push.md)。按上述步骤核实账号、条目和版本，停止其他写入，单独建立新的同卷恢复目录。**仅在同意读取整个条目并将明文原件移到恢复目录时**执行下面一条命令。

```sh
"$helper" vault op-reference dev KEY_NAME .env.development.local "${account:?}" "${vault_id:?}" "${item_id:?}" "${recovery:?}" --also PEER
```

先核对终端逐个显示的字段名、行号和目的条目，再按提示确认 REVIEW。第一次比对通过后，第二次确认语包含 REFERENCE、字段数量、FIELDS、条目 ID 末尾六位和版本。第二次读取也必须完全匹配，才进行一次文件交换。成功时检查 lines、selected、localFileChanged 和 vaultChanged。不要将确认语放进脚本。

需要回滚时，确认所有原值仍可使用，并保留相同的字段顺序。以下命令会把所有原始明文一起放回项目，需按提示分别确认 REVIEW 和 RESTORE。

```sh
"$helper" vault op-undo-reference dev KEY_NAME .env.development.local "${account:?}" "${vault_id:?}" "${item_id:?}" "${recovery:?}" --also PEER
```

恢复校验同时绑定字段及顺序、目录、配置、账号、条目版本和交换前后的文件内容。更改顺序即使会生成相同的文件也会中止。失败时遵循上面的中断处理步骤。

## 一份文件引用多个条目

适用于同一项目、环境、1Password 账号和库中已有的 2 至 8 个专用条目。每个 `--item` 对应一个配置中的服务商，后跟这个条目的全部 1 至 8 个隐藏字段。不会自动选择其他字段。不能重复指定条目、把一个条目拆成两组、把不同条目的字段放进同一组，或把多份文件放在一起改写。

先在独立目录用虚构值验证。下面只读预检不需要真实条目 ID。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
(
  set -euC
  umask 077
  cd "$(mktemp -d)"
  printf '%s\n' '{"project":"demo","vault":"Demo Vault","providers":{"Mail":{"fields":["MAIL_KEY"]},"Storage":{"fields":["STORE_KEY","STORE_TOKEN"]}}}' > shipkey.json
  printf '%s\n' 'STORE_KEY=EXAMPLE_1' 'MAIL_KEY=EXAMPLE_2' 'STORE_TOKEN=EXAMPLE_3' > .env.dev
  "$helper" vault reference-plan-many dev .env.dev --item MAIL_KEY --item STORE_TOKEN STORE_KEY
)
```

预期 items 为 2，selected 为 3，lines 为 `[2,3,1]`。行号按参数顺序列出。changed 和 vaultChecked 均为 false。预检只核对本地配置与文件，无法发现库中多余的字段。

实际操作前，在独立测试项目准备同样的配置、文件和两个完全匹配的专用测试条目。按前面的要求准备新恢复目录并停止其他写入。分别核实 mail_id 和 storage_id 代表的条目。下面命令会读取两个完整条目并交换本地文件。

```sh
"$helper" vault op-reference-many dev .env.dev "${account:?}" "${vault_id:?}" "${recovery:?}" \
  --item "${mail_id:?}" MAIL_KEY --item "${storage_id:?}" STORE_TOKEN STORE_KEY
```

在终端逐组核对完整 ID、版本、字段和行号。REVIEW 确认语包含条目数、各 ID 末六位及版本。首次读取全部匹配后，再确认包含条目数和字段总数的 REFERENCE。程序二次读取每个条目，再复核所有版本。期间若发现某个条目变动、账户切换或内容不一致，交换前就会停止。1Password 无法锁住多个条目，最后核对后仍可能发生并发修改。确认报告的 versions 顺序和预期一致，vaultChanged 为 false。所有分组共用一个明文原件和一份检查记录。

只有在确定要恢复全部明文时，按相同的分组和顺序执行下方命令，逐项核对并确认 REVIEW 和 RESTORE。不能只回退其中一组。若条目版本、顺序或配置已变，保留原件，按上文的中断处理步骤核查。

```sh
"$helper" vault op-undo-reference-many dev .env.dev "${account:?}" "${vault_id:?}" "${recovery:?}" \
  --item "${mail_id:?}" MAIL_KEY --item "${storage_id:?}" STORE_TOKEN STORE_KEY
```

## 验证范围

[上游对照](../checks/reference.py)在临时项目调用 [ShipKey 5f0f7d6 的 replaceWithReferences](https://github.com/chekusu/shipkey/blob/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/src/commands/push.ts)，比较 216 组文件选择。144 组适用样本通过本地预检并由 DevKey 识别上游生成的引用，72 组其他环境和模板均排除。对照使用虚构的已入库信息，未测试真实上传。默认 CI 用固定样本复查。单条目多字段和多条目各与同版上游对照 7 组，共 70 个赋值，核对引用路径、文件范围和标识位置。DevKey 生成的值带双引号。拒绝用例、混合字段数量、跨条目变更、单次文件交换和整组回退由 DevKey 以虚构客户端单独验证。

[文件交换测试](../devkey/src/scan/project/vault/op/replace/migration.rs)使用模拟客户端和真实临时文件，覆盖精确撤销、版本变化、冲突、取消和恢复文件变化。[终端测试](../checks/op-terminal.py)只使用无效 ID，验证重定向和非交互拒绝。仍需在已登录的 Mac 上以专用测试条目验证官方 CLI 回包、文件系统、实际解析及中断恢复。

```sh
cargo test --locked --manifest-path devkey/Cargo.toml --bin devkey reference_
cargo test --locked --manifest-path devkey/Cargo.toml --test vault reference_plan
cargo build --locked --manifest-path devkey/Cargo.toml --bin devkey
helper="${CARGO_TARGET_DIR:-devkey/target}/debug/devkey"
python3 -I checks/reference.py "$helper"
python3 -I checks/op-terminal.py "$helper"
```

仅在独立核对上游源码和已安装依赖后，才在可信的开发环境运行上游对照。

```sh
python3 -I checks/reference.py "$helper" "$(command -v bun)" /path/to/trusted/shipkey
```
