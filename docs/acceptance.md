# 正式交付验证清单

用可复现测试和实机证据区分开发预览与可发布版本。编译检查、模拟执行和真机验收分开记录。上游参考版本为 [ShipKey 5f0f7d6](https://github.com/chekusu/shipkey/tree/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac)。

| 范围 | 当前证据 | 正式交付前还需验证或实现 |
| --- | --- | --- |
| Codex 和 Mac 授权 | Codex CLI 发现工具、MCP 实际调用、[同一连接找回申请与历史回执](codex.md)、跨连接隔离、限时只读等待、断开辅助程序后拒绝迟到审批、撤销后重复请求不再发起审批、两次模拟重启共用一次批准、加密 HTTP 桥、模拟审批、撤销和恢复测试 | Codex 实际任务、账户隔离、安装后最小权限验证、[真机撤销与唤醒联调](paired.md) |
| 网络与服务 | Codex 下三类网络各三种模拟场景、实机入口的错误目标与失败清理检查、模拟预检、进程强制终止与重启、损坏策略、互斥锁、冲突恢复、模拟休眠与写入前过期、输出管道超时和 macOS 输出解析测试 | 隔离 Apple Silicon Mac [逐项核验真实网络变更与恢复](system-network.md)、服务重启、睡眠恢复、崩溃重启和卸载前恢复 |
| iPhone | Rust iOS 目标检查、模拟器安装和启动、签名协议、前台等待的模拟时钟与生命周期测试、界面到 Mac 内存加密查询且申请保持待审批、双 Mac 内存加密互操作及跨机签名拒绝、旧记录迁移与界面切换测试、预览换机、旧密钥拒绝、撤销副本恢复、临时目录中的系统策略换机测试 | 签名安装、Face ID 取消与重录、扫码配对、[真机前台等待与中断](paired.md#真机检查前台等待)、[真机双连接与钥匙串迁移](bridge.md#双连接验收)、同一服务支持多部手机、推送、[真机撤销、换机和重启复核](devices.md#复核与真机验收)，正式版管理员路径与策略保留检查 |
| 独立部署与注册 | iPhone 独立账号密钥、Worker/D1 本地注册与停用、短期登录、退出、跨账号隔离、[本地注册和登录限流](../cloud/README.md#注册和登录限流)及[本地备份恢复演练](../cloud/PACKAGE.md#备份恢复演练) | 真机登录、边缘节点限流与共用网络误限、账号恢复、设备管理、真实 D1 备份恢复及独立域名演练 |
| 远程连接 | Noise 双向加密、固定 Mac 公钥、跨请求替换和篡改拒绝测试 | 独立协议审查、跨公网真机测试、离线恢复和超时验证 |
| 网关授权 | [Rust 校验器](../gateway/README.md) 通过上游签发样本、密钥轮换、服务交集、环境撤销和无有效快照拒绝测试。[本地签发](grants.md) 已通过模拟手机审批、跨连接拒绝、限时续期和撤销测试。[独立实时校验](../gateway/README.md#实时签名校验)通过回环 HTTP、旧回复重放拒绝、状态服务离线和签名失效检查。[本机环境暂停](environments.md)通过模拟手机签名、跨会话撤销、保存失败重试与中断恢复测试 | 真机审批与环境暂停、跨机 HTTPS 实测、生产公钥分发与跨节点环境撤销同步、实际调用及凭据隔离 |
| 服务商 API | [模型列表](catalog.md) 使用真实回环 HTTP 验证两种认证头、重定向拒绝、响应筛选、等待钥匙串及 HTTP 期间撤销。Codex 验证拒绝路径 | macOS 钥匙串与真机签名，受限测试密钥和线上接口验收，通用转发与流式响应 |
| 发行 | 只读 CI、Rust 打包工具、iOS 描述文件样例与最小权限检查、Mac 临时签名测试程序的归档解包及签名权限比对、后台注册流程模拟、预览包签名校验、正式版拒绝路径及模拟公证回执检查 | [开发证书、目标设备名单与真机 IPA 安装](apple.md#本机签名预检)、[真实 Apple 签名、公证、装订和独立 Mac 下载验收](release.md)、升级、回滚和卸载验证 |

## 重新生成验证包

1. 确认 main 上的 Mac、手机和账号服务都有匹配的成功运行。若构件已过期，分别手动运行 [Mac](../.github/workflows/check.yml)、[iPhone](../.github/workflows/phone.yml) 或 [账号服务](../.github/workflows/accounts.yml) 的工作流。创建验证包无需 Apple 签名或 Cloudflare 凭据。
2. 等三个组件完成后，在 [DevKey preview kit](../.github/workflows/kit.yml) 的 Actions 页面选择 Run workflow，使用 main。验证包工具本身有变更时也会触发一次。普通源码更新不自动组包，避免在组件仍构建时混用版本。
3. [脚本](../.github/kit/assemble.sh) 在各工作流最近 20 次成功运行中选择本仓库 main 上的匹配构件，只接受推送或手动触发的祖先提交。它比较各自的工作流、源码、打包输入及锁文件，允许文档等无关改动。找不到匹配构件、摘要不一致、Mac 包内含系统守护进程或账号服务默认开放注册时会失败。原始工作流与摘要写入 BUILDS。
4. 组包后，[自动复测脚本](../.github/kit/test-package.sh)在新的 Linux 目录重新解压 ZIP，重新生成清单并比对，核对 BUILDS 的提交号、起始指南和本次提交的全部源码。随后从解压目录按锁文件运行服务、桌面、手机、账号、网关和打包工具测试。另用经摘要验证的 Codex CLI 0.177.3 执行 MCP 联调。测试结束再核对源码、清单和 ZIP。任一步失败都会阻止上传。测试阶段不使用组包步骤的 GH_TOKEN。
5. 下载归档后，先核对外层 SHA256SUMS。解压内部 ZIP 再核对其中的 SHA256SUMS。验证包只含版本库文件和已验证的预览构件，不使用自有 Apple 证书、描述文件、部署配置或测试数据库。摘要用于检测损坏，不能替代 Apple 签名和公证。对相同的源码提交和相同的三个原始构件，封装时统一文件时间、权限及顺序。可从组包步骤日志读取内部 DevKey-preview-kit.zip 的 SHA-256，在独立环境比较。重新编译 Apple 应用或更换构件后摘要可能变化。

### 在 Linux 复测已下载的验证包

使用可信的独立源码检出，切到与包内 BUILDS 第一行相同的完整提交，并从该提交对应的成功工作流确认 ZIP 摘要。需要稳定版 Rust、Git、GNU coreutils、unzip 和 PATH 中的 Codex CLI 0.177.3。只对自己确认来源的验证包执行以下操作。不要把未知来源的压缩包交给脚本。

在源码根目录运行。将命令中的路径替换成已下载的外层归档。脚本会解压、编译并执行源码测试，临时目录需有充足空间。复测不启动内含的 Apple 应用，也不触发真实设备操作或云端部署。

```sh
export RUNNER_TEMP="$(mktemp -d)"
export GITHUB_SHA="$(git rev-parse HEAD)"
unzip -q /path/to/outer-artifact.zip -d "$RUNNER_TEMP/output"
bash .github/kit/test-package.sh
```

检查输出中的 `test codex_discovers_and_calls_devkey ... ok` 和末行 `Rechecked source, manifest and ZIP after regression tests.`。真实 Mac 应用和 iPhone 模拟器的运行证据分别见 BUILDS 所指的 Apple 工作流。真机和系统服务测试仍需独立执行。

## ShipKey 迁移

以下功能尚未达到上游可替代水平。迁移以 Rust 实现及独立兼容测试为准。

- issuer 和 gateway 的完整签发与续期流程、权限策略同步、跨节点环境撤销与跨机撤销服务故障演练。
- HTTP、流式响应及 WebSocket 请求转发与凭据隔离，Cloudflare 和自托管节点两种运行方式。
- GitHub OIDC 与逐提交部署审批、受限的 Cloudflare 临时权限和资源配置。
- 1Password、Bitwarden、设备密钥和 .env 引用迁移，含可逆迁移和日志脱敏。
- 手机和网页审批、Passkey、通知、CLI 与多代理接入。
