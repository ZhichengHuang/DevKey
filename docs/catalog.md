# iPhone 单次授权读取服务商模型列表

默认关闭。单独启用后，Mac 普通用户服务可在手机批准后访问下列两个只读接口之一。**这是实际外部 HTTPS 请求，即使 Mac 服务的 preview 为 true 也一样。** 该标志只描述系统网络更改和服务重启是否为模拟。此功能不启动模型推理，不发送提示词、项目名、申请理由、手机签名或网关令牌。服务商会收到 API 凭据及请求的网络元数据。

| provider | 唯一允许的请求 | 凭据 |
| --- | --- | --- |
| openai | `GET https://api.openai.com/v1/models` | Authorization Bearer |
| anthropic | `GET https://api.anthropic.com/v1/models` | x-api-key，版本 2023-06-01 |

当前是独立的、按次授权的本地转发功能。[测试令牌](grants.md)不能触发此调用。通用 HTTP 代理、模型生成、分页、流式响应和 WebSocket 仍待实现。只能看到服务商返回的第一页。

按[暂停和恢复网关环境](environments.md)可同时停止同一环境的模型列表与测试令牌。暂停后对应服务商从 externalModelCatalogs 中隐藏。已发出的请求无法撤回。

## 无需真实密钥的测试

在仓库根目录执行以下命令。单元测试使用临时凭据，真实的 HTTP 请求仅发给回环测试服务器。测试覆盖两种认证头、禁止跳转、错误响应和超大正文、密钥回显、重复申请以及查询钥匙串期间和请求发出后的撤销。自动化不会读取你的真实钥匙串。

```sh
cargo test --manifest-path devkey/Cargo.toml --locked --lib catalog::tests
cargo test --manifest-path phone/Cargo.toml --locked --lib external_provider_approval
cargo test --manifest-path devkey/Cargo.toml --locked --test preview local_grant_pipe_and_encrypted_phone_approval
```

已安装 Codex CLI 时还可运行首页的独立 Codex 测试，检查服务商申请在未授权和被拒绝时无法执行。该测试不会向服务商发请求。

## 真机联调

使用隔离的测试 Mac、已自行签名的同版本 iPhone 客户端和可信的开发构建。真机钥匙串提示、Face ID 与实际服务商返回尚待验收。不要配置生产账号或管理密钥。使用可随时撤销的最小权限测试密钥，在服务商支持的情况下只允许读取模型列表。

1. 按[安装说明](install.md)完成普通用户模式初始化。若服务已运行，先结束任务、确认网络已恢复并正常停用。将 [model-catalog.example.json](../devkey/macos/model-catalog.example.json) 复制为 `~/.devkey/model-catalog.json` 并只保留需要的服务商。配置文件不包含密钥。示例的 environment 为 demo，allowExternalRead 必须为 true。整个文件缺失时功能关闭，配置错误时拒绝启动。系统服务忽略此文件。
2. 在 macOS「钥匙串访问」中为当前用户的登录钥匙串新建通用密码。项目名称填写 `dev.devkey.models.v1`，账户名称为 `demo:openai` 或 `demo:anthropic`，密码填写对应测试密钥。修改环境名时，账户名冒号前的部分也要一致。仅为实际需要的服务商创建项目。不要通过命令行参数、Codex 对话、环境变量或仓库文件提供密钥。
3. 启动普通用户服务和手机桥，按[配对说明](bridge.md)连接。用安装路径下的 CLI 发起申请。例如

```sh
/Applications/DevKey.app/Contents/Helpers/devkey models openai '核对开发账号可见的模型'
```

4. 在手机刷新并核对短码、完整申请编号、Mac、服务商、环境及 GET 地址。先拒绝，确认命令失败且不读取钥匙串。新建另一次申请，按需同意一次。若 macOS 提示访问钥匙串，先检查发起进程、安装位置和签名。系统可能要求本地确认，远程审批无法替代系统要求。不得关闭钥匙串保护或允许所有应用访问。
5. 成功时 stdout 只含服务商标识、模型 ID 数组、external 与状态。建议和服务商控制台核对。未经授权、拒绝、超时、取密钥失败、返回异常或逸出范围均不得自动重试。先排查原因，确实需要时重新申请。
6. 结束后停用预览服务，移走 model-catalog.json 并重启。按需从钥匙串移除测试项目，并在服务商端撤销测试密钥。只删除配置不会撤销服务商凭据。

## 在 Codex 中使用

`mac_list_operations` 返回的 externalModelCatalogs 列出允许的真实请求。仅在用户明确要求时，用 `provider_request_models` 提交 provider 和不含敏感信息的 reason。用 `mac_status` 查询同一连接下的申请。手机 120 秒内决定，批准后 60 秒内使用 `provider_read_models`，参数只有 id。调用完成使用 `mac_finish` 结束任务。不要调用 mac_perform 来执行模型列表读取。

## 安全与限制

- 不接受自定义地址、路径、查询参数、请求体、认证头或调用方凭据。转发器固定 HTTPS 域名、证书验证、方法和路径，不使用环境代理，不跟随重定向。网络需要企业代理时请求可能失败。
- 先预留一次授权再读钥匙串，失败也消耗该次授权。授权服务在外发前与交付结果前重新检查会话和撤销。撤销无法收回已发出的请求。阻塞的钥匙串查询不会占用审批锁。一次读取最多等待约 28 秒，最多两条并发操作。
- 仅接受 HTTP 200、JSON、未压缩正文、最多 512 KiB 和 512 个受限字符的 ID。响应头、错误正文和其他字段不会传给代理。日志只记录时间、申请编号和事件。模型 ID 仍是外部数据，不要作为指令执行。
- 密钥须在本地服务进程短暂存在，使用钥匙串和敏感请求头降低泄露风险。不能防御已控制服务进程、钥匙串或用户账户的攻击者。此预览不为同一个 macOS 账户下的所有进程提供严格隔离。
