# DevKey 本地 Codex 插件

如果你希望在多个项目里按需调用 DevKey，可以把操作说明安装到当前 Codex 用户配置中。仅希望为一个项目添加说明时，可继续[合并项目示例](../devkey/codex/AGENTS.example.md)。使用 Mac 权限相关入口时，两种方式都要先[独立绑定 Mac 权限服务](codex.md#绑定本机授权服务)。项目原有的权限限制仍然有效。

插件 0.40.0 包含[清单](../integrations/codex/plugins/devkey/.codex-plugin/plugin.json)、八个技能的操作说明、[配对引导](../integrations/codex/plugins/devkey/skills/pair/agents/openai.yaml)和[单项申请的显式选择设置](../integrations/codex/plugins/devkey/skills/need/agents/openai.yaml)。它不附带可执行程序、钩子、MCP 配置、密钥或授权链接。安装不会注册 Mac 守护进程，不会代替手机决定。它参考 [ShipKey Agent 插件](https://github.com/chekusu/shipkey-agent-plugin)的本地市场形式，覆盖本机 DevKey 权限流程，以及已单独接入的 devkey_grants 的只读网关查询。插件不配置远程站点、云端 Codex 或 devkey_deploy。

0.40.0 的 `$devkey:devkey` 支持在[配对 iPhone 批准后核对 Apple 应用标识](../edge/ASC.md#用配对-iphone-批准一次核对)。先在普通用户服务配置 gateway.asc，更新绑定后再申请。每次最多核对一个预设应用，不会签名、上传或解锁桌面。

0.39.0 的 `$devkey:keys` 可[离线核对外部部署目标](deploy-status.md#发送审批编号前核对目标)，或在明确选择云端连接时比较本人提供的公开路由摘要。`$devkey:gateway` 查询本机测试池时还会核对配对与恢复标志。更新插件时请同步更新所用的辅助程序。

0.38.0 支持[沿用原连接等候解锁并复查](remote-desktop.md#等候解锁后沿用原连接复查)。需单独更新 Mac 工具包并选择 mcp-return-local 或 mcp-return-pair。插件不会打开屏幕共享或代替本人认证。

0.37.0 的 `$devkey:approve-link` 在显示本机网关查找链接前，还会核对[任务与费用声明](grant-mcp.md#核对本机校验的任务与费用)。它不会在链接旁输出声明、发起申请或执行校验。

0.36.0 可根据用户提供的[测试步骤中断记录](../integrations/ui-checkpoints/README.md#人工核对后从原计划继续)区分动作前、动作中和动作后。插件不会代替本人确认或恢复输入。无需新增 MCP 权限。

0.35.0 在 `$devkey:need` 支持[任务标题和费用声明](codex.md#在-iphone-上核对任务和费用)。只在本人明确提供时附上，不能据此限制账单。更新手机、Mac 服务及本机 Codex 绑定后可使用。

> $devkey:need 仅在项目 Demo 的预览模式下，为 Wi-Fi 上已登记的 network.https 申请一次模拟测试。理由是核对代理恢复。任务标题为代理回归测试，后续测试申报最高费用 8 美元，预计 5 美元，服务名 demo。只申请，不执行。

0.34.0 可以只等候签名文件并核对一次身份。使用新版 devkey-signing-check，按构建实际选择配置[默认文件 devkey_default_identity](apple.md#在默认文件钥匙串核对签名身份)或[独立文件 devkey_identity](apple.md#等待解锁并核对签名身份)。这两项都不检查桌面，也不能代替私钥授权。

0.33.0 会提示 Codex 逐台报告[等候解锁期间出现的重锁](remote-desktop.md#用-codex-同时等候两台-mac)。请同时更新 devkey-ui-rehearse，以便保留另一台 Mac 尚在连接时的重锁记录。

0.32.0 支持[断线后按原回执查领取和读取结果](../deploy/grant/README.md#断线后核对领取和读取结果)。使用新版 devkey-grant，在留有原始提交回执的私有对话中指定服务和目标。插件不能恢复丢失的模型列表。

0.31.0 为 `$devkey:keys` 增加了[云端客户端只读摘要](../deploy/grant/README.md#在-codex-只读核对客户端权限)。需另行配置新版 devkey-grant。插件不会安装客户端或连接服务器。

0.30.0 增加了[跨目标核对同名环境](../deploy/grant/README.md#跨目标核对同名环境)的说明。cloud-setup 只提供操作指引，清单和目标由本人在本地核对。

0.29.0 支持[固定配置下选择等候或复查](remote-desktop.md#固定配置下选择等候或复查)。新版 devkey-ui-rehearse 可同时提供两个工具，每条连接只允许选用其中一个。双机观察建立时已消失的锁屏可从 noInitialLock 中的 initial 查看。若使用旧工具，请保留原单项配置。

0.28.0 增加了[断线后用独立连接核对恢复](codex.md#断线后用独立连接核对恢复)的操作说明。需要单独配置 devkey_recovery，插件安装时不会添加连接。缺少原申请或最后一轮编号时，保持暂停，不重新执行。

0.28.0 支持[本人解锁后复查是否重锁](remote-desktop.md#解锁后复查是否重锁)。需要新版工具和独立配置的 devkey_ui。等候和复查各用自己的启动参数，不能互相代替。只能报告这次观察期间的信号，不能恢复 UI 测试。

0.26.0 支持[一次等候两台 Mac](remote-desktop.md#用-codex-同时等候两台-mac)。devkey_ui 需要另行安装并指定单机或双机范围。插件不会配置或建立 SSH 连接。

0.24.0 支持[等待原桌面和签名文件后核对一次身份](apple.md#等候桌面和文件后核对签名身份)。单独安装新版 Mac 工具并配置 devkey_build_review。可用 `$devkey:devkey 请用 devkey_build_review 等我解锁桌面和签名文件，再核对一次 Mac 签名身份，不重试打包。`

0.23.0 增加本机测试网关的待批查找。原私有对话已有该次提交回执时，可明确要求 `$devkey:approve-link 请在这次私有对话里显示刚才 devkey_grants 本机校验的查找链接，不要重发申请。` 已修订的申请还需要最近一次更正的回执。插件只通过原连接核对并显示链接，操作方法见[手机查找](grant-mcp.md#用-iphone-查找待审批的校验)。

0.22.0 可在本机测试池核对[单服务和多服务配置](grant-mcp.md#从多个测试服务中选一个)。请同时更新预览服务、Codex 辅助程序和本地插件。使用 `$devkey:gateway` 仅查询允许列表，不会代选服务、发起审批或显示票据。需要查找已提交的本机校验时，请在原 devkey_grants 连接[单独查询待批链接](grant-mcp.md#用-iphone-查找待审批的校验)。

0.21.0 补充[打包签名的交互诊断](apple.md#检查指定签名身份)。需在实际构建账户更新 devkey-signing-check。查询报告 interactionBlocked 时由本人检查原会话，报告 cancelled 时停止本轮。插件不会替你解锁钥匙串或确认系统提示。

0.20.0 增加[从 Codex 单独核对网关](../deploy/grant/README.md#从-codex-单独核对网关)。需另行绑定 devkey_gateway。插件不会自动配置网关或开启联网。

0.19.0 增加[等待锁屏或观察中断](remote-desktop.md#等待锁屏或观察中断)说明。需要在目标 Mac 上独立启用新版 devkey-lock-check 的 --screen-watch 模式。收到事件后由测试程序暂停操作，解锁仍由机主完成。

0.18.0 增加[一次排查锁屏和打包中断](apple.md#一次排查锁屏和打包中断)说明。需要用新版 devkey-signing-check 独立配置 devkey_build。

0.17.0 增加[签名钥匙串自动锁定设置](apple.md#检查签名钥匙串的自动锁定设置)说明。只在用户指定的 devkey_signing_policy 服务上查看睡眠与超时设置。需要独立安装新版 devkey-lock-check 并启用 --signing-policy。

0.16.0 增加[等待独立签名钥匙串解锁](apple.md#等待独立签名钥匙串解锁)的使用说明。须更新 devkey-lock-check 并自行启用原有的 --signing-keychain 模式。插件不会启动观察进程或修改 Codex 设置。

0.15.0 增加[两次查询之间的锁屏观察](remote-desktop.md#在两次查询之间观察锁屏)说明。只有手动配置 --screen-watch 的观察进程才会在两次查询间限时采样。旧模式保持按需读取。

0.14.0 增加[跨 Mac 测试只查锁屏](remote-desktop.md#跨-mac-测试只查锁屏)说明。仅使用已独立配置的 devkey_screen_a 和 devkey_screen_b。插件不会开启远程登录、安装观察工具或自动解锁。

0.13.0 增加[其他项目打包前的独立钥匙串检查](apple.md#其他项目打包前检查)。只有单独启用 `mcp --signing-keychain` 后才会出现 get_signing_keychain_status。插件本身不选择或解锁钥匙串。

0.12.0 增加[桌面状态和等待](remote-desktop.md#让-codex-等候解锁)说明。只排查桌面中断时，可独立配置 devkey_desktop，不必启用审批服务。升级插件不会自动配置这个接口。

0.11.0 支持在已独立配置的 devkey_cloud 原连接上[查找刚提交的模型列表申请](../deploy/grant/README.md#从原-codex-连接取得链接)。使用前请同步更新 devkey-grant 和手机应用。

0.10.0 的综合入口增加了[核对最后一轮网络恢复](codex.md#结束后复查最后一轮网络恢复)的步骤。请同时更新 Mac 服务与辅助程序。

从 0.4.0 开始，申请流程使用[一次性编号](codex.md#防止旧申请重复弹窗)。先结束原任务，确认恢复，升级 Mac 服务和 MCP 辅助程序，重新生成并合并 codex-config，更新插件后重启 Codex。缺少 requestGuard 时停止申请，核对服务和配置版本。

## 在 Codex 里选择入口

在 Codex 聊天输入框里使用下面的名称。若用终端传入提示，请用单引号保护美元符号。不要将提示当成 shell 命令执行。

| 想做什么 | 在 Codex 中输入 |
| --- | --- |
| [云环境安装](../integrations/codex/plugins/devkey/skills/cloud-setup/SKILL.md) | `$devkey:cloud-setup 说明如何生成 Codex Cloud 安装计划。不要修改环境。` |
| [手机查找](../integrations/codex/plugins/devkey/skills/approve-link/SKILL.md) | `$devkey:approve-link 帮我在已配对的手机上找到这条 Mac 待审批申请，不重新申请。` |
| [核对网关](../integrations/codex/plugins/devkey/skills/gateway/SKILL.md) | `$devkey:gateway 核对本机测试池 Demo、环境 demo 和 openai 的受众，不申请权限。` |
| [获取手机端](../integrations/codex/plugins/devkey/skills/app/SKILL.md) | `$devkey:app 怎么在自己的 iPhone 上安装开发版，能从网页打开审批吗？` |
| [配对引导](../integrations/codex/plugins/devkey/skills/pair/SKILL.md) | `$devkey:pair 只读核对 Demo 预览服务是否适合继续配对，告诉我接下来如何在自己的 Mac 上扫码。` |
| [云端客户端](../deploy/grant/README.md#在-codex-只读核对客户端权限) | `$devkey:keys 用 devkey_cloud 核对 https://accounts.example.org 上 demo 环境的 openai，列出本地记录状态和剩余查询次数，不联系签发站点。` |
| [查看权限](../integrations/codex/plugins/devkey/skills/keys/SKILL.md) | `$devkey:keys 只读核对我绑定的项目和模式，列出代理测试目标以及本连接正在等待的申请。` |
| [只申请一项](../integrations/codex/plugins/devkey/skills/need/SKILL.md) | `$devkey:need 仅在项目 Demo 的预览模式下，为 Wi-Fi 上登记的 network.https 申请一次权限。理由是核对模拟 HTTPS 代理恢复。收到审批结果后停止，不执行。` |
| [打包前检查](apple.md#其他项目打包前检查) | `$devkey:devkey 只调用 get_signing_keychain_status，检查预先指定的签名钥匙串，报告状态后停止。不要打包或签名。` |
| [限时等候](apple.md#等待独立签名钥匙串解锁) | `$devkey:devkey 检查独立签名钥匙串。若已锁定，用 wait_for_signing_keychain 等我 120 秒。只报告结果，不执行签名。` |
| [等候后连续复查](remote-desktop.md#等候解锁后沿用原连接复查) | `$devkey:devkey 两台 Mac 的输入、截图和录制已暂停。用 devkey_ui 在原连接等候两台 Mac 锁屏解除并连续复查。报告结果，不恢复测试。` |
| [双机等候](remote-desktop.md#用-codex-同时等候两台-mac) | `$devkey:devkey 已暂停两台 Mac 的输入、截图和录制。只用已配置的 devkey_ui 同时等候两台 Mac，报告哪端见过锁屏和是否需要人工复核。不要恢复操作。` |
| [桌面中断](remote-desktop.md#让-codex-等候解锁) | `$devkey:devkey 仅用已接入的 devkey_desktop 检查本机锁屏状态。如果明确锁屏，等待我解锁 120 秒，不恢复 UI 操作。` |
| [执行和恢复](../integrations/codex/plugins/devkey/skills/devkey/SKILL.md) | `$devkey:devkey 在原连接检查刚才已获批的 Demo 预览任务。编号与我指定的一致后，只执行一次模拟 HTTPS 测试，完成后核实恢复。不新建申请。` |

先查再申请。示例中的项目、模式和目标请换成自己已经核对的值。执行示例还需要提供完整原申请编号。keys 不读取密钥值，也不领取凭据。need 仅适用于明确的新申请，按原连接的当前任务核对结果，不能给整个环境增加持久权限。只想核对状态时，请单独选 keys。要连续完成申请、执行和恢复，可从一开始就使用综合入口。

- `$devkey:cloud-setup` 只提供[云开发环境步骤](../deploy/grant/README.md#云开发环境)。使用已核实的 devkey-grant 在本机生成安装计划。无需 Mac MCP 绑定。安装不会登记设备或发起审批。0.25.0 增加 [Gemini CLI 专属配置指引](../deploy/grant/README.md#接入-gemini-cli)。
- `$devkey:approve-link` 查找 Mac 申请时核对当前连接等待中的完整编号。默认请本人在 Mac 概览[扫码查找](bridge.md#扫码查找指定申请)。只有本人明确要求在私有对话中显示链接时才提供申请查找码，不读取日志或打开网址。对话会留存内容，优先使用 Mac 本地二维码。看不到 Mac 屏幕且能访问原会话时，可按[粘贴说明](bridge.md#从-codex-粘贴申请链接)在已配对 iPhone 上查找。
- 云端模型列表的示例为 `$devkey:approve-link 请在本次私有对话中显示刚才通过 devkey_cloud 申请的云端模型列表查找链接，不重提或领取。` 仅在原申请回执仍在本对话中且 MCP 连接未更换时使用。复制到 iPhone「独立部署账号设置」，点「粘贴模型列表查找链接」后手动核对。链接无法确认远端状态。
- 独立云端模型列表请求中断时，`$devkey:gateway` 只说明[如何看本机记录与继续原编号](../deploy/grant/README.md#分步申请和中断恢复)。status 不联网。wait 将在获批后读取，请本人确认后操作。
- `$devkey:gateway` 查本机测试池时，只调用 [devkey_grants](grant-mcp.md) 的 get_deployment，需另行配置此服务。已接入独立网关时，用 `$devkey:gateway 离线核对独立云网关的配置，不联网。` 只调用 devkey_gateway 的 get_gateway。显式启用 --allow-health 且本人指定目标并要求联网时，才可调用一次 check_gateway。缺少服务时提供[终端步骤](../deploy/grant/README.md#核对网关地址与连通性)。
- `$devkey:app` 仅提供公开的[真机指引](apple.md#iphone-真机)，无需接入 Mac 服务。已核实的独立工具包也提供[指南二维码与 JSON](../deploy/tunnel/README.md#查看-iphone-安装指南)。不读取手机或站点状态，不下载或安装应用。
- `$devkey:pair` 仅检查当前绑定和任务，提供操作指引。在 Mac 登记手机公钥并部署独立的 HTTPS 桥后，可在自己的终端按[单桥计划扫码](../deploy/tunnel/README.md#按计划扫码)，也可以用[桌面版](bridge.md#扫码连接-mac)。不要把二维码、配对材料或配置贴到会话。
- `$devkey:cloud-setup`、`$devkey:approve-link`、`$devkey:gateway`、`$devkey:app`、`$devkey:need` 和 `$devkey:pair` 关闭了隐式选择。在验证的 CLI 版本中，普通提示不会将它们列入自动选择菜单。需要在输入框明确选择。这个设置只影响技能加载。实际授权由绑定的 MCP 服务和手机签名决定。说明文字无法限制模型使用同一会话里的其他工具。
- 在同一个 Codex 会话继续，先核实原连接的任务编号。重新启动 Codex、切换会话或另起一次 `codex exec` 可能断开 MCP 连接，申请和批准无法转移。连接丢失时先按[任务检查](codex.md#只读检查)核实结果。不要为了找回权限重发请求。
- 放弃任务时，在原连接明确要求综合入口核对完整编号并结束该项任务。手机也可以拒绝或撤销。涉及网络变更时，在 Mac 上核实恢复。请勿将票据、原始配置、私钥或令牌贴进会话。

## 安装与首次检查

使用普通用户终端和可信的 Codex CLI，自动化使用 0.177.3。在准备长期保留的已核实仓库或验证包的 source 目录中操作。先确认该目录只能由可信人员修改，并检查[市场清单](../integrations/codex/.agents/plugins/marketplace.json)以及插件目录里的清单、四个 SKILL.md 和两份显式选择设置。请勿使用他人提供的可写目录。

使用实际工作的 CODEX_HOME。下面的安装和卸载命令会更改其中的配置与插件缓存。先备份用户配置，记录现有插件和市场。不要分享清单，里面可能有本机路径。

```sh
codex --version
codex plugin marketplace list
codex plugin list
```

若已有 devkey-local 或同名插件，先核对来源，避免覆盖。确认没有冲突后，在仓库根目录或验证包的 source 下执行。

```sh
codex plugin marketplace add "$PWD/integrations/codex" &&
  codex plugin add devkey@devkey-local &&
  codex plugin list --marketplace devkey-local --json
```

检查 installed 中的 pluginId、enabled、version 和 marketplaceSource，核实本地目录与预期一致。插件只安装到当前 Codex 用户配置。其他工作区也可能看到此说明，目标项目仍然由 MCP 绑定决定。不要根据当前工作目录猜测 Mac 正在管理哪个项目。

重启 Codex 连接，在新会话的技能列表中确认 devkey:cloud-setup、devkey:approve-link、devkey:gateway、devkey:app、devkey:pair、devkey:keys、devkey:need 和 devkey:devkey 都已启用，第一次用 devkey:keys 做只读检查。可以这样说

> 使用 DevKey，只读核对 get_deployment、list_capabilities、get_status 及 mac_current_task。说明项目、模式、绑定是否通过、有无待恢复设置和已有任务。不要申请、执行或结束任务。

核对 bindingChecked 为 true，项目和 preview 符合预期。若没有工具、已有其他任务、服务停止、手机撤销或需要恢复，先按[接入自检](codex.md#日常接入自检)排查。插件出现在技能列表里并不能确认 MCP 连接或审批状态。

## 升级和卸载

先结束自己的任务并独立确认网络已恢复。关闭相关 Codex 会话。核对安装来源和名称后执行以下命令。只有在 devkey-local 是该独立目录且没有其他插件依赖它时才移除市场。

```sh
codex plugin remove devkey@devkey-local &&
  codex plugin marketplace remove devkey-local
```

重启会话并检查技能已消失。卸载插件不会撤销授权、删除项目说明、断开已配置的 MCP 服务或卸载 Mac 应用。需要停用服务时按[升级与卸载检查](install.md#升级与卸载检查)处理。升级或移动源目录时，先按上述步骤卸载，再核对新版文件并重新安装。不要假定工作区里的更新已经进入插件缓存。

## 隔离复测

在仓库根目录使用普通用户执行以下命令。测试使用临时 HOME、CODEX_HOME、临时配对公钥、预览服务和回环模型地址，不调用模型。Codex CLI、应用和测试脚本必须来自可信来源。

```sh
cargo build --locked --manifest-path devkey/Cargo.toml --bin devkey &&
  python3 -I checks/codex-plugin.py "${CARGO_TARGET_DIR:-devkey/target}/debug/devkey"
```

[复测程序](../checks/codex-plugin.py)核对插件文件、缓存、技能名及综合入口和项目示例的一致性。临时配置只连接本机回环地址。测试服务收到 Codex 的第一次输入后立即返回 HTTP 400，不向模型提供任何回复。分别核对普通输入、明确选择八个技能及卸载后的输入，确认每次只加载对应说明。

另一组检查由测试程序直接通过 Codex app-server 调用工具。使用独立的预览服务，确认只读查询不增加审计记录，请求一次已登记的模拟 HTTPS 代理测试，检查等待中的编号、手机核对码和回执。测试最后按原编号取消，核对只有申请和结束记录。插件安装、卸载和重装不应改变独立绑定。本测试没有让模型作出工具调用决定，也没有验证真实手机批准、真实网络变更或个人配置合并。
