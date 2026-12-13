# DevKey 本地 Codex 插件

如果你希望在多个项目里按需调用 DevKey，可以把操作说明安装到当前 Codex 用户配置中。仅希望为一个项目添加说明时，可继续[合并项目示例](../devkey/codex/AGENTS.example.md)。两种方式都要先[独立绑定 Mac 权限服务](codex.md#绑定本机授权服务)。项目原有的权限限制仍然有效。

插件 0.1.0 只包含[清单](../integrations/codex/plugins/devkey/.codex-plugin/plugin.json)和[操作说明](../integrations/codex/plugins/devkey/skills/devkey/SKILL.md)。它不附带可执行程序、钩子、MCP 配置、密钥或授权链接。安装不会注册 Mac 守护进程，不会代替手机决定。它参考 [ShipKey Agent 插件](https://github.com/chekusu/shipkey-agent-plugin)的本地市场形式，当前只覆盖本机 DevKey 权限流程。远程签发站点、其他客户端、云端 Codex 以及独立的 devkey_grants 与 devkey_deploy 服务不在此插件的接入范围内。

## 安装与首次检查

使用普通用户终端和可信的 Codex CLI，自动化使用 0.177.3。在准备长期保留的已核实仓库或验证包的 source 目录中操作。先确认该目录只能由可信人员修改，并检查[市场清单](../integrations/codex/.agents/plugins/marketplace.json)和上述两个文件。请勿使用他人提供的可写目录。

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

重启 Codex 连接，在新会话的技能列表中选择 devkey:devkey，第一次只做只读检查。可以这样说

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

[复测程序](../checks/codex-plugin.py)检查插件文件清单、说明与项目示例的一致性、已安装的技能名称、状态及缓存。先单独装插件，再绑定服务，卸载后在已绑定的配置中重新安装并再次卸载。通过 Codex app-server 检查技能与 MCP 服务能分别出现和消失，实际只读调用 get_deployment 和 mac_current_task。自动化未验证模型选择技能的行为、真实用户配置合并、手机审批或真实网络变更。
