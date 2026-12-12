# 暂停和恢复网关环境

当你怀疑某个项目的授权被误用时，可以暂停这台 Mac 上指定环境的所有网关授权。环境名来自普通用户预览目录下的 gateway.json 和 model-catalog.json。两份文件可以使用相同或不同的环境名。每个环境的暂停覆盖当前服务的所有连接及服务商。

| 目标 | 暂停时发生的变化 |
| --- | --- |
| 测试令牌 | 关闭等待中和已批准的申请，停用已领取的令牌，拒绝申请、领取和续期。独立网关的下次在线查询返回失效 |
| 服务商模型列表 | 隐藏对应工具目标，拒绝新申请和未执行的读取。正在等待钥匙串的请求不能继续发送。已经发送的 HTTP 请求可能到达服务商，暂停后不再向调用方返回其结果 |
| 其他环境、DNS、代理、VPN 和服务重启 | 保留原有授权和执行状态。不同环境仍能独立申请 |
| 其他 Mac、系统服务、账号和供应商密钥 | 无变化。若要停止整台 Mac 的授权，请对每个已启用的模式执行紧急停止。若设备丢失，请按[手机撤销](devices.md)操作。密钥泄漏还需在服务商处撤销 |

本功能适用于本机预览签发器和[逐次在线校验](../gateway/README.md#实时签名校验)。网关已完成的校验和已发出的外部请求无法撤回。只读静态快照的独立网关不会接收这项暂停。不要用快照回退替代在线确认。

## 从 iPhone 暂停

1. 使用同一版本的 Mac 与已配对 iPhone。点「刷新申请」，选择等待中或已批准的测试令牌或模型列表申请。检查 Mac、项目、用户、环境名和申请编号。没有可操作申请时，在 Mac 本机暂停。
2. 点「暂停此环境的全部网关授权」，核对确认区域中的环境名，再点「确认暂停整个环境」，按系统提示完成生物识别。只想结束当前申请时，可用原有的「拒绝」或「撤销现有授权」。
3. 再次刷新并在 Mac 概览复核。签名使用审批密钥，绑定当前申请及其完整目标。申请已过期、已结束或已撤销时，旧签名无法再次使用。没有明确确认时，先在 Mac 查看实际状态。手机无法恢复环境。

## 从 Mac 暂停

在预览模式进入「接入设置 → 网关环境」，点「读取已配置环境」。选择「暂停环境 demo」并再次确认。没有已配置环境时不会显示暂停按钮。也可在预览服务在线时，从普通用户终端执行以下命令。把应用路径和 demo 替换为实际值。请用同一用户的同一配置目录操作。

```sh
helper="/Applications/DevKey.app/Contents/Helpers/devkey"
"$helper" status
"$helper" pause-environment demo
"$helper" status
```

检查 configuredEnvironments 包含预期名称。暂停命令应返回 state 为 paused、environment 为目标名称、saved 为 true。revoked 只统计本次关闭的等待中和已批准申请，重复操作可能为 0。status 的 pausedEnvironments 中应包含同一名称和保存结果。暂停操作保留原有的 stopped 状态。

**如果保存失败**，当前进程会继续阻止该环境的新旧授权。暂停记录可能尚未落盘。先隔离外部访问，不要重启服务，检查磁盘空间与文件权限，修复后在 Mac 再次暂停同一环境，确认 saved 为 true。若[停用并注销](install.md#升级与卸载检查)已经发出 stop，进程仍在时也可以重试保存，成功后仍处于停止状态。审计写入失败不会阻止撤销。没有回复时请核实状态。

## 在 Mac 离线恢复

1. 在本地确认暂停原因已排除，记录仍需保持暂停的其他环境。结束现有任务，关闭独立查询进程和外部隧道。停用预览服务会结束该服务下其他环境的连接。先检查网络测试均已恢复。
2. 在接入设置中停用并注销预览服务，确认旧进程已退出。若手工启动服务，请按[安装说明](install.md)停止并退出预览进程。出现网络恢复问题时优先按[网络恢复说明](network.md)处理。
3. 使用之前的普通用户终端变量，执行下面的命令。仅移除明确指定的暂停，服务运行中或名称不匹配会拒绝。

```sh
"$helper" resume-environment demo
```

4. 确认输出 resume-on-start，重新启用预览服务。运行 `"$helper" status`，核对指定环境已移出 pausedEnvironments，其他暂停仍在，旧申请和令牌没有恢复。再次申请必须得到新的手机授权。独立测试网关需要重新核对已轮换的签发公钥。

## 存储与边界

暂停清单位于预览目录的 paused-environments.json 和 paused-environments.mirror.json，单文件最多 16 KiB，最多保存 128 个不同环境名。两份都是当前用户所有、模式 0600 的单链接普通文件。停服后将两份和相关配置一起备份。启动时若只有一份有效文件且另一份缺失，服务补齐缺失文件。两份有效但内容不同时，保留两边列出的全部暂停。恢复过程中如果只写完一份就中断，下一次启动仍会保留另一份中的暂停。文件损坏、权限错误或不安全链接会导致启动失败。

两份文件都缺失时按未设置暂停处理。全部回滚、主动篡改或降级到旧版本都可能重新允许该环境申请。预览目录和离线命令受当前用户权限控制。拥有相同系统账户权限的程序也能修改预览策略。手机桥、实时状态接口、grants 和 Codex MCP 均不提供恢复命令。本功能不提供跨机器的管理员隔离。

## 复现自动化验证

在源码根目录使用普通用户执行。测试使用临时签名密钥、隔离目录、回环 HTTP 和模拟凭据，不改变系统网络设置。

```sh
cargo test --locked --manifest-path devkey/Cargo.toml --test preview encrypted_environment_pause_survives_restart_and_never_restores_a_lease
cargo test --locked --manifest-path devkey/Cargo.toml --test preview pause_retry_after_stop
cargo test --locked --manifest-path devkey/Cargo.toml --test manager paus
cargo test --locked --manifest-path devkey/Cargo.toml --bin devkey interrupted_resume
cargo test --locked --manifest-path devkey/Cargo.toml --lib revoke_while_keychain_or_http_is_blocked
cargo test --locked --manifest-path phone/Cargo.toml --lib phone_distinguishes_gateway_tokens_from_mac_commands
cargo test --locked --manifest-path devkey/desktop/Cargo.toml --lib pauses_match_the_exact_preview_environment_and_require_confirmation
```

真机验收使用隔离账户和仅启用[测试令牌](grants.md)的预览配置。发起 grant-test 后，在手机上选择暂停而不批准，核对该命令失败、重启后仍拒绝申请。离线恢复后重新申请，确认必须经过新一次审批。记录版本、环境、暂停保存结果和复核结论，不上传任何原始令牌、密钥或配对材料。
