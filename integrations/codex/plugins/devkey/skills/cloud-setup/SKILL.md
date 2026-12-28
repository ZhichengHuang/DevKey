---
name: cloud-setup
description: 仅在用户显式选择时，说明如何为六类 Linux 云开发环境生成 DevKey 的安装计划并核实公开路由。
---

## 云开发环境安装计划

此入口只提供操作说明。不要运行命令、读取配置、调用 MCP、改写用户环境、连接站点、生成密钥或发起审批。不要向用户索取账号 ID、环境密钥、令牌、私钥、配置原文或截图。

1. 根据本人指定的平台选择 codex、claude、cursor、copilot、gemini 或 generic。未指定平台时先确认。此流程只安装独立测试网关客户端，没有远程 Mac 管理权限。需要 Linux、Bash、Git、GNU coreutils、tar、稳定版 Rust 和编译工具。
2. 引导本人在已核实的 Apple Silicon 独立工具包目录准备 route.json，只含 site、target 及其 gateway、provider、environment、issuer 公钥，按 GRANT.md 的云开发环境章节核对。不要包含 owner 或任何秘密。先核对整包摘要、REVISION 及其对应的公开提交。提供此命令，把 PLATFORM 换成已选平台，提交号由本人本地读取。
   `./devkey-grant cloud-setup --platform PLATFORM --ref "$(cat REVISION)" < route.json`
   若本人有多条路由，改为说明 GRANT.md 中的「跨目标核对同名环境」。由本人在本地用 `./devkey-grant cloud-routes < routes.json` 核对每项目标和同名数量，然后用 `./devkey-grant cloud-setup --platform PLATFORM --ref "$(cat REVISION)" --inventory SHA256 RESOURCE < routes.json` 选出一条路由。SHA256 和 RESOURCE 必须分别来自已核对的清单摘要和目标完整编号。不要按环境名或顺序猜选，不在对话中索取清单，不自动更新摘要。清单有变化时停止并重新核对。
3. 让本人审阅输出的构建来源、域名、环境、路径、脚本及安装位置。Codex 和 Claude 使用环境设置中的初始化脚本，Cursor 合并 install 字段和脚本，Copilot 需审阅默认分支的设置工作流，Gemini CLI 使用专属 Linux 作业和独立配置，通用容器运行 Bash 脚本。不要覆盖已有设置。只在可信环境中构建。没有写入长期密钥或自动续期的步骤。
4. 在新任务用计划里的 cloud-route 命令比对本机公开路由摘要。它不证明连通、设备登记或权限生效。需要申请时，由本人和管理员按 GRANT.md 另行登记普通用户的私有客户端，手机逐次核对。禁止让代理保存或传出设备密钥。使用共享容器或不能隔离用户时止于公开检查。
5. 已登记的专属环境重建后，指导本人用此前独立保存的指纹核实原客户端和申请记录。若设备密钥已由管理员单独挂载，参阅 GRANT.md 的「独立只读密钥目录」。身份不符或记录意外丢失时停止，不自动初始化、登记、复制密钥或重发申请。
6. Gemini CLI 只引导本人在可信的专属测试环境按 GRANT.md 使用 gemini-config 和 gemini-check。默认仅核对本地状态。不要自动启用提交或轮询，不要自动信任文件夹、工具或覆盖已有配置。Connected 仅表示 MCP 已连接。
