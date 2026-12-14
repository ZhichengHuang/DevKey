# ShipKey 迁移进度

核对日期为 2026 年 12 月 14 日。上游基线是 [ShipKey 5f0f7d6](https://github.com/chekusu/shipkey/tree/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac)，核对时与其 main 一致。对照 [DevKey 676519f](https://github.com/ZhichengHuang/DevKey/tree/676519f)。iOS 客户端和插件按上游主仓公开说明对照，未逐屏核对独立仓库。

**DevKey 当前可以做本地 Codex 权限审批预览，尚不能整体替换 ShipKey。** 工具同名、能解析一种令牌、用虚构数据通过测试，分别代表不同程度的兼容。不要把原来的令牌、私钥、配对记录或站点配置直接搬进 DevKey。

## 从使用场景判断

| 想做的事 | 当前可以验证 | 仍缺或尚未验收 |
| --- | --- | --- |
| 在 Mac 上用 Codex 申请权限 | [绑定本机服务](codex.md)、查看影响与风险、申请、改理由、等待、取消等待、拒绝、撤销、查回执 | 上游环境级授权、跨连接票据、长期能力、远程 MCP 身份和授权配置 |
| 在手机上核对请求 | [Mac 配对和加密通道](bridge.md)、申请列表、倒计时、签名决定、撤销、跟踪恢复、[个人 APNs 提醒](alerts.md) | 真机签名和安装、Face ID、跨公网审批、锁屏推送送达。缺浏览器 Passkey、多人推送中继与多台审批设备的统一管理 |
| 给 Agent 发短期凭据 | [本机测试池](grants.md)签发、领取、续期、撤销和环境暂停。[独立账号服务](../deploy/grant/README.md)可向指定测试模型池签发短期 sk1 | 完整环境注册码、动态授权配置、多受众 JWT、按需签发各类 Cloudflare 和 Tailscale 凭据、跨节点撤销和密钥轮换 |
| 用网关调用外部服务 | [独立 Worker](../edge/README.md)按限定路由验签、检查撤销、限流、隐藏上游密钥。部分模式支持签名密钥池和在线状态检查 | 通用 SDK 转发、完整流式和 WebSocket 接口、多服务商同时路由、生产密钥池轮换与故障演练 |
| 从手机审批一次发布 | [离线审批](../deploy/review/README.md)指定账号服务 ZIP、[GitHub OIDC 核对与候选 Worker 上传](../deploy/review/OIDC.md)、临时令牌回收。签名和云端操作用隔离环境验证 | 真实 GitHub OIDC 与 Cloudflare 权限全程联调、通用在线部署签发、生产切流、Hayabuild 与更多部署资源策略 |
| 让其他人注册和独立部署 | [账号 Worker 与 D1](../cloud/README.md)、按公钥注册登录、限时批准、停用、撤销会话、[站点配置和隧道](../deploy/README.md) | 一体化自托管节点、邀请审批人、自动开通和回收租户资源、产品令牌及演示环境。账号不会自动获得任何 Mac 权限 |
| 换用其他 Agent | 本地 Codex CLI 和[可选插件](codex-plugin.md)已跑过发现、调用、卸载测试 | Codex Cloud、Claude Projects、Cursor Cloud Agents、Gemini CLI 在 CI 的完整接入，以及远程 MCP 的工作负载身份校验 |

## 8 个 MCP 工具的实际范围

原版的 [8 个工具定义](https://github.com/chekusu/shipkey/blob/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/packages/issuer/src/mcp-tools.ts) 都能在 DevKey 的 Codex 测试中发现。按用途分成三个本地服务。前者生成的会话票据不能交给另一个服务或新连接使用。

| DevKey 服务 | 对应工具 | 范围 |
| --- | --- | --- |
| devkey | get_deployment、list_capabilities、get_status | 已绑定的 Mac、已登记的目标和当前会话 |
| devkey | request_capability、add_reason、wait_for_approval | 按完整能力名申请临时权限、改理由、等待。改理由不会延长期限 |
| [devkey_grants](grant-mcp.md) | request_grant，也提供部分查询、改理由和等待工具 | 固定环境、服务商和受众的一次本机校验。Codex 拿到票据与结果，不能借此领取通用外部凭据 |
| [devkey_deploy](deploy-status.md) | check_deploy | 只查询预先指定的 ShipKey 签发站点和 GitHub 仓库，尚未与实际签发站点联调。此工具本身不能批准、签发或上线 |

可在源码根目录用 Codex CLI 0.177.3 执行 `cargo test --locked --manifest-path devkey/Cargo.toml --test codex -- --ignored --nocapture`。核对三段工具清单和测试结果。完整差异见[迁移验收表](acceptance.md#shipkey-迁移)。

## 8 个密钥管理命令的实际范围

下表按 [ShipKey CLI](https://github.com/chekusu/shipkey/tree/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/src/commands) 的用途对应，DevKey 的参数与执行方式不同。

| ShipKey | DevKey 已有部分 | 尚缺部分 |
| --- | --- | --- |
| scan | [扫描项目、模板及 Git 暴露](scan.md)，生成和合并配置草稿 | 所有真实项目的目标推断与原地配置更新兼容性 |
| list | [核对已提供的字段清单](vault-review.md)及指定范围内的原版分组输出 | 从两个已登录密钥库直接枚举全部项目 |
| set | 1Password [新建](op-create.md)、[替换](op-replace.md)、[多字段编辑](op-fields.md)，需逐项确认 | 真实库写入联调、Bitwarden 写入及跨项目批量操作 |
| push | [多文件选择、冲突检测、生成映射](push.md)和[单字段引用迁移及回退](reference.md) | 批量上传原值和多字段自动改写 .env |
| pull | [按模板生成所需引用或字段清单](vault-review.md) | 从真实库批量取值并写入明文 .env |
| status | [项目状态报告](project-status.md)关联库字段、别名、GitHub 与 Worker 名称 | 实际值比较、同步记录和过期判断。名称齐全不能证明值一致 |
| sync | [检查来源与目标名称](destinations.md)，标出缺项 | 将真实值写入 GitHub Actions 或 Cloudflare Workers 并核实结果 |
| rotate | [轮换范围、进度、恢复与归档](rotation.md) | 从服务商生成新密钥、更新库、同步各目标、验证后回收旧密钥的完整链路 |

## 网关覆盖范围

- **模型列表**可分别配置 OpenAI、Anthropic、Gemini、DeepSeek、xAI、OpenRouter。单实例选定一个环境和服务商，只取第一页模型 ID。
- **生成和流式输出**有[单次审批生成](../deploy/grant/REVIEWED.md)、[受限文本 SSE](../edge/STREAM.md) 和 [OpenAI Realtime 文本](../edge/REALTIME.md)。SSE 限 OpenAI、xAI、DeepSeek、OpenRouter 的单条文本请求。不能据此推断支持多轮、工具调用、音频或文件。
- **尚缺整条服务商路由**的上游示例包括 Ark、ElevenLabs、Fish Audio、fal、RunPod、Browser Use、App Store Connect。扫描器识别一项密钥不代表网关能调用它。
- [96 组模型列表对照](edge-compatibility.md)中，13 组转发一致，48 组双方拒绝，35 组 DevKey 额外拒绝。这是选定输入的对照结果，不能换算为迁移百分比。

## DevKey 新增的 Mac 权限管理

预登记的服务重启和 DNS、HTTP、HTTPS、SOCKS、VPN 测试属于 DevKey 的本机扩展。多轮网络权限限定同一目标，最多 5 分钟、3 轮。预览用模拟配置测试 5 类网络各 5 个场景。Mac 预览版不含系统特权服务，不能消除所有 sudo 或系统隐私授权提示。

真机验收顺序为[开发签名和指定 iPhone 安装](apple.md#从终端安装到指定-iphone)、[加密配对](bridge.md)、[用户级审批与撤销](paired.md)、[Mac 签名与公证](release.md)、[隔离网络实测](system-network.md)。每一步单独记录结果。模拟器或普通用户预览通过后，真实网络变更仍需单独验收。
