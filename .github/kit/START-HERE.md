# DevKey 开发验证包

适用 Apple Silicon Mac 和 macOS 14 及以上。先在新目录解压 GitHub Actions 的外层构件，核对内部 ZIP 的摘要，再解压进入 DevKey 目录。这里包含公开源码、Mac 普通用户预览、iPhone 模拟器应用、启动及配对核对截图、独立账号服务及网关。BUILDS 记录每个组件的原始提交、工作流和外层构件摘要。手动运行 DevKey preview kit 并保留 rebuild 勾选时，四个组件来自同一次运行和同一提交。复用已有构件时，各组件可来自构建输入一致的不同提交。

上传前，GitHub 在 Linux 下重新解压验证包，与对应的 Git 提交逐文件核对源码，再运行 Rust 回归和 Codex CLI 模拟联调。查看组包工作流的 Test the unpacked source with Codex before upload 步骤，或参照 source/docs/acceptance.md 在 Linux 复测。下面的命令适用于本地开发验收。

若要保留本次构建的复核材料，可在组件到期前按 source/docs/acceptance.md 的「按发布清单复现验证包」从可信的完整 Git 仓库下载原始构件，离线重新组装并比较整个 ZIP。

## 在 Mac 上选择测试范围

使用稳定版 Rust。从本目录运行以下命令，按目标将 preview 替换为 simulator、iphone 或 release。运行首条命令会核对文件完整性，需先确认全部通过。预检缺项时退出码为 2，按 action 处理。详细说明见 source/docs/apple.md。真机与正式发行需要在自己的 Mac 上另备签名身份，不能用本包中的模拟器应用或 Mac 预览代替。

```sh
shasum -a 256 -c SHA256SUMS
cargo run --quiet --locked --manifest-path source/xtask/Cargo.toml -- preflight preview
```

若要对接自己的 Cloudflare 测试域名，请看 source/deploy/README.md 的「使用指定测试域名」。先用 devkey-site 生成并核对本地文件，再检查独立的 Cloudflare 账号和 DNS。预览桥与账号域名必须分开，首次测试可仅启用预览桥。

## 从源码首次安装 Mac 预览版

完成上面的摘要与来源核对后，可在本目录直接执行。使用当前登录的普通用户，需要 Apple Silicon Mac、macOS 14 或更新版本、完整 Xcode 和稳定版 Rust。首次构建会下载依赖。

```sh
cargo run --quiet --locked --manifest-path source/xtask/Cargo.toml -- mac-preview-install
```

工具从本包源码构建并安装到 `~/Applications/DevKey.app`，已有应用会保留。保存输出中的 preview-sha256，按 source/docs/install.md 的「从源码首次安装到个人目录」复核，再由本人打开应用并配对。不会自动注册后台服务，无需 sudo。只需验证时可跳过安装，继续下一节。

如需保留旧应用用于回滚，先按 source/docs/install.md 的「移出和恢复个人预览版」停服、核实网络恢复、备份配置并保存授权状态摘要。mac-preview-retire 和 mac-preview-restore 仅接受对应版本安装时的 preview-sha256。它们移动应用，保留个人配置，不会执行后台服务注销。

## 从不修改网络的验证开始

在包含本说明的目录执行。若摘要不符请停止。测试需要稳定版 Rust 和 Xcode 命令行工具，第一次编译需要下载依赖。使用临时目录和模拟手机签名，无需管理员密码或 Apple 证书。

```sh
shasum -a 256 -c SHA256SUMS
cat BUILDS
cargo test --locked --manifest-path source/xtask/Cargo.toml
cargo test --locked --offline --manifest-path source/deploy/Cargo.toml
cargo test --locked --manifest-path source/deploy/review/Cargo.toml
cargo test --locked --manifest-path source/devkey/Cargo.toml --lib
cargo test --locked --manifest-path source/devkey/desktop/Cargo.toml --lib
cargo test --locked --manifest-path source/devkey/Cargo.toml --bin devkey
cargo test --locked --manifest-path source/devkey/Cargo.toml --test paired
cargo test --locked --manifest-path source/devkey/Cargo.toml --test policy
cargo test --locked --manifest-path source/devkey/Cargo.toml --test vault
cargo test --locked --manifest-path source/devkey/Cargo.toml --test system
cargo test --locked --manifest-path source/devkey/Cargo.toml --test preview
cargo test --locked --manifest-path source/devkey/Cargo.toml --test interrupted -- --nocapture
cargo test --locked --manifest-path source/gateway/Cargo.toml
cargo test --locked --manifest-path source/devkey/Cargo.toml --test manager
```

interrupted 使用文件模拟网络设置，在 85 个场景中强制中断测试自己的子进程，覆盖启用前检查时的外部变更、启用回读时已恢复初始设置、重启恢复期间再次退出、外部设置冲突、关闭前后退出及用户重新启用同一设置。正常输出包含 85 行以 verified 结尾的结果和 1 项通过。它不会改动系统设置。

如果已安装 Codex CLI，还可验证实际 MCP 调用，CI 使用版本 0.177.3。测试包含一次完整的 50 秒审批等待。更新配置时请将 devkey 的 tool_timeout_sec 设为 60，并参考 source/docs/codex.md 区分取消等待、结束任务和断开连接。测试启动独立的本地 Codex 配置，不调用模型，不使用个人凭据。

```sh
cargo test --locked --manifest-path source/devkey/Cargo.toml --test codex -- --ignored --nocapture
```

## 先做只读检查

启用预览后台服务后，使用「接入设置 → 接入 Codex → 复制 Codex 配置」，或用包内辅助程序运行 codex-config。将生成的配置合并到 ~/.codex/config.toml。检查 args 中的 mcp-bound 和校验值，勿直接覆盖其他配置。合并后点「Codex 接入自检」或运行包内辅助程序的 codex-doctor。自检只读用户级文件及授权服务，不写配置。实际使用的项目还要按 source/docs/codex.md 核对。重启 Codex 连接。若项目、配对手机、桥接公钥、目标策略或工具定义改变，先在 Mac 核实预期变更，再重新复制。绑定检查只防误连，不能代替权限审批或软件签名。详见 source/docs/codex.md。

脚本里仍有 sudo 提示时，在 Mac 的「接入设置 → 接入 Codex」点「选择脚本检查权限提示」。也可用包内辅助程序执行 review-script 并从标准输入读取一个脚本。详见 source/docs/codex.md 的「定位脚本中的管理员提示」。这两种方式只做离线检查。绑定服务后可另点「对照已登记目标」或「对照并模拟网络检查」。用 plan-script 查看完整行号，加 --check-network 可模拟检查网络基线。包内预览模式不读取实际网络状态。这些检查都不会执行脚本或申请授权。

从还没有 mac_check_network 的版本升级时，工具定义变化会使旧绑定失效。更新 Mac 服务与辅助程序后请重新核对配置。在计划使用 Codex 的项目目录中，以下命令可用同一台 Mac 上的预览服务验证 Codex CLI 0.177.3 实际读取的标准配置。按自己的安装位置调整可信辅助程序的路径。不要分享原始 JSON。

```sh
codex mcp get devkey --json | "/Applications/DevKey.app/Contents/Helpers/devkey" codex-check
```

退出码应为 0，profileMatched 和 preview 为 true，另外三项均为 false。旧绑定、额外环境变量、工具筛选和停止状态均会导致检查失败。保留已有安全限制，在 Mac 核实差异。检查不会启动配置中的程序或改变设置。

多个项目可选用 source/docs/codex-plugin.md 中的本地插件。插件只提供操作说明，需另行绑定。安装时保留已核实的 source 目录。

专属只读团队站点可按 source/deploy/grant/TEAM.md 的「按账号移除团队权限」核对离开者名下所有设备和联签影响。先预检，移除后分别核对回执和剩余名单。该操作保留登录和设备登记。

如果已启用手机邀请，先更新账号 Worker，再安装新版手机端。点「创建一次性登记码」先核对同一账号和目标下仍保留邀请记录的有效登记数。若是重建环境，点「返回核对设备」查原客户端。需要新增时再点「确认签名并创建」。见 source/deploy/grant/README.md 的「创建前核对已有设备」。

在同名环境下管理多台云端客户端时，可按 source/deploy/grant/README.md 的「按原客户端指纹查找」核对设备。在 iPhone 的「邀请新客户端 → 查看邀请登记设备」输入独立保存的 dc1- 指纹，按页筛选，再选择设备重新核对。筛选不签名，撤销和五分钟授权仍需另行确认。

可选的五分钟环境授权仅面向指定的已登记客户端。默认关闭，需独立建表、配置 GRANT_WINDOWS 名单、开启精确路径并使用实时网关。详见 source/deploy/grant/README.md。普通申请仍逐次批准。设备端查询剩余次数时需站点另开 GRANT_WINDOW_STATUS 和 POST /v1/grants/window-status。使用带原指纹的 cloud-client 命令和 window-status，或为 Codex 单独开启 --allow-window-status。查询不会消耗授权。若需本机 Codex 使用一次时段授权，另按 source/deploy/grant/README.md 的「由 Codex 使用一次手机时段授权」开启。恢复副本须移除 catalog_windows。

若云端 Codex 已断线，先按 source/deploy/grant/README.md 的「Codex 重连后核对原申请」用 get_status 的 resumeId 核对原回执。已开启 --allow-watch 时，wait_for_approval 支持 maxChecks 设为 1 只查一次。不要重发申请。

独立测试网关的模型列表申请支持 request、status 和 wait。遇到断线先在原设备用 status 查本地进度，按 source/deploy/grant/README.md 核对原编号。wait 在获批后会执行读取。此流程不用于计费文本。

另一台可信开发主机上的 devkey-grant 可通过 SSH 转发供 Codex 使用。按 source/deploy/grant/README.md 的「通过 SSH 连接远程 MCP」先测试只读模式。要核实时段和剩余次数，可在端口后加 --allow-window-status。此入口不提供管理员权限或模型读取。

独立工具包中的 devkey-grant 可以生成六种云开发环境的安装计划。先用 cloud-routes 检查多个站点的同名环境，再按 GRANT.md 中的「跨目标核对同名环境」生成指定路由的安装计划。Gemini CLI 可在专属测试环境用 gemini-config 和 gemini-check 生成并核对配置。默认只开放三项本地查询。参阅 source/deploy/grant/README.md。插件入口为 `$devkey:cloud-setup`。Linux 脚本只安装固定版本的客户端和公开路由，不授予 Mac 管理权限。已有专属云设备可按同一文档的「独立只读密钥目录」用 --key-dir 分离密钥和持久记录。另可在独立测试站点按「平台工作负载断言」配置固定签发公钥和 --require-wag。如需兑换模式，按同一文档「一次性 OAuth 兑换」准备独立站点，使用 --exchange-wag 代替 --require-wag。尚未联调真实平台签发。

新版 Mac 概览支持「手机查找」。更新手机应用，在已验证的对应连接下用系统相机扫描申请码，再点「刷新并查找申请」。详见 source/docs/bridge.md。插件的 `$devkey:approve-link` 查找 Mac 申请时只核对当前等待的申请，链接不会批准或执行。无法扫码时，可在本人私有对话里明确要求显示查找链接，复制后打开已配对的 iPhone，在对应 Mac 首页点「粘贴申请链接」和「检查链接格式」。确认当前连接后再刷新查找。重新打开同一链接时，已处理的申请若仍保留，手机只显示状态说明。超时表示申请状态未知。请通过「最近决定」或原 Codex 会话核实，勿重复提交。

同一站点有多个账号时，请在运行 Codex 的主机上用 devkey-grant 核对选中的设备和允许的工具。见 source/deploy/grant/README.md 的「生成并核对 Codex 云端客户端配置」。

云端模型列表申请需要另行接入 devkey_cloud。插件 0.28.0 可在提交成功的原私有对话中用 `$devkey:approve-link` 明确要求显示云端模型列表查找链接。复制到 iPhone「独立部署账号设置」中的「粘贴模型列表查找链接」，在原账号下核对后再决定。详见 source/deploy/grant/README.md。

新版插件的 `$devkey:gateway` 可查询本机测试池，也可在个人配置中单独启用 devkey_gateway。请按 source/deploy/grant/README.md 的「从 Codex 单独核对网关」先离线核对，再按需启用一次公开状态检查。独立客户端的配置、公开标记及本次获批读取回执见 source/deploy/grant/README.md。新网关只在已启用的测试来源池模式开放 /healthz，旧网关可能不支持。

尚未安装手机应用时，可在 Codex 选择 `$devkey:app`。在单独核验的 Mac 工具包目录中运行 `./devkey-tunnel app --qr` 也可扫码查看公开指南。实际签名、安装请按 source/docs/apple.md 操作。

如从旧版升级，先结束原任务并确认网络恢复。同步更新 Mac 服务与 MCP 辅助程序，重新生成并合并 codex-config，更新插件至 0.28.0 或合并新版项目说明，重启 Codex。按 source/docs/codex.md 核对空闲连接上的 requestGuard 和结束后的 get_status.finishId。可在包根运行 cargo test --locked --manifest-path source/devkey/Cargo.toml --test manager proposals::，验证四个入口、跨连接拒绝、失败预检和只读回执。

在新的 Codex 会话中，只调用 devkey 的 get_deployment、list_capabilities 和 get_status，参数均为空对象。确认 name 或 env 与预期项目一致，确认 get_deployment 中的 bindingChecked 为 true。旧的 mcp 入口未绑定，仅建议用于只读诊断。预览包的 preview 为 true，stopped、recoveryRequired 和 phoneRevoked 均为 false。首次连接的 task 应为空。若已存在任务，先用 mac_current_task 核实。详见 source/docs/codex.md。

确认是新网络任务且连接空闲时，从同一条登记记录复制 operation 和完整 resource 给 mac_check_network。核对项目、模式和目标一致。只有 readiness 为 ready 才可按用户原意申请。current_task 需查原任务，busy 不应干预其他连接。已启用或状态不明时停止。该检查不申请权限，不证明流量正常。详见 source/docs/codex.md。

需要核对重启后原目标的当前设置时，可按 source/docs/codex.md 的「重启后复查原网络目标」预先单独配置 codex-baseline-config。只调用 check_startup_baseline。目标必须完全匹配，旧任务无法恢复。preview 为 true 只涉及模拟设置。

如果担心 VPN 或代理测试期间授权服务重启，可以在测试前按 source/docs/codex.md 的「服务重启后查看启动记录」单独配置 codex-startup-config。重启后用新连接调用 get_startup_recovery。没有记录时请在 Mac 核实网络，不能据此恢复旧任务。

本版本的 Codex 测试会创建八个临时示例目标，检查六项模拟操作和两项外部模型列表的影响说明。用模拟手机核对代理申请等待、批准、生效、撤销时的可用次数。测试不会从钥匙串获取真实凭据或调用服务商。

## 本地检查环境配置

在自己有权检查的项目根目录，可用普通用户身份运行包内辅助程序的 `scan --project`，只读汇总子项目环境配置、GitHub Actions 引用、Wrangler 绑定及依赖权限提示。请勿依据提示自动授权。只有显式选择 `scan --project --draft demo` 才会创建含字段名的私有配置草稿，请将 demo 换为真实项目标识，避免把草稿提交到仓库。旧配置和已有草稿不会被覆盖。要在同一份草稿中推断部署目标，可在上述命令后加 `--github owner/repository --worker demo-worker`，分别核对工作流与根目录 .dev.vars 的字段，手写别名会保留。要限制仓库只能从开发环境取值，在仓库名之后加 `--github-source dev` 并保留 devkeyGitHubSources。含 environment 的工作流作业所引用的密钥名会从仓库候选中排除。对命名环境可使用 `--worker-env staging demo-staging`，只选择根目录 .dev.vars.staging。子项目可用 `--worker-env-at services/api staging demo-staging`，只匹配 services/api 中同环境的配置和字段。请保留草稿中的 devkeyWorkerEnvironments 以限制 DevKey 同步来源。可在各 Worker 参数组后追加 `--worker-pin CF_ACCOUNT SCRIPT_TAG`，按账号和脚本 tag 绑定目标。这里只能填标识，不要输入令牌。详见 source/docs/scan.md。

在自己信任的 Git 工作区根目录，可按 source/docs/scan.md 运行 source/devkey/check-git.sh，核对已跟踪、未忽略和已忽略的环境文件。只读检查当前工作区，不检查提交历史。

可在普通用户终端按 source/docs/scan.md 的临时示例试用 scan --compare，无需配对或启动服务。它按行号对比手动指定的模板和本地配置，不输出变量名或原值。--check 要求所有值均为空或像密钥库引用，普通配置也会触发非零退出。请勿上传含敏感信息的输入文件。命令不会替换、迁移或验证密钥。

## 验证 1Password 与 Bitwarden 映射

在本包 DevKey 目录中运行 `cargo test --locked --manifest-path source/devkey/Cargo.toml --bin devkey op_ledger` 可以复测 1Password 的 60 个虚构目标位置、跨分区读取与拒绝条件。真实的 vault op-ledger-status 需要本人同意读取整个测试条目。报告只覆盖一个条目的选定环境。需要合并核对多个条目时，按 source/docs/ledger-status.md 使用 vault op-ledger-many。它会读取全部选中条目两遍。

在本包 DevKey 目录中运行 `python3 -I source/checks/ledger-status.py "$PWD/DevKey.app/Contents/Helpers/devkey"` 可用虚构客户端检查原版同步记录和 Bitwarden 当前值的比较。还会核对 30 对使用不同盐值的虚构记录，确认 --peer 不直接比较不同盐值的短指纹。该测试不使用本机密钥库。真实操作的条件与报告含义见 source/docs/ledger-status.md。

在本包 DevKey 目录中运行 `python3 -I source/checks/bw-create.py "$PWD/DevKey.app/Contents/Helpers/devkey"` 可用虚构客户端复测 Bitwarden 首次创建、追加、替换、批量写入和中断核实。从文件新建一条包含 1 至 8 个隐藏字段的个人笔记见 source/docs/bw-create.md。结果不明时请用 bw-verify-create 只读核实。单条已有笔记的批量写入和恢复见 source/docs/bw-push.md。跨笔记写入、部分完成和核实见 source/docs/bw-many.md。真实 CLI 会读取整个文件夹并提交整条笔记。请先看 source/docs/bw-edit.md，真实账号尚待验证。

可选的 Mac 命令 `vault op-list` 会直接访问已登录的官方 1Password 客户端，核对配置中的标题与条目类型。仅在私人终端用专用测试库验收。默认只输出统计，字段和值未核实。见 source/docs/vault-review.md。

可选的 Mac 1Password 新增与替换命令会访问真实账号。新建见 source/docs/op-create.md。替换见 source/docs/op-replace.md，需读取整个指定条目并覆盖一个隐藏值，限单字段条目。仅限专用测试库和无实际用途的虚构值。出现结果不明时先用官方应用核查，避免重复提交。下列离线检查不需要该步骤。

在 source/docs/vault.md 中用临时项目先试用 `vault plan dev`、`vault refs dev` 和 `vault check dev`。命令读取当前目录的正式 shipkey.json，忽略草稿。1Password 输出私有引用文件，Bitwarden 输出自定义字段清单。请勿公开这些文件。检查成功只确认本地映射一致，不确认字段已存入密钥库。官方 CLI 登录状态的脱敏检查另见同一文档，切勿粘贴会话令牌。


批量创建新的 1Password 测试条目时，先看 source/docs/op-create-many.md。只读核实上次中断的创建时用 op-verify-create。不要重发整批。

同一批既有新条目又有已有条目时，可按 source/docs/op-mixed.md 在 Mac 交互终端运行 op-push-mixed。条目按选择顺序独立生效，中断后用 op-verify-mixed 仅核实待确认的一项。请先在专用测试库用虚构值演练。

如需从一份环境文件更新多个 1Password 测试条目，请看 source/docs/op-many.md。op-push-many 逐条生效，不自动回滚。先用 op-verify-many 核实中断结果。

如需一次向同一 1Password 测试条目写入多个字段，请看 source/docs/op-push.md。先用 `cargo test --locked --manifest-path source/devkey/Cargo.toml --bin devkey op_push` 复测模拟客户端。真实命令会读取并提交整个条目。回执丢失时用 op-verify-push 核实，禁止自动重发。

多字段或多分区的专用测试条目见 source/docs/op-fields.md。op-add-field 和 op-update-field 读取并提交整个条目，需明确列出要保留的其他环境。仅在已获准读取和写入全部分区时使用虚构值验收。

在 source/docs/reference.md 中先试用本地 reference-plan。op-reference 和 op-undo-reference 仅限 Mac 上的专用测试条目。可在命令末尾加 --also FIELD... 选择同一文件和条目的其他字段，共 1 至 8 个。同一文件中若有多个服务商，可先用 reference-plan-many 离线核对 2 至 8 个条目。执行迁移和撤销时需读取所有选定条目并交换一次本地文件。项目外恢复目录会保留明文原件，不要分享或提交。

需要比较多份 .env 或 .dev.vars 时，按 source/docs/push.md 使用虚构示例试跑 push-plan、push-stage 和 push-check。遇到冲突会停止生成。原始配置保留在本地，检查成功也不代表远端值已保存。

只给一次任务准备少量字段时，按 source/docs/vault-review.md 中的临时示例使用 vault select 和 select-check。vault inspect 会在本机读取指定环境文件的内容。vault inventory 可检查单个环境。已有跨项目名称清单时，vault inventory-all dev prod 按顺序报告当前项目两个环境的缺项。上游实际 list 命令会访问已登录的客户端，示例使用虚构数据。不要提供条目内容或值。

## 轮换演练

按 source/docs/rotation.md 的「离线试跑」使用虚构配置，模拟两个 GitHub 别名和一个 Worker 绑定。遇到名称缺失时，确认已完成的步骤仍保留。vault rotation 只在本机保存进度，不能证明实际值已经同步，不会调用服务商或撤销旧密钥。

## 核对 GitHub Actions 和 Workers 名称

先在 DevKey 目录执行 `cargo test --locked --manifest-path source/devkey/Cargo.toml sync_run`，用虚构目标核对分步续办、崩溃与并发、八目标顺序和已归档任务的变化。包括带 --single 的单目标历史、回执丢失与手动轮换。一个子进程入口由父测试自动运行。status 可离线查看指定任务，review 会联系真实服务，但不提交写入。参见 source/docs/sync-run.md。实际 send 会写入远端，不要把它用于离线验收。

直接使用 vault sync-github 或 sync-worker 时，可以在 create 或 replace 前加 --record 保存当前操作的本地回执。事先按 source/docs/sync-run.md 中的「给直接同步保存回执」准备独立测试项目。提交后通过 sync-run status 核对，完成后归档。结果不明时停止，不要重复写入。没有开启记录的历史操作无法补录。

参见 source/docs/worker-sync.md。Mac 的 vault sync-worker create 和 replace 会修改已有测试 Worker 的密钥，可能立即改变线上版本。验收请先在 DevKey 目录运行 `cargo test --locked --manifest-path source/devkey/Cargo.toml worker_sync`。六项测试不访问在线账号，包含回环连接、部署身份、提交后失联与非交互调用拒绝。

另见 source/docs/github-sync.md 的隔离回归。Mac 的 vault sync-github create 和 replace 会真实修改个人私有仓库的 Actions 密钥，切勿作为只读验收步骤或用于生产凭据。

运行 `python3 -I source/checks/project-status.py "$helper"` 可在临时目录核对 72 份名称清单和 360 份带同步记录的报告。helper 指向已核实的 Mac 应用内辅助程序。测试仅使用虚构数据。

先用 source/docs/project-status.md 的 `vault project-status dev` 示例核对两个目标的字段来源。把一个字段放在错误条目中重跑，应能同时定位两个目标里受影响的名称。无需登录或连接网络。

若只检查一个目标，先按 source/docs/destinations.md 的临时项目示例运行 `vault target` 和 `vault audit`。示例仅使用虚构数据，无需登录。后者读取名称清单，按位置报告缺项，不检查或更改实际值。请勿将密钥值、账号会话或条目导出传给命令。


## 一次审批下反复测试网络

新版 iPhone 支持为同一个网络目标批准最多 3 轮启用与恢复，从批准起共用 5 分钟。只需检查多次连接时优先选择单次。按 source/docs/network.md 在隔离预览账户登记目标，再参考 source/docs/codex.md 的示例三。每轮之间的 mac_restore_network 要求当前申请编号和当前轮次的调用编号。若轮次间恢复回复丢失，只在原连接读取 mac_current_task，按 source/docs/network.md 核实 lastRoundRestore 和 baselineConfirmed。恢复回执、实时设置或剩余授权有一项不明就停止。最后用原申请编号调用 mac_finish 恢复并结束。按 source/docs/codex.md 核对结束回执。回复丢失时只能在原连接、未开始新任务前用同一 id 重查。勿重发旧版空参数调用。

Codex 断线后，在 Mac 概览点击「核对网络恢复」，输入完整申请编号和最新核对码，点击「核对模拟恢复」。结果仅代表模拟目标。也可以在 Mac 使用 check-network-recovery REQUEST_ID CHECK_CODE 检查同一申请的恢复记录和当前设置。需要事先保存完整申请编号与最新核对码。若已在本轮启用时从 mac_current_task 保存了 roundCheck，点「指定最后一轮」，选择对应网络类型并填入轮次编号，再点「核对模拟轮次」。同时看到「已匹配最后一轮」和「已确认模拟恢复」才说明本轮模拟恢复已确认。较早轮次不能查询。请按 source/docs/network.md 区分预览与系统模式。预览不证明真实网络已恢复。

Codex CLI 自动化使用模拟手机审批和模拟 HTTPS 代理。Codex round readback 行验证丢弃三次恢复回复后能查回原记录，审计仍只记录三轮。成功时还会输出 Codex network rounds 和 Codex guarded finish。后者验证旧任务的结束请求无法关闭新的模拟 HTTPS 测试，并核对恢复回执。另有手机协议测试验证模拟 VPN 第二轮恢复后撤销，第三轮不能启动。实际手机签名和真机验收见 source/docs/paired.md。

## 服务意外退出后

若 recoveryRequired 为 true，暂停测试。系统模式中 recoveryVerifyOnly 为 true 时，重试只核验。即使 recoveryVerifyRecorded 为 true，关闭命令也可能尚未执行。若为 false，保留原服务和记录，不要重启。请机主按 [仅核验时如何处理](source/docs/network.md#仅核验时如何处理) 核对实际设置。预览模式只需检查模拟记录。

在 Mac 概览查看「本次启动」。对应模式的 status 命令会显示 startupRecovery，可区分当时已是初始设置、执行了恢复和无法确认恢复。预览模式重启后模拟设置会重置。这里显示的是历史结果。请另看当前 recoveryRequired、pendingNetwork 和实际设置。未确认前停止测试，保留恢复文件，按 source/docs/network.md 处理。旧授权不能接续。

## 可选的一次性测试网关授权

需要检查本机签发与撤销流程时，按 source/docs/grant-mcp.md 准备 gateway.json 和 source/devkey/codex/grant.example.toml。独立服务 devkey_grants 不处理 Mac 系统操作。Codex 在该服务先查 get_status，用空闲时返回的 requestGuard 在 120 秒内调用 request_grant，若响应丢失只查原连接，不自动重发，手机核对「Codex · 本机测试网关校验」后可选择「允许本机校验一次」。批准后 60 秒内用 verify_grant 核验，令牌随即在本机注销。只有 verifiedAndRetired 为 true 才算成功，用 finish_grant 结束。普通 Mac 授权无需此配置。

要在同一环境和受众下按任务选一个服务，可改用 source/devkey/codex/grant-profiles.example.toml。核对 get_deployment 的 profiles 后，按本人选择显式指定 profile。若需要在手机上查找待批申请，可在原 devkey_grants 连接用完整 requestId 作为 get_status 的 reviewId，只复制返回的 review.url。请勿分享票据。更正理由后需重新取得链接。

若本人要求在本机网关校验附带任务标题或费用，按 source/docs/grant-mcp.md 在首次 request_grant 中提供 title 或 spend。核对手机上实际服务与申报的服务列表。声明不改变校验对象，也不强制执行费用限制。插件 0.37.0 查找待批链接时会复核原声明。此扩展不适用于云端模型列表。

上方 Codex 联调命令用临时密钥模拟手机，相应成功日志包含 Codex request_grant、Codex grant guard 和 Codex grant profiles。真机需要重新签名并安装新版手机应用。旧手机无法批准这种申请，不要改用私有管道的「签发测试令牌」或「允许续期」。

## 可选的 ShipKey 部署审批查询

已有 ShipKey 签发站点时，按 source/docs/deploy-status.md 从 source/devkey/codex/ 的 deploy.example.toml（GitHub）和 deploy-hayabuild.example.toml 中选一份。若有独立审批页，请另行核对并配置 --approval-page。devkey_deploy 默认只提供 check_deploy，查询会把审批编号发给指定的外部站点。若愿意向 Codex 显示站点、仓库和审批页，可在 args 最后加入 --show-target，重开后先调用 get_deployment 离线核对目标。普通 Mac 授权和账号服务无需此配置。Codex 联调测试分别核对独立查询服务与本地权限服务的工具清单，不发起线上部署。需要查看真实状态时，核对完整提交和工作流。已批准或已使用都不表示部署成功。

## 按能力名申请

可按 source/docs/codex.md 使用 request_capability、add_reason 和 wait_for_approval。申请的目标从 list_capabilities 复制完整 name，等待用最新 ticket，执行用完整 requestId。更正理由后旧签名失效，核对新码并使用新票据。连接断开后无法取回原票据。不要把 ticket 发给他人。

上面的 Codex CLI 测试还会对模拟 HTTPS 代理发起一次票据申请，核对更正后的签名、等待、单次使用、恢复及结束后拒绝访问。成功时日志包含 Codex tickets。

## 同一任务内避免重复审批

更新 Mac 服务和 MCP 辅助程序后，合并 source/devkey/codex/AGENTS.example.md 的「执行前核对每一步」。在原连接用 get_status 的 step 参数查目标步骤。已有回执时不要重做，否则确认是新步骤且仍有效后，才把返回的 expectedRemaining 原样传给 mac_perform。收到旧次数错误时检查原任务，不要直接换数字。详见 source/docs/codex.md。无需重新配对 iPhone。

已有脚本可参照 source/docs/network.md 的「在脚本中监测本轮授权」与 source/devkey/examples/devkey_round.py。只在预览中演练可取消的短任务。撤销或断线时检查脚本停止，并单独核对网络恢复。

Rust 测试可按 source/docs/network.md 的「在 Rust 异步测试中监测本轮授权」使用 source/devkey 中的 round_guard。保持 Codex 原连接，仅传本轮核对编号给受信任的可取消测试。若中断，请先核对已发出的请求和本轮恢复状态，不要自动重跑。

网络测试结束后可在原 Codex 连接用 get_status 的 recovery 参数复查最后一轮。按 source/docs/codex.md 的「结束后复查最后一轮网络恢复」核对结束审计、轮次和当前设置。预览只确认模拟状态，断线后请按 source/docs/network.md 在 Mac 复查。也可提前按 source/docs/codex.md 的「断线后用独立连接核对恢复」生成只读配置 codex-recovery-config，在新连接只核对原任务的最后一轮。

复查时可在独立的 check_network_recovery 参数中加 `"observe": true`，核对 observation.stable 和三个匹配的模拟样本。命令行见 source/docs/network.md 的「连续核对最后一轮」。此结果不授予继续测试的权限。

先调用 mac_list_operations，按操作名检查 approvalPolicy 中的影响与次数上限。预览下的重启和网络设置均为模拟，单独启用的模型列表读取仍会访问外部接口。实际批准范围由 iPhone 决定。

参照 source/docs/codex.md 接入 mac_current_task、mac_update_reason 和 mac_wait_for_approval，并更新项目中的 source/devkey/codex/AGENTS.example.md 对应段落。上方 Codex 测试使用一次模拟会话批准，验证两次测试服务重启、回执找回、重复调用不重复扣减、撤销后拒绝执行。手机决定前可用原申请编号等待，默认 15 秒，seconds 可设为 0 至 50 的整数。更正等待中的理由后请在手机刷新并核对新码，原申请的目标和期限不变。测试还会验证旧签名被拒绝。重复提交操作、目标和理由完全一致的当前申请不会重新触发审批，已撤销或用完的许可仍然失效。网络操作按手机选择的单次或多轮权限执行。查询可确认同一测试设置是否继续生效，不能延长授权时间。

## 在多条申请中找到当前任务

手机最新签署的是支持详细恢复查询的网络批准时，核对原申请和核对码后，可在首页点「跟踪网络恢复」。处理另一笔申请后，可在「最近决定」核对完整编号，在原网络批准下方点「跟踪此申请的网络恢复」。即使确认回复丢失，查询也不会重发审批。手机在前台最多查询 2 分钟、24 次。多轮任务在轮次之间仍可能显示已批准，注意检查最新的启用序号。停止跟踪不会撤销授权。点「刷新申请」可核对原任务并撤销。断网、低数据模式或离开前台后，恢复时需手动开始。详见 source/docs/bridge.md 的「在前台跟踪网络恢复」。

任务结束后在「最近决定」按编号找到原批准或撤销，点「只读复查网络设置」。历史结果与这次读取分开显示。预览只检查模拟状态，不能证明系统设置或实际流量。两次检查应至少间隔 5 秒。真机步骤见 source/docs/paired.md 的「真机复查网络设置」。

开发测试使用内存加密桥和模拟 VPN。下列命令复测正常恢复、断线、迟到的结果、查询上限和撤销配对。真实签名设备另按 source/docs/paired.md 的「真机检查恢复跟踪」验收。

```sh
cargo test --locked --manifest-path source/phone/Cargo.toml --lib recovery_tracking
```

新版手机在多条申请时先显示列表。在 Codex 或 Mac 查看 checkCode，对照手机上的核对码和完整申请编号。打开详情，核实权限、目标及理由，在「本次决定发往」核对服务模式、域名、Mac ID 与原配对指纹后再决定。若可见列表有同名项目的相同操作，另核对会话和完整编号。短码只用于查找任务。回执未确认时点「核实上次决定」，再核查原任务执行结果。服务重启可查看尝试次数、返回成功次数和结果审计情况，请另行核对服务可用性。网络任务另显示最近一次启用尝试和恢复结果。预览模拟只能证明模拟执行器当时的状态。按 source/docs/paired.md 的「真机核对网络恢复」单独验收签名设备。请勿重复提交。

待审批详情会显示剩余时间。切到后台再回来，先手动刷新并重新核对。当前申请到期后，需要手动选择剩余申请。已经发出的决定可能已在 Mac 生效，切换应用不会撤回。真机检查步骤见 source/docs/paired.md 的「真机检查审批倒计时与后台切换」。

如果多份申请的操作相同，可以在签署前到「连接设置」开启「为新决定暂存任务与费用声明」。在 request_capability 中按 source/docs/codex.md 提供 title 和可选的 spend。签署后回到同一台 Mac 的「最近决定」，核对编号、动作与核对码，点「查看声明」可离线回看。申报上限不强制执行。这个选项默认关闭，开启后适用于各连接的新决定，旧记录不会补录。声明随记录在手机内存中保留最多 10 分钟，跨 Mac 汇总不显示内容。点「关闭并清除各连接的任务与费用声明」仍可保留送达查询入口。

已处理其他申请时，点「最近决定」，按完整编号和动作选回原记录。同时存在两种送达标记时，可以「只看未确认送达」。筛选不会发送请求。可点选单条记录，或在至少两条决定未确认时点「核实全部未确认决定」。只读当前 Mac，逐条核实，最多 8 条。中途可点「停止核实」。超时或切到后台后不自动继续。不要重复审批。已确认收到的决定仍可能过期或已被撤销。默认打开连接设置会清空入口。要保留当前记录，先点「最近决定」再点「切换连接时保留最近决定」。开启后每条连接可在内存中保留最多 8 个查询入口，切回原连接后手动核实。关闭保留会清空所有连接的入口，应用进程重启后默认关闭。清空入口不会撤销授权。Mac 进程只在内存中保留最近 64 条已接受的决定。两端各自保留最多 10 分钟。参见 source/docs/bridge.md 和 source/docs/paired.md。以下命令验证多条相似申请的选择、拒绝、批准一次、撤销以及超时后重新读取，使用模拟签名和内存服务。

```sh
cargo test --locked --manifest-path source/phone/Cargo.toml --lib tests::reader::
```

## Mac 和手机

1. 解压并检查 Mac 应用。应用只有 ad hoc 签名，没有 Apple 公证。若 macOS 拦截，请按 source/docs/apple.md 在本机构建，不要关闭 Gatekeeper。这个包不包含系统级守护进程，不会真正切换 DNS、VPN 或代理。

```sh
ditto -x -k DevKey-Mac.zip MacPreview
codesign --verify --strict --deep MacPreview/DevKey.app
cargo run --manifest-path source/xtask/Cargo.toml --locked -- mac-preview-check MacPreview/DevKey.app
```

   如果另行取得签名、公证并装订的正式版，请按 source/docs/release.md 验证。先用 mac-verify 取得可信下载副本的 bundle-sha256，再用 mac-installed-check 检查安装路径和权限。指定 DEVKEY_BUNDLE_SHA256 并确认 reviewed-digest matched 才能核实安装内容与下载副本一致。此处的 DevKey-Mac.zip 仅供预览，无法通过正式版检查。

2. 先在 Xcode Simulator 里启动一台空白 iPhone 模拟器，再运行以下命令。也可以直接查看首次启动截图 DevKey-Simulator.png 和模拟链接核对截图 DevKey-Pairing.png，后者只用了示例域名和公开测试密钥。模拟器应用无法安装到真机，不能用于 Face ID 或 Secure Enclave 验收。

```sh
ditto -x -k DevKey-Simulator.zip PhonePreview
xcrun simctl install booted PhonePreview/DevKey.app
xcrun simctl launch booted dev.devkey.phone
```

3. 真机联调需在开发者 Mac 本地签名，参见 source/docs/apple.md、install.md、bridge.md 与 devices.md。请将证书私钥留在钥匙串。按 source/docs/apple.md 配置本机环境后，先在 source 目录运行 `cargo run --locked --manifest-path xtask/Cargo.toml -- ios-check`，确认开发身份、有效期和目标设备，可选 ios 模式只生成 IPA。需要直接安装时，按 source/docs/apple.md 的「从终端安装到指定 iPhone」设置五个变量并运行 `cargo run --locked --manifest-path xtask/Cargo.toml -- ios-install`。确认前核对手机和 Bundle ID，避免覆盖其他应用。首次安装后请保管私有构建目录。已有配对时按 source/docs/apple.md 的「核对旧开发包后升级」使用 ios-upgrade，核对签名权限和手机当前显示的旧编号。安装后对照 Mac 的 Development build ID 与手机「连接设置」里的四组开发包编号。安装回执丢失时先按 source/docs/apple.md 复查。编号不能代替配对指纹。本包没有开发描述文件、证书或可安装到真机的 IPA。测试网关的手机审批、签发、续期与撤销参见 source/docs/grants.md。独立校验只限测试池，生产网关不得信任临时测试公钥。

准备系统策略时，先按 source/docs/install.md 的「安装前核对系统权限」在私有目录运行 `review-policy`。它不需要管理员密码，不会启动服务或操作网络。核对手机指纹、目标、审批上限及文件摘要。也可按「首次安装已审查的策略」使用 pack-policy 和 verify-policy 离线核对私有副本。上面的 policy 测试使用临时公钥和模拟目标。请勿对预览包使用 sudo。install-policy 仅供管理员在已核验的正式版中首次安装，系统服务另外批准。正式安装后，普通用户应按同一文档的「用已审查的摘要生成配置」运行 --system codex-config --reviewed，确认实际加载的策略与审核记录一致。该步骤需要已签名并完成安装的系统版。

首次仅配置网络目标时，也可用「切到系统服务 → 接入设置 → 准备首次网络策略」。核对项目、手机指纹和服务后选择本机目录。应用会读取指定目标的真实网络设置，并生成私有候选文件和未加密的 DevKey.policy。点「核验首次安装交接包」选择同时包含 stage 和 DevKey.policy 的目录。按 source/docs/install.md 的「在桌面核验交接包」独立核对来源、手机指纹、目标和摘要。复查本机网络需由目标用户另行点击。预览版不会安装系统策略。

若希望从目标 Mac 读取已预置的代理端口，可按 source/docs/install.md 的「从本机读取网络目标」在仅含 config.json 的新候选目录运行 `draft-network`。这一步读取你指定的本机网络设置，只创建候选文件。

更换网络测试目标时，可使用包内辅助程序的 review-network-update，按 source/docs/install.md 中「单独更新系统网络目标」对照已有配置与提议配置。预览版只能离线审查，不能安装系统策略或把模拟结果当作真机回滚证据。

正式版的签名、公证和安装前检查见 source/docs/release.md。预览包没有系统授权服务，无法通过正式版检查。mac-notarize 会向 Apple 发送候选应用，普通验证无需运行这个命令。发布者在提交中断后请保留原 dist 目录，先用 mac-notary-status 查询已提交候选应用的状态。

## 用 iPhone 扫码连接

先在 iPhone 点「复制配对公钥」。Mac 预览版的「接入设置」里填写项目名并粘贴公钥，点「核对首次配对指纹」。核对项目及 iPhone 上的四段指纹，一致后再点「指纹一致，初始化预览」。启用授权服务后，点「核对手机」确认实际登记的指纹。换机按 source/docs/devices.md 先撤销和停服，再点「核对换机指纹」核对新旧手机。

在 Mac「接入设置 → 扫码连接 iPhone」点「检查本机手机桥」，预览应验证 127.0.0.1 的 8791 端口。在二维码下方可单独点「检查二维码中的 HTTPS 域名」。请只检查自己管理的域名。通过后，在 iPhone 切换到蜂窝网络，刷新申请，再用 Mac 检查最近一次签名刷新的时间。Mac 检查不会产生审批，也不能证明 iPhone 已收到回复。详见包内 source/docs/bridge.md 中的「手机收不到申请时」。

配置桥接域名后，在「接入设置」输入该域名，点「显示配对二维码」。将 iPhone 上的新连接表单留空，用系统相机扫码，在 DevKey 中核对两端的六段连接指纹、域名、Mac ID 和模式。点「核对一致，填入连接」，再手动点「刷新申请」进行加密验证。仅扫描自己正在使用的 Mac 屏幕。二维码可重复读取，不要公开截图。支持手动输入。详见 source/docs/bridge.md。

保持手机在前台。点「刷新申请」后 30 秒内，在 Mac 配对二维码下点「对照 iPhone 刷新码」。两边三段码应一致。若其他收件箱读取覆盖了本次结果，先停止前台等待和多机汇总，再重新刷新并点击对照。无需输入刷新码。该步骤不会批准申请或解锁桌面。

## 一部手机连接多台 Mac

参照 source/docs/bridge.md，在「连接设置」里添加或切换最多 8 条已验证连接。每次切换后都要核对 Mac ID 和服务模式，重新查询申请。移除连接不会撤销手机权限。旧版单条记录会在升级后显示为待验证。需要配对两种模式时，使用不同域名和独立的隧道，样例见 source/docs/tunnel-preview.example.yml 和 source/docs/tunnel-system.example.yml。系统服务需另外安装公证版。验证包未配置或发布任何隧道。

若想知道哪些决定还没确认送达，先在「连接设置」开启「切换连接时保留最近决定」。有至少两条已验证连接时，点「各台 Mac 的最近决定」可离线查看各连接的记录数和未确认数。点「按签署时间查看」可跨连接翻页，或筛选未确认送达的决定。打开一笔，核对原连接和完整申请编号后再点「核实」联网查询。每条连接仅在内存中保留最近 8 条，每条最多 10 分钟。

有至少两条已验证连接时，可在「连接设置」点击「汇总全部申请」。按域名、模式和 Mac ID 找到目标。每台 Mac 的待审批记录按到期时间排列，点「下一组核对码」或「上一组核对码」在同一快照内翻组，每组最多 3 笔。找到目标后点该 Mac 下的「定位 · 核对码」。核对所选连接后点「刷新并查找申请」，点开唯一匹配项核对完整编号和理由，再本人决定。不能通过核对码直接批准。部分连接超时不会计入总数，离开前台会清除快照。详见 source/docs/bridge.md。

需要查看多个独立站点时，登录首个账号后点「多站点收件箱 → 登录另一个站点」。最多同时登录 3 个不同域名。点「汇总已登录站点」只查数量，打开队列查看编号。点选后切换到原站点并读取该笔详情。请核对按钮上的域名，退出所有会话只影响当前站点的账号。

只查看独立账号时，即使尚未配对 Mac，也可在「独立部署账号设置」登录，点「查看本站待审收件箱」。手机只查询当前站点，不访问 Mac。点队列查看编号，选一笔才读取详情。快照最长保留 1 分钟，离开前台后需重新查看。

已登录独立账号时，可选「只汇总 Mac 申请」。要同时查看云端，在至少有一条已验证连接时收起账号设置，点「汇总 Mac 与云端」。先升级账号 Worker。当前账号的模型列表和计费生成队列有待处理记录时，可分别翻页查看，每页最多 8 笔。翻页会重新查询，汇总的有效期不变。点选一笔在账号页重新查询，核对原客户端编号、核对码和完整内容后再决定。看到「未核实」时，请单独检查对应队列。收起账号设置会清除暂存回执。

配对并刷新成功后，若列表为空，可在已签名的 iPhone 上点「等待申请 · 前台最多 2 分钟」，再由 Codex 发起申请。只读取当前 Mac，收到申请后停下，仍需自己核对和审批。离开前台后不会自行恢复。

以下测试在临时数据上验证连接切换、跨机混用拒绝和旧格式读取。真实钥匙串、Apple 签名与公网连接仍需按指南真机验收。

```sh
cargo test --locked --manifest-path source/phone/Cargo.toml --lib
```

### 可选的 iPhone 审批提醒

按 source/docs/alerts.md 准备自己的专用推送密钥和签入推送权限的 iPhone 真机。Mac「接入设置 → iPhone 审批提醒」填写三个标识，核对环境后点「启动桌面提醒」。请勿在界面输入私钥或把推送密钥分发给其他用户。即使预览模式也会连接 Apple。

发送进程在线后，在 5 分钟内从已配对的 iPhone 连接设置开启提醒。可返回 Mac 概览，无需终端。桌面启动的进程最长运行 8 小时，退出 Mac 应用后停止。收到通知仍要手动刷新、核对申请和确认。模拟器包不验证真实推送。真机中断和审批验收见 source/docs/paired.md。

## 不使用签名身份先编译

在 Apple Silicon Mac 的 DevKey 目录运行 `cargo run --locked --manifest-path source/xtask/Cargo.toml -- prebuild mac`。真机目标改用 `prebuild iphone`，需要 Native Shell 0.9.0 和 aarch64-apple-ios。两条命令会编译、检查布局并清理临时应用，可复用构建缓存，不输出可安装的包。仅从受信任的源码运行。正式签名和锁屏复测详见 source/docs/apple.md 的「锁屏期间预构建」。其他受信任的 Xcode 工程可用独立工具包中的 devkey-xcode-check。要连同测试代码一起编译可在 Scheme 之后加 --build-tests。实际 UI 测试需恢复原桌面后另行运行。详见同一文档的「检查其他 Xcode 工程」。

## 解锁后为其他 Xcode 工程生成归档

对已审核且配置好 Release 签名的工程，使用独立工具包中的 devkey-xcode-archive。本人确认本次构建后按 source/docs/apple.md 的「解锁后归档其他 Xcode 工程」操作。命令会运行工程脚本并签名。只检查 Debug 编译请继续用 devkey-xcode-check。

## 在本人解锁后继续签名打包

请先审核源码，核实签名身份实际存放在哪个文件。若使用独立签名钥匙串，按下列步骤操作。请先按 source/docs/apple.md 的「等候原桌面和钥匙串后打包」完成签名预检。在 DevKey 目录运行 `cargo run --locked --manifest-path source/xtask/Cargo.toml -- mac-release --wait-desktop`，iPhone 目标把 mac-release 换成 ios。启动即同意签名。预构建后最多等 120 秒，原桌面和指定钥匙串同时恢复后自动继续。本人在原会话完成认证并保持连接直到验包结束。不要将密码交给程序。此选项不会解锁、安装或上传。

若身份使用原账户的默认文件，请阅读 source/docs/apple.md 的「使用默认文件等待本人解锁后签名」。取消设置 DEVKEY_SIGNING_KEYCHAIN，先核对默认文件中的身份。已确认本次签名时，将上方命令的最后一项换成 `--wait-default-desktop`。外部 Xcode 归档工具同样支持。工具不会修改钥匙串设置。

## 未指定独立文件时排查打包中断

在实际构建机上使用单独的 Mac 工具包。在另一终端运行 `./devkey-lock-check watch-default 300`，同时观察默认文件钥匙串和桌面。暂停操作后可用 `./devkey-lock-check wait-default-review 300` 等候本人完成认证。返回成功也仅提示人工复核，不能证明有权使用签名私钥。使用方法和可选的本地 Codex 配置见 source/docs/remote-desktop.md 的「打包时观察默认文件钥匙串」。

## 打包时使用独立签名钥匙串

构建 Mac 发布包或 iPhone 真机包时，可用 DEVKEY_SIGNING_KEYCHAIN 指定仓库外、仅构建用户可读写的钥匙串文件绝对路径。可执行 `cargo run --quiet --locked --manifest-path source/xtask/Cargo.toml -- signing-status`，只核对指定文件。构建工具在每次签名前复查，不能确认已解锁就停止。它不会解锁钥匙串。签名卡住或缺少身份时，按 source/docs/apple.md 的「使用独立签名钥匙串」核对原用户会话和访问权限。预览包无需配置。

其他本地项目可在自己的构建脚本中调用同版本 Mac 工具包的 devkey-lock-check signing-status。接入 Codex 时按 source/docs/apple.md 的「其他项目打包前检查」单独启用，工具仅检查启动时指定的文件。

在工具包中用 `./devkey-lock-check wait-signing 300` 可以等你解锁指定的独立文件。已启用 mcp --signing-keychain 时，Codex 先查到该文件锁定，再调用一次 wait_for_signing_keychain。详见 source/docs/apple.md 的「等待独立签名钥匙串解锁」。等待不签名，不改变 Mac 锁屏状态。

## Mac 锁屏检查

Mac「接入设置 → 查看远程解锁方法」可在目标机打开共享设置，在控制端打开系统自带的屏幕共享客户端。若无法打开，请用聚焦搜索「屏幕共享」。请提前核对授权用户和私网连接。操作前暂停自动输入与录制，由本人在原桌面认证。详见 source/docs/remote-desktop.md。

在 iPhone 首次配对的空白页面、已配对连接的空闲页面或当前锁屏提示下方，可点「查看 Mac 解锁方法」。分别查看连接原桌面、打包与签名或跨 Mac 测试的步骤。打开说明会清除手机当前显示的申请，返回后请手动刷新。请使用私网和已授权的屏幕共享客户端，由本人在目标 Mac 的系统登录界面认证。

只需检查一台打包机时，在该机开启限时共享，在 iPhone「连接设置」点「观察一台 Mac 锁屏」。选择已验证的连接后手动查询。本人认证后断开共享，再点「间隔 5 秒核对两次」查看是否重新锁屏。读数不能证明签名可用。详见 source/docs/remote-desktop.md 的「在 iPhone 观察一台 Mac 锁屏」。

若在打包机同时共享了钥匙串状态，断开远控后在单机观察页点「复查桌面和默认钥匙串 15 秒」或「复查桌面和所选钥匙串 15 秒」。按 Mac 上实际共享的文件类型选择。桌面或文件锁定、共享中断、文件类型不符都会提前结束复查。保持打包暂停，在原构建账户核对私钥提示和上一次构建结果。详见 source/docs/remote-desktop.md 的「打包机断开远控后同时复查桌面和钥匙串」。

两台 Mac 均已限时共享锁屏提示时，iPhone 点「连接设置」中的「对照两台 Mac 锁屏」。核对模式、域名和 Mac ID，选 A 和 B 后可点「仅核对一次」或开始观察。断开屏幕共享后，可手动点「间隔 5 秒核对两次」查看两端各自的变化。连续观察每台最多查询 12 次，总长不超过 1 分钟。点「停止观察并查看解锁方法」会清空读数并暂留选择 5 分钟。核实真实目标后由本人连接原桌面，返回后手动复查。任何一端未核实、切到后台或断网都会停止。手机不会解锁、批准或恢复输入。详见 source/docs/remote-desktop.md 的「在 iPhone 对照两台 Mac 锁屏」。

担心断开后稍晚才重锁，可先结束远控，保留 Mac 的限时提示共享，再手动点「断开后复查 15 秒」。单机或双机均可，每台最多查询 4 次，每轮读完后等 5 秒。发现锁屏或无法连续核实时会提前停止。需要新版 Mac 服务。手机不能确认屏幕共享已结束，也无法验证私钥。

两次都未见锁屏信号时，新版 Mac 和 iPhone 还会比较同一次共享内的采样记录。如果看到「两次读取间曾报告锁屏」，请保持暂停，在对应的 Mac 核对原窗口和上一步结果。切到后台、重新开启共享后请重新观察。未采到的短暂变化仍可能遗漏。详见 source/docs/remote-desktop.md 的「两次读取之间的锁屏」。

工具包的 devkey-ui-steps 可接入已有测试脚本。附 devkey_steps.py 调用示例。默认遇到锁屏即停，需要人工复核后继续时请先在独占终端用空步骤演练。参看 source/integrations/ui-checkpoints/README.md 的「让已有测试脚本逐步检查桌面」。

如果解锁时原终端已断开，可在运行前为 run_steps 指定 report。参看 source/integrations/ui-checkpoints/README.md 的「解锁后查脚本停在哪一步」。只在本机记录步骤状态，不能从记录恢复执行。

想区分锁屏是在动作前还是动作返回成功后发生，可在 Mac 工具目录先用 `./devkey-ui-rehearse step-local` 进行空步骤演练。核实受限连接后才用 step-pair。即使收到 reviewRequired，也需人工核对原窗口和本步结果，不能自动重放。

若需要在本人核对效果和输入确认期间继续观察，用 `./devkey-ui-rehearse restart-live-local`。已核实受限双机连接时可用 `restart-live-pair`。沿用原连接，等候解锁、本人确认和末尾至少 5 秒的复查共用 120 秒。出现确认提示后任一端再锁屏就停止。只演练空步骤，不会解锁 Mac 或控制窗口。

核对动作效果后，可在 Mac 工具目录用 `./devkey-ui-rehearse restart-local` 演练开新一轮，双机配置已核实时可用 restart-pair。只由本人在终端按提示核对空步骤。真实测试接入方式和重连限制见 source/integrations/ui-checkpoints/README.md。插件 0.36.0 能根据提供的记录说明步骤阶段，不代替本人确认。

本人解锁并断开手机远程控制后，保持输入、截图和录制暂停。运行 `./devkey-ui-rehearse recheck-local`，需核实两台时使用已配置的 recheck-pair。连续观察至少五秒。参阅 source/docs/remote-desktop.md 的「解锁后复查是否重锁」。即使收到 reviewRequired 也要本人核对原会话和最近一步。

提前验证手机远控断开后是否重新锁屏，可按 source/docs/remote-desktop.md 的「从锁屏前演练到断开远控」操作。使用单独下载的同版 Mac 工具包。单机先用 `./devkey-ui-rehearse cycle-local`，由本人锁屏和认证，保持其他自动化暂停。

Codex 可另选 mcp-return-local 或 mcp-return-pair。暂停输入、录制与截图后，仅调用一次 observe_ui_return，在等候本人解锁后沿用同一组连接复查 5 秒。复查时再锁屏就停止。按 source/docs/remote-desktop.md 的「等候解锁后沿用原连接复查」核对历史和结果，始终由本人核实原桌面。

更新至插件 0.29.0 后，devkey_ui 可选用 mcp-review-local 或 mcp-review-pair。每条连接可等候或复查一次。双机首轮若在 noInitialLock 的 initial 中看到 previouslyLocked，说明建立观察时该机曾报告锁屏，保持暂停。参阅 source/docs/remote-desktop.md 中的「固定配置下选择等候或复查」。

暂停输入和录制后，插件 0.28.0 可使用独立配置的 devkey_ui 一次等候本机或两台 Mac。工具包中的 devkey-ui-rehearse 支持 mcp-wait-local 和 mcp-wait-pair。双机需要已核实的专用连接。参阅 source/docs/remote-desktop.md 中的「用 Codex 同时等候两台 Mac」。任何结果都不自动恢复测试。

需要在异步等待期间检测锁屏，可先在工具目录运行 `./devkey-ui-rehearse guard-local` 演练十秒等待。双机 guard-pair 必须先核实专用连接。锁屏或断线会取消本次等待，无法撤销已发出的输入。若要在锁屏取消后继续观察原连接，可用 guard-review-local 或 guard-review-pair。收到 reviewRequired 后由本人检查原桌面，不要自动重启测试。

如需在 Rust UI 测试中停止后续步骤，参阅 source/integrations/ui-checkpoints/README.md。核对工具包后可在本机使用 `./devkey-ui-rehearse local` 演练。它不暂停其他进程，不能代替人工核实。外部测试程序可提前启动 `./devkey-ui-rehearse watch-local`，已核对专用连接时可使用 `watch-pair`。测试端应逐行读取通知，锁屏、断线、缺少记录或退出时停止后续操作。若要沿用原观察连接等候本人解锁，测试前用 follow-local 或 follow-pair，收到 lockObserved 立即暂停，reviewRequired 只提示人工复核。单机测试暂停后，可在目标机运行 `./devkey-ui-rehearse wait-local`。已核对专用观察通道时可在 A 用 wait-pair 同时等待 A 和 B。详见工具包 README.md。

若要在等待 B 时留意 A 是否锁过屏，可按 source/docs/remote-desktop.md 的「在两次查询之间观察锁屏」为指定连接启用 mcp --screen-watch，最长 5 分钟。稳定查询会重新计时。可用 wait_for_screen_interruption 等待一次中断。脚本也可运行 `./devkey-lock-check watch-screen 120`，见同文「其他测试程序接收通知」。自动输入和录制需由测试程序暂停。

在两台 Mac 上分别运行 `./devkey-lock-check screen-status`，或为 Codex 配置 `mcp --screen-only`，只读锁屏信号，不查询钥匙串。连接设置和验收步骤见 source/docs/remote-desktop.md 的「跨 Mac 测试只查锁屏」。

要区分哪台 Mac 锁屏，可在目标机的「接入设置」点「核对手机」，比对指纹后点「向此手机共享锁屏提示 15 分钟」。长时间打包或 UI 测试可选「向此手机共享锁屏提示 1 小时」，需匹配的 Mac 应用及服务。概览会显示剩余时间。手机不能续期，保持唤醒需单独开启。已配对的真机版 iPhone 应用可通过「刷新申请」查看上次读取时的锁屏信号。没有提示或未见信号时仍需人工核对。预览包内的 iOS 模拟器版本不能代替真机。详见 source/docs/remote-desktop.md。

需要判断打包停在桌面还是钥匙串时，可在目标 Mac 单独选择「共享锁屏与默认钥匙串状态 15 分钟」，在 iPhone 刷新查看。若项目使用独立文件，改点「选择签名钥匙串并共享状态 15 分钟」，核对构建命令使用的文件后确认。手机只显示文件锁定状态，不检查私钥或签名结果。这两个按钮不会发送锁屏提醒或解锁 Mac。请按 source/docs/remote-desktop.md 的默认或所选钥匙串步骤核对。

若已按 source/docs/alerts.md 配置 APNs 和签名真机，可改为在 Mac 展开「打包时也需要锁屏提醒」，选择默认或独立文件，确认共享 15 分钟。在 iPhone「连接设置 → 审批提醒」另点「本次共享锁屏时提醒一次」。仅钥匙串锁定不会触发这项推送。收到通用提醒后手动刷新核对状态。

如果只想在钥匙串锁定时收到提醒，在 Mac 展开「打包时只需钥匙串锁定提醒」，选择默认或所选文件。在桌面和文件都未锁定时，在 iPhone 为同一类型登记提醒。只锁屏不会触发。每次共享最长 15 分钟，仅能选一种提醒，最多发送一次。详见 source/docs/alerts.md。

若打包失败但文件已解锁，请在复现前开启上述文件共享并在 iPhone 开始单机或双机观察。断开远程桌面后也可手动点「间隔 5 秒核对两次」。出现「两次读取间钥匙串曾锁定」时，先核实对应 Mac 的首条签名报错。首次读取之前及 Mac 采样间隔内的短暂变化可能漏检。见 source/docs/remote-desktop.md 的「两次读取之间的钥匙串锁定」。

普通共享不发送通知。需要在 Mac 锁屏时接收一次通用提醒，可先按 source/docs/alerts.md 登记审批提醒。在目标 Mac 选择「共享 15 分钟并允许一次提醒」或「共享 1 小时并允许一次提醒」，在 iPhone 的「连接设置」点「本次共享锁屏时提醒一次」。请在锁屏前完成两端确认。收到后手动刷新并核对目标机，实际送达待真机验收。

如需在打包 DevKey 时排查锁屏，在本次构建命令前加 `DEVKEY_SIGNING_SCREEN=1`。参见 source/docs/apple.md 的「签名期间记录锁屏变化」。仅在可信终端启用，锁屏提示可能进入日志。

xtask 查询身份和解析 iPhone 描述文件各限 30 秒。所选钥匙串在查询结束时已锁定会停止打包。按 source/docs/apple.md 的「签名时卡住或失败」检查后再启动新构建。

打包中断时，按 source/docs/apple.md 的「一次排查锁屏和打包中断」同时核对控制台、独立钥匙串和签名身份。仅在需要 Codex 检查时另行配置 devkey_build。

若签名身份可见、锁屏后仍打包失败，按 source/docs/apple.md 的「对比锁屏前后的私钥访问」在构建机前台运行 devkey-signing-trial。这会请求真实私钥操作，请由本人确认。

只有 xcodebuild 文本日志时，在单独下载的 Apple Silicon 工具目录执行 `./devkey-signing-check explain-xcode < xcodebuild.log`。按 source/docs/apple.md 中的「从 Xcode 构建日志定位签名错误」核对行号、目标和具体排查项。不要把日志交给 Agent。

已保存单次 codesign 失败的标准错误时，可在工具目录运行 `./devkey-signing-check explain-failure < codesign.stderr` 离线分类。输出诊断后仍返回 2。不要发送原始日志或为分析而重签。详见 source/docs/apple.md 的「离线分析一次签名失败」。

若身份在系统默认文件钥匙串，按 MAC-TOOLS.md 的「在默认文件钥匙串核对签名身份」指定身份名称，运行 `./devkey-signing-check wait-review mac --default-file`，由本人回到原桌面后复核。不会尝试签名。

需要回原桌面处理打包时，在工具目录执行 `./devkey-signing-check wait-review mac` 或 `wait-review ios`。按 source/docs/apple.md 的「等候桌面和文件后核对签名身份」配置变量或 devkey_build_review。两项稳定后只做一次身份核对，仍需本人确认。

如需等待本人解锁独立文件，按 source/docs/apple.md 的「等待解锁并核对签名身份」设置变量，在工具目录执行 `./devkey-signing-check wait mac` 或 `wait ios`。也可为本机 Codex 配置 mcp-wait。身份可见仍需本人确认能否继续签名。

要核对已解锁的指定钥匙串中是否有唯一匹配的有效签名身份，请按 source/docs/apple.md 的「检查指定签名身份」运行 devkey-signing-check mac 或 ios。该命令不签名。identity 为 interactionBlocked 时由本人检查原构建会话，cancelled 表示查询已取消。这两种结果均应停止本轮操作。

排查锁屏期间签名中断时，先在目标 Mac 的私人终端运行同版本工具包中的 `./devkey-lock-check observe-signing 10`，根据提示由本人锁屏，约 15 秒后解锁原会话。工具只比较三个时点的文件锁定状态。选择独立文件和解释读数请见 source/docs/remote-desktop.md。

需要 Codex 等候本人解锁时，可按 source/docs/remote-desktop.md 接入可选的 devkey_desktop，先查询再等待，工具不会控制桌面。打包或屏幕共享测试中断时，在目标 Mac 使用同版本工具包中的 `./devkey-lock-check status` 分开核对桌面和默认文件钥匙串。已暂停的测试可用 `./devkey-lock-check wait-clear 300` 等候本人解锁，再手动核对原窗口。源码构建和真机验收步骤见 source/docs/remote-desktop.md。

默认关闭的「接入设置 → 锁屏期间继续开发」可让 Mac 在 15 分钟或 1 小时内避免空闲睡眠。预览模式也会实际影响耗电。可以正常锁屏、熄屏和手动停止。操作前请阅读 source/docs/paired.md 的「限时保持唤醒」，该开关不会延长手机批准的权限。

真机 iPhone 可在「查看 Mac 解锁方法 → 连接原桌面」中选择 Screens 已保存的 devkey-a 或 devkey-b。确认后由外部客户端连接，本人核对并认证。断开后可能重新锁屏，详见 source/docs/remote-desktop.md。包内模拟器应用无法在真机上安装。

首次核实手机审批链路，可在工具目录按 source/docs/paired.md 先运行 devkey-paired-check check，再用 deny 只拒绝一条模拟申请。核对 Mac 报告执行尝试为 0 次。单独通过锁屏标志预检后，可用 locked-deny 复查锁屏期间拒绝是否送达。请先读对应步骤，勿提前决定。

DevKey 不能解锁桌面。已配对的普通用户预览服务可使用同版本独立工具包的 devkey-paired-check，先按 source/docs/paired.md 进行本地只读预检，再选择手动验收方式。仅锁屏时是否能继续后台审批，需要在测试机旁按 source/docs/paired.md 操作。可先独立检查锁屏标志，无需手机。若已单独下载同版本 Apple Silicon 工具包并按其 README.md 核对，可直接在工具目录执行 `./devkey-lock-check observe`，无需编译。也可在解压后的 DevKey 目录运行下方源码命令。看到提示后在 45 秒内按 Control + Command + Q，等至少 6 秒再自行解锁。

```sh
DEVKEY_PAIRED_TEST=lock-check cargo test --locked --manifest-path source/devkey/Cargo.toml --test paired paired_preview -- --ignored --exact --nocapture
```

预检成功后，按同一文档中的 locked 步骤测试手机审批与撤销。自动化的 Codex lock rehearsal 使用模拟数据，不代表真机通过。

## 已配对 iPhone 的联调

参照 source/docs/paired.md 分两轮核验手机主动撤销与 Mac 唤醒恢复。仅在 Apple Silicon Mac 上使用已签名的真机应用、已配对的普通用户预览服务和 Codex CLI 运行。测试会在终端显示申请，请在 iPhone 核实对应的模拟目标、项目和申请编号。休眠会撤销本服务的其他授权，请先结束其他任务。上方的 paired 命令只检查测试数据，真实配对测试默认跳过。网络设置仍为模拟。

完成预览初始化后，在 Mac「接入设置」点「检查安装文件」，或以普通用户运行安装包里的 `Contents/Helpers/devkey check-install`。预览包应显示仅含预览服务文件。若检测到恢复记录，请核对并结束网络测试，保留记录。此检查只查看文件属性，签名及运行状态另行验证。详见 source/docs/install.md。

在 Mac 的「本机授权」可核对编号和核对码，单独撤销等待中、已批准或正在测试的申请。先按 source/docs/devices.md 在预览模式演练。Codex 自动化的 Codex local revoke 行对应模拟 VPN 恢复、拒绝后续轮次和加密回执查询。

升级或卸载前，在 Mac 的「接入设置」运行「升级与卸载检查」，按 source/docs/install.md 处理提示，停用并注销后再检查一次。这项检查只覆盖所选模式。两种模式都用过或不确定时，点「同时检查预览与系统」，分别处理提示。预览包无法确认系统后台任务的登记状态，曾安装系统服务时须用原正式应用复查。请停止桌面提醒，单独核对隧道登录项的加载状态和文件。注销应用服务不会自动移除隧道。前台连接和自定义入口仍需人工核实。若撤销或暂停尚未保存，保留服务进程并在本机重试。

正常停服后，在原应用包的辅助程序运行 maintenance-pin，独立保管原摘要。替换应用并核对版本和签名后，重新启动前用 maintenance-check 核对该摘要。两版都要支持此检查。失败时保留现场，不要重新生成基线。参见 source/docs/install.md 的「离线核对升级前后的授权状态」。

注销手机桥后，桌面端通过原连接复核授权服务已停止和网络恢复情况。复核失败时，手机桥可能已经关闭，请保留原应用和配置，核实当前服务并重新执行检查。应用不会自动停用重启后的进程。Mac 概览会区分模拟恢复和系统恢复，并提示应核对的目标。请勿因预览模式的恢复提示改动真实网络。隔离的重启、手机签名回执和五类网络停用测试见 source/docs/install.md 的「在预览程序上复测停用和恢复」。

换机前参照 source/docs/devices.md 核对撤销结果和网络恢复状态。上面的 --bin devkey 在临时目录验证系统策略换机、指纹拒绝和撤销记录恢复。正式系统换机仅限已公证安装的应用，由管理员停服后在 Mac 上核对新旧指纹。升级或回滚时请同时保留最近两份撤销清单和数量下限文件。

## HTTP 与 HTTPS 代理

第一次演练时，在 Mac「接入设置」初始化预览后点「创建网络测试示例」，再启用预览服务并检查网络设置。该按钮只会新建预览配置，已登记的目标保持原状。若只需单项测试，请跳过该按钮，按 source/docs/network.md 登记一个目标。network.http、network.https、network.socks 各自需要单独批准，端口相同也不会共享批准。手机会显示具体开关、服务、地址及端口。设置模拟成功不能证明流量实际通过代理。系统模式只允许切换已配置、已停用、无认证的 127.0.0.1 代理。升级两端后再使用新开关。降级前按 source/docs/install.md 检查恢复状态并处理策略。

## 真实网络操作的验收条件

上面的 system 命令只检查输入、状态和失败处理，真实操作默认跳过。codex 命令在模拟环境对 DNS、HTTP、HTTPS、SOCKS、VPN 各验证拒绝、正常结束、执行中撤销、连续三轮与轮次间撤销。验证包要求这 25 个模拟场景全部成功。需进一步验收真实设置时，请在隔离的 Apple Silicon Mac 安装独立签名、公证和装订的正式构建，配对已签名的 iPhone 应用后按 source/docs/system-network.md 逐项操作。正式版先按文档运行 installed_network_preflight，核对应用摘要、策略和已登记的网络目标。测试代理时还会检查同一服务的另外两个代理、例外列表、自动代理配置和自动发现。只读预检不申请权限，不能记为真机验收通过。正式构建的实机验收记录表位于 source/docs/network-results.csv，请复制到私有目录使用。当前包内的预览应用无法执行此流程。网络切换可能中断远程连接，请保留 Mac 本机控制权。

## 测试令牌的实时状态

上面的 preview 测试会在隔离目录中启动签发器、手机桥和独立的状态查询进程，用临时手机签名验证批准与撤销。使用自己已配对的手机时，请参照 source/docs/grants.md 显式启用测试签发器，在独立终端运行 grant-status，向 grant-test 传入本地状态端口。确认输出包含 retirementConfirmed 为 true，测试后关闭状态进程。这不会转发请求或调用模型。独立查询协议、失败条件与部署限制见 source/gateway/README.md。

## 暂停特定网关环境

按 source/docs/environments.md 在 Mac 接入设置中读取已配置环境，或在配对 iPhone 的相关申请上确认暂停。暂停覆盖这台 Mac 预览服务下该环境的所有测试令牌与模型列表授权。检查是否已经保存，恢复需要停服并在 Mac 本机操作。自动化测试包括临时密钥审批、重启后仍暂停、恢复后旧令牌失效。

## 手机签名与独立网关

DevKey-edge.zip 包含预编译的 Rust Worker，与 DevKey-accounts.zip 分开部署，两者没有共享授权。先校验整包，进入单独的空目录解压网关，核对 REVISION 和 BUILDS 中该组件的提交。按包内 README.md 和 PHONE.md 运行本地测试，检查六份配置均默认关闭。请勿将手机授权表放在账号数据库中。

两种读取模型列表的模式互斥。sk1 模式使用单独的签发方和 KV 撤销源。手机模式由 Mac 向网关提交一次签名，服务商密钥保留在云端。先按 source/edge/PHONE.md 独立核实手机审批公钥并登记。管理员可用 source/deploy/catalog/README.md 中的离线工具生成登记、启用及退役语句。手机收到申请时核对网关域名、服务商和核对码，须在申请起 60 秒内完成。失败后重新申请。Mac 本地撤销或换机时还要禁用 D1 对应记录。账号注册不会授予这些权限。

## 迁移签名密钥池

如需核验 ShipKey v1 配置，进入 source 目录按 deploy/pools/README.md 构建 devkey-pools。verify 检查公钥、版本时间、服务商和来源，preview 用模拟的可用和冷却位置预演顺序。不要输入 API 密钥或实际授权令牌。pin 会额外核对目标 Worker 的绑定名，输出签名信封的 SHA-256。工具不会上传文件或改变任何实例。

## 从整包源码重编账号服务

先独立核对工作流、BUILDS 和整包摘要。使用可信的 Linux x86_64 环境，按 source/cloud/README.md 准备 Rust 1.100.1、wasm32-unknown-unknown、worker-build 0.9.0、Bash、GNU coreutils 和 zip。在解压后的 DevKey 目录运行以下命令。

```bash
work=$(mktemp -d)
export RUSTUP_TOOLCHAIN=1.100.1
cargo build --locked --manifest-path source/deploy/review/Cargo.toml --target-dir "$work/tools"
bash source/checks/rebuild-accounts-kit.sh "$work/new-build" "$work/tools/debug/devkey-review"
```

成功时显示 Verified independent account Worker rebuild 和账号组件提交号。检查的是两个内部 ZIP 的文件内容，忽略封装时间。Rust 工具核对每份清单、Wasm、JavaScript、构建信息、四份迁移、配置模板、说明和许可证。任何内容变化都会失败。不会执行下载的 Worker、访问数据库或授权部署。组件来源可能早于组包提交，请以 BUILDS 中 DevKey-accounts.zip 对应的版本为准。

## 从整包源码重编网关

如需在独立的 Linux x86_64 主机核对网关，先验证整包来源、BUILDS 和文件摘要。按 source/edge/README.md 准备 Rust 1.100.1、wasm32-unknown-unknown 和 worker-build 0.9.0。另需 Python 3.11 或更高版本、Bash 和 GNU coreutils。在本目录运行以下命令，使用整包中的源码和新的临时目标目录。

```sh
work=$(mktemp -d)
bash source/checks/rebuild-edge-kit.sh "$work/rebuilt"
```

成功时显示 Verified independent Worker rebuild 和网关的完整提交。检查覆盖三个编译输出文件和清单重算后的替换测试，不会部署或调用服务商。若失败，请保留原件和构建目录，不要上线。此步骤无需在日常使用的 Mac 上执行。

## Apple Silicon 命令行工具包

同一提交的预览包工作流另提供 DevKey-Tools-macOS-arm64 构件，内含 devkey-xcode-archive、devkey-xcode-check、devkey-grant-check、devkey-grant、devkey-stream、devkey-review、devkey-site、devkey-accounts、devkey-tunnel、devkey-lock-check、devkey-signing-check、devkey-signing-trial、devkey-ui-rehearse、devkey-ui-steps 和 devkey-paired-check。新版受管隧道只支持当前用户的私有 Unix 套接字。升级前先停用原 TCP 登录项，再用 --private-home 生成新计划。单桥隧道的启动检查与可选登录项请看 source/deploy/tunnel/README.md。工具包单独下载，核对外部摘要、REVISION 及 source/.github/kit/MAC-TOOLS.md。十五个工具使用临时签名，未公证。如无法运行，请按源码说明自行构建，保持系统安全设置。

## 打包前核对 App Store Connect 应用

按 source/edge/ASC.md 在解包的独立网关目录运行 `node check-asc.cjs`。在可信源码目录运行 `node deploy/stream/check-asc.cjs "$EDGE_DIR"`，其中 EDGE_DIR 是上述网关目录的绝对路径。两项使用临时凭据和模拟 Apple 服务。管理员票据模式需要独立的授权签发方、撤销源和 Apple API 权限。也可在解包网关目录运行 `node check-asc-phone.cjs` 验证手机逐次批准模式。此模式单独部署，使用配对公钥、专用 D1 和 Apple API 权限。实际配置与退役步骤见 source/edge/ASC.md。只核对一个应用，不上传或发布。不要向 Agent 提供 Apple 私钥或签发种子。

## 独立的文本流测试

文本流可选 OpenAI、xAI、DeepSeek、OpenRouter 或火山方舟（北京），每个实例只启用一个固定目标，限单条用户文本和最多 64 个输出 token，可能收费。只读令牌和手机模型列表签名无法请求生成。请勿复用账号、只读网关、签发公钥、撤销源或服务商密钥。先阅读 source/edge/STREAM.md，配置本地工具后，在独立网关解包目录运行 `node check-stream.cjs` 和 `node check-stream.cjs --providers`。源码内的 Rust 客户端和离线核对步骤详见 source/deploy/stream/README.md。测试使用模拟上游验证授权到期、断流和撤销，不调用真实服务商。客户端必须把缺少 [DONE] 视作中断。直接流式模式需要单独的授权。

## iPhone 批准一次计费生成

按 source/deploy/grant/REVIEWED.md 先离线使用 devkey-grant inspect-text，随后在两个隔离 Worker 中复测。默认关闭，独立计费许可只适用于指定设备。手机核对原文、模型和输出上限后确认。原审批会话可在 Mac 领取前撤回。账号 Worker 会看到原文，待审正文加密后写入账号 D1。请按指南配置独立存储密钥、两端定时任务与只读恢复检查。新网关模板使用 d1-live，管理员须先按指南用 control-text 初始化并核实暂停与恢复。旧表升级需先清除过期明文并补充索引，切换撤销来源另有隔离与迁移步骤。单次调用即使断线也可能产生费用。独立账号 ZIP 不含附加表，须从完整包取得 source/cloud/review-schema.sql。

已完成登记的测试客户端可在一次 request-text 命令中选用 --review-qr 或 --review-link。此操作会提交正文。请先阅读 source/deploy/grant/REVIEWED.md 的「扫码或粘贴计费生成查找链接」。在手机核对同一账号、完整申请和计费范围。生成查找链接与模型列表链接分开，无法互用。已有申请按原编号查找，勿重复提交。

## 实时文本连接测试

第四种模式使用专用 WebSocket，每次只提交一条用户文本，输出最多 64 个 token。请按 source/edge/REALTIME.md 在独立网关解包目录运行 `node check-realtime.cjs`。它只连接本地模拟服务商。真实部署可能计费，必须使用独立主机、签发方、KV 和密钥。只读、手机和文本流授权均不能直接使用。缺少完成事件或正常关闭时丢弃输出。暂不支持音频、工具、会话修改或通用消息转发。

## 只读模型列表密钥池

第五种模式使用独立签名的 ShipKey v1 密钥池。先按 source/edge/POOL.md 在独立网关解包目录运行 `node check-pool.cjs`。140 次本地请求使用模拟服务商。真实部署需要专用站点、授权签发方、配置签发方、两个专用 KV 和受控服务商密钥。部署前核对 pin 输出与受信记录，不能复用其他网关密钥。每次授权请求最多发出一次上游请求，禁止客户端自动重试。切换到此模式不会使手机签名或账号会话获得密钥池权限。

第六种模式可让受信管理员通过独立 D1 轮换已审核的签名密钥池。按 source/edge/REGISTRY.md 运行 `node check-registry.cjs`，按 source/deploy/pools/README.md 验证离线发布命令。只使用 pool-migrations，绝不能指向账号、手机或另一部署的 D1。保持默认关闭。发布记录需在库外留存，停用后请新建部署。

第七和第八种模式分别在静态测试池和热更新测试池中逐次检查本站授权。请按 source/edge/LIVE.md 准备不对外开放的状态服务、GRANT_STATUS 服务绑定和账号库附加索引。升级时先关闭入口和签发，更新私有状态服务，核对账号及客户端公钥与本站登记 ID 匹配，再更新网关。先在网关包运行 `node check-live.cjs` 和 `node check-live.cjs --providers`。可选 OpenAI、Anthropic、xAI、DeepSeek、OpenRouter、Gemini、ElevenLabs、火山方舟 Ark 或 Fish Audio，每套只选一家。审批路径和配置见 source/deploy/grant/README.md。这些模式只适用于专用测试池。对指定票据执行单笔撤销的步骤见 source/deploy/grant/README.md。撤销提交后，下一次主库检查会阻止放行，已发往服务商的请求可能产生费用。

两种密钥池模式可选开启单实例成员冷却。请先在已校验的独立网关解包目录运行 `node check-cooldown.cjs`，详见 source/edge/POOL.md。默认 POOL_COOLDOWN 为 off，启用后会在下一次独立请求中跳过暂时不可用的成员。不会自动重试当前请求。多个运行实例不共享此状态，请保留额度控制。

## 可选的真实外部请求

模型列表读取默认关闭。未配置 phoneGateway 时，按 source/docs/catalog.md 单独启用后，普通用户预览服务可以在手机批准后向 OpenAI 或 Anthropic 实际发起一次 HTTPS GET，使用 Mac 钥匙串中的测试密钥。请先在隔离设备通过拒绝路径验收。上面的自动化测试使用临时凭据与回环服务器，不需要真实密钥。不要把服务商密钥放在配置、命令参数或 Codex 对话中。

管理测试密钥时，先注销预览服务。在可信的 Mac 本地终端按 source/docs/catalog.md 使用 model-key。新增、替换和移除都限定在默认钥匙串中已配置的环境和服务商。旧版用户请先检查原条目是否在其他钥匙串。本地移除后还需在服务商处撤销。Linux 复测只检查非交互调用被拒绝。

本机脚本可以按 source/docs/catalog.md 的 Bash 示例运行 models-http。该命令通过管道提供一次性的套接字路径与随机码。仅支持同用户通过 Unix 套接字读取模型列表，手机仍需单次审批。验证包复测用 curl 连接未启动服务的临时目录，检查失败时没有返回模型或保留监听。

## 独立部署和正式验收

首次让 iPhone 通过 Cloudflare Tunnel 连接 Mac 时，优先按 source/deploy/tunnel/README.md 的「单桥检查」建立私有套接字计划。可在本人终端运行 `devkey-tunnel check --json` 并附上完整计划参数，检查凭据格式、归属和权限。不要为通过检查而编辑凭据。离线通过后再核对本机桥、HTTPS 和手机签名刷新。

若需使用自己的域名，在验证包根目录按 source/deploy/README.md 生成站点模板。Rust 工具会为账号服务、Mac 预览桥与可选系统桥生成分开的配置和边缘规则草案，拒绝覆盖旧目录。只做手机配对审批时无须启用账号注册。已有隧道 UUID 时可用 prepare 只生成指定 Mac 的预览桥，多台 Mac 须使用独立隧道。启用前用相同参数运行 check，再用 cloudflared 检查跨主机和跨模式请求。工具只做离线检查，不读取隧道凭据或发布服务。

已有 ShipKey 站点的管理员可用 devkey-review shipkey-rules 离线检查原始签名清单及权限变更。公开演练样本见 source/deploy/review/tests/rules，说明见 source/deploy/review/README.md 的「离线核对 ShipKey 发布权限」。

第一次部署账号站点时，可按 source/deploy/review/README.md 的「一次准备独立账号站点」使用 devkey-review prepare-accounts。核实预览套件后，取 BUILDS 里的账号组件提交号和 SHA256SUMS 中的内层包摘要。生成新计划后运行 check-accounts，并用独立的临时目录演练三个账号。升级时可用 revise-accounts 在新目录生成候选和回退计划。准备命令不会上传或开通注册。

独立部署者升级或回滚前，可按 source/deploy/review/README.md 的「离线对比两个账号服务版本」检查当前包与候选包。devkey-review compare-accounts 从两份已核实的发布记录读取参数，无需连接云端。另行核对目标 D1 已迁移至 0004。

可选的 iPhone 离线发布审批见 source/deploy/review/README.md。多站点可按「汇总多个站点的待审申请」运行 devkey-review inbox。手机点「粘贴待审清单」后逐笔选择，签名只交回对应目录。第一段命令会检查发布工具的并发、到期、撤销和构件校验。要用当前包的账号 ZIP 和无界面手机测试签名，请执行该文档的首段联调命令。它仅管理导出的副本，不会直接上线或签发云端凭据。若要在发布端对照 GitHub 公开构建，请按同一文档的 init-github 流程建立单独的目录，并从账号构建页面下载原始构件。验证包内的账号 ZIP 是内部文件，不能代替原始构件。需要另核验导出工作流身份时，请参照 source/deploy/review/OIDC.md 从 init-oidc 开始。手动工作流仅作为模板提供。

仅限隔离测试的 Cloudflare 候选版本流程见 source/deploy/review/OIDC.md 的 init-stage。上传和导出不能共用批准。stage-worker 会申请临时权限，向已有 Worker 上传一个关闭注册的版本，再尝试撤销临时令牌。不会切换流量。请先通过模拟测试并核实账号、脚本、预览入口和隔离数据库。中断后先运行 stage-pending，按 OIDC.md 单独执行 stage-audit 和 stage-revoke。禁止用旧审批重新上传。

手动部署时可将 DevKey-accounts.zip 解压到新目录，按照其中的 README.md 校验并预检部署。需要 Node.js 24 与 Wrangler。默认关闭注册，无预设的生产域名。旧站点升级前先把模板中的 [[ratelimits]] 表合入实际配置，核对 AUTH_LIMIT 绑定和独立 namespace_id。缺少该绑定会导致注册与登录返回 503。默认在单个边缘节点上，同一站点的每个 IPv4 地址或 IPv6 /64 网络每分钟共用 30 次注册和登录额度。超限后手机提示稍后再试，退出账号仍可用。远程部署会修改所选 Cloudflare 账户的资源。账号服务与 Mac 配对独立。恢复备份后先清空待注册批准、撤销历史会话并核对停用记录，详见账号包内的备份恢复演练。

可按 source/deploy/admin/README.md 的「离线分享站点地址」从私有计划生成账号链接或二维码。iPhone 先打开「独立部署账号设置」，在未登录且账号域名为空时扫码或手动粘贴。另行向管理员核对完整域名和核对码，点「仅填入账号域名」后仍需自行注册或登录。链接不授予任何权限。

账号域名证书就绪后，按 source/deploy/admin/README.md 执行 check-https，验证登录和会话列表对空请求的拒绝响应。首次部署或更改防火墙后，建议改用 check-https --remote --all-routes 核对全部 8 条标准账号路径。此项检查不覆盖 Mac 配对或可选的云端审批。上线前还需运行 check-site，核对迁移、表结构、触发器和五项汇总。恢复到独立隔离库后另用 check-restore，并提供原快照及停用记录核实的三个预期数值。两项检查都不会自动修改数据库、配置或流量。最多 4096 个账号的小型站点可加 --roster-stdin，通过文件重定向提供独立的私有名单。只有看到 roster=verified 才表示每个账号、注册公钥及停用状态也已核对。详情见 source/deploy/admin/README.md。

新客户端也可使用管理员或指定的 iPhone 账号发放的十分钟一次性登记码。手机管理默认关闭，需额外核对 GRANT_INVITERS 名单和路径，见 source/deploy/grant/README.md。首次使用需额外建表并启用邀请路径。已开启手机发码的站点可先升级账号 Worker，再升级手机。点「邀请新客户端」中的「查看邀请登记设备」可分页核对和撤销当前目标的旧设备。不得将登记码写进云端初始化设置。恢复副本上应移除可选的 catalog_invites 表，旧授权不得随备份恢复。

如果站点已启用设备状态查询，可按 source/deploy/grant/README.md 的「让 Codex 在申请前核实设备登记」追加 --require-probe。独立检查不提交申请。与 --allow-request 同时使用时，必须在同一连接先确认设备有效且网关健康检查通过。失败或过期时请核对原站点和记录，不要自动重试。

Codex 接入独立测试站点时，请先看 source/deploy/grant/README.md 的「从 Codex 申请云端模型列表」。在可信主机上使用原设备指纹启动 devkey_cloud。离线查询、申请和联网核对手机决定可以分别测试。只查远程结果需站点单独启用 GRANT_WATCH 并仅额外放行 POST /v1/grants/watch。命令行 watch 不领取授权，wait 会在获批后实际读取。若显式开启 --allow-model-read，当前 Codex 连接可领取本次获批申请并读取一次模型列表，可能产生费用。

先更新账号 Worker，再更新手机。若模型列表批准回执丢失，可在原登录的「独立部署账号」点「查看未领取授权」。核对目标、客户端和完整编号，再查询领取状态或分两步撤回。已领取、过期和其他会话的记录不会列出。详见 source/deploy/grant/README.md 的「找回未领取的模型列表授权」。

在已启用单次计费生成的站点，可点「查看未领取计费批准」单独找回原登录批准的申请。先比对完整申请编号和客户端，再查询或确认撤回。回执无法还原正文或模型，空列表也无法证明没有计费。见 source/deploy/grant/REVIEWED.md 的「找回未领取的计费批准」。

计费生成有任务或费用声明时，签名前可以点「随本次回执保留任务与费用声明」。每次默认关闭。批准后可离线回看声明，不能据此判断是否送达或扣费。详见 source/deploy/grant/REVIEWED.md 的「随计费回执回看声明」。

在 iPhone 的「独立部署账号」页面提交批准后，可以点「暂存回执并返回」，在同一前台会话核对最多 8 笔模型列表和计费生成回执。暂存不会阻止客户端领取。收起页面或切到后台会清空列表，未确认的批准仍需在原站点核实。详见 source/deploy/grant/README.md 的「暂存多笔云端回执」。

可选的云端模型申请见 source/deploy/grant/README.md。独立的 Rust 命令需要从源码编译。先在隔离环境复测账号与网关，再登记设备。手机在独立部署账号设置中核对请求，批准后仅允许指定测试池的模型列表读取。签发默认关闭。升级已启用签发的站点时，先更新账号 Worker，按包内说明额外允许 POST /v1/grants/status，再更新手机。手机只可撤回当前回执中尚未领取的授权。关闭回执不会撤回。使用专用密钥并选择一种撤销方式。实时检查见 source/edge/LIVE.md，需要额外账号库索引和私有状态服务绑定。原 KV 模式需另行维护撤销快照。用 node deploy/grant/check.cjs "$ACCOUNTS_DIR" "$EDGE_DIR" --live 在 source 目录复测时，按签发指南先准备 Rust 和 Node 依赖。此处的手机批准无法操作 Mac 系统。

小范围试用可先将 D1 迁移至 0004，部署时将 REGISTRATION 设为 approved。新用户在真机「独立部署账号设置」中填入账号域名，点「复制本站账号 ID」。管理员核实身份和完整 ID 后，可按 source/deploy/admin/README.md 编译 devkey-accounts，先在本地演练，再选择线上账号操作。管理命令依赖 Wrangler 4.173.1 和对应的设备计划，支持查询、15 分钟注册批准、取消待用批准、保留账号并退出全部会话（logout-all）和停用。可用 review-approvals 按私有名单核对全站注册批准，再用 cancel --reviewed 只撤销核对过的那条记录。也可按账号包内说明使用 D1 控制台。用户再点「注册并登录」。可用 check-account 单独核对该账号的站点公钥绑定、启用或停用状态及会话数。换机会创建新账号，旧账号停用和 Mac 撤销配对需分别处理。

先更新账号 Worker，再更新手机。在未登录的「独立部署账号设置」中点「检查我的注册状态」。首次检查会创建本站密钥并要求生物识别，查询不消耗批准。核对域名和本站 ID，看到已获批准后再点「注册并登录」。管理员可按 source/docs/acceptance.md 的「按账号注册验收」用两部真机复核隔离和过期。

同一站点集中邀请 1 至 32 人时，按 source/deploy/admin/README.md 的「批量批准和撤回首次注册」先运行 plan-approve-list，再在 120 秒内确认 approve-list。撤回未用批准需另做 plan-cancel-list。

需要停用已注册用户时，请按 source/deploy/admin/README.md 的「停用账号并核对撤销结果」核实站点公钥与账号 ID。停用后应见 unrevoked_sessions=0。若只要求重新登录，可选 logout-all。两种操作均不撤销 Mac 配对。

退役云开发机前，可按 source/deploy/admin/README.md 的「按账号核对和撤销云端客户端」先只读比对登记清单，再按需撤销原账号下的一台设备。撤销覆盖该登记的全部路由。Mac 配对需单独处理。

先升级 Worker 并核对八条账号路径，再更新手机。登录后可点「查看其他会话」核对每次登录的短码。还有更多登录时，点「查看更早的会话」逐页查看，每页最多六个其他登录。切到后台后需要重新查看。单独退出或「退出其他会话」均需再次确认并保留当前登录。批量处理包括未显示的会话。若结果未确认，重新查看列表。「退出所有会话」会同时结束当前登录。

正式交付前的实机和部署要求见 source/docs/acceptance.md。网络恢复见 source/docs/network.md。请勿将本验证包用作主力 Mac 上的特权服务，也不要向 Codex 开放任意 sudo 权限。

### 可选的本站审批历史

仅希望用户跨登录查看最近的批准或拒绝时，先阅读 source/cloud/history/README.md 并告知用户。使用同版 Worker、管理工具和手机。在隔离站点按队列验证安装、过期清理及卸载。默认部署不执行这些脚本。闲置账号需要单独安排清理。可在账号 Worker 按队列启用每小时任务，使用同版 devkey-accounts check-history 核对过期积压。手机上的「本站审批历史」只显示决定，无法证明已领取或消费。

## 环境文件和停止检查

按 source/docs/vault-review.md 的临时目录示例运行 vault pull-plan、pull-refs 和 pull-check。只会新建 1Password 引用文件，已有文件不会替换。已有文件使用同页的独立示例验证 pull-merge-plan、pull-merge、pull-merge-check 和 pull-undo。只补空值或缺项。恢复目录保留完整原件，可能包含其他明文，请单独保护。

迁移 1Password 库或更名条目时，可按 source/docs/vault-review.md 的「更新已有的 1Password 引用」操作。保留可信的 shipkey.previous.json 和当前配置，使用 --refresh-refs 逐个指定字段。先核对 refreshPositions 和摘要，使用独立恢复目录。未识别的旧值、明文或缺项会阻止更新。

主文件更新后，若 DevKey 生成的 .envrc 仍指向旧位置，先停用 direnv，再按 source/docs/vault-review.md 的「更新已生成的 .envrc 并撤销」单独操作。指定全部导出字段和 `--from` 主文件，使用新的计划摘要及恢复目录。手写脚本不会被替换，更新和撤销都需要本人重新核对加载状态。

只需补齐已有环境文件的部分字段时，按 source/docs/vault-review.md 中「按模板补齐已有文件并撤销」操作。四步都指定同一个空白模板，确认 selectedPositions、填写和追加位置，写入时传入原计划的 selectionSha256。省略模板参数会选择全量合并。恢复目录会保留整个文件，务必放在项目外的私有位置。

保留自己的 .envrc 时，按 source/docs/vault-review.md 中的「只准备指定字段的主文件」示例使用 `--no-envrc`。已有文件可用 `pull-merge-plan --fields` 选择字段，核对 selectionSha256 后再合并。撤销需要原字段集合和独立私有恢复目录。备份可能包含其他本地值，切勿上传。

同时准备主文件与 .envrc 时，先读 source/docs/vault-review.md 的双文件示例。vault pull-set-plan、pull-set 和 pull-set-check 使用同一份完整清单和同一组选定字段。也可在三步中都用 `--template .env.dev.example` 选择已审查的空白模板，确认 templateSelected 为 true。只生成静态引用。两份文件分开写入，中断后先按原摘要检查，再决定是否补缺。

若根目录无 Wrangler 配置，且已有 .dev.vars 与主文件是同一套旧引用，按 source/docs/vault-review.md 的「同步更新已有的 .dev.vars」在四条更新命令中统一加 --with-dev-vars。需要跳过已有 .envrc 时再加 --no-envrc。中断后先用原摘要查状态，确认所有文件均已更新再恢复加载。

改动 1Password 引用位置时，若两份文件都与旧配置的生成结果完全一致，可在 source/docs/vault-review.md 的「同时更新主文件和 .envrc」中试用 vault pull-update-plan、pull-update、pull-update-status 和 pull-update-undo。先停用目录钩子并备份。两次文件交换之间可能中断，先核实 phase 再继续或撤销。不要执行恢复目录里的文件。

从命令行停止授权时，同时核对 stop 的退出码与 JSON。遇到非零先保留进程并核对网络恢复、暂停及撤销记录，详见 source/docs/install.md。停止授权不会注销服务。
