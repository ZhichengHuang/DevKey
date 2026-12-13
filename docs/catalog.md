# iPhone 单次授权读取服务商模型列表

需要让密钥只留在 Cloudflare 时，按 [手机批准云端读取](../edge/PHONE.md) 配置 phoneGateway。此模式会向所选网关发送签名、两个摘要、编号和截止时间，从发起申请到取回结果共 60 秒，不会回退到钥匙串。切换网关或修改域名后，重启预览服务并重新核对和复制 Codex 绑定。旧绑定将拒绝连接。下文为不配置 phoneGateway 的 Mac 直连流程。另有[独立 Cloudflare 网关](../edge/README.md)，采用独立签发方的短期授权及 KV 快照，不复用 Mac 钥匙串或本机测试令牌。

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
cargo test --manifest-path devkey/Cargo.toml --locked --bin devkey models_http
cargo test --manifest-path phone/Cargo.toml --locked --lib external_provider_approval
cargo test --manifest-path devkey/Cargo.toml --locked --test preview local_grant_pipe_and_encrypted_phone_approval
```

单次 HTTP 测试通过模拟控制服务验证成功响应。多进程测试使用真实的普通用户服务和模拟手机，验证请求头、临时码、断开、迟到批准及拒绝，不读取真实服务商凭据。

已安装 Codex CLI 时还可运行首页的独立 Codex 测试，检查服务商申请在未授权和被拒绝时无法执行。该测试不会向服务商发请求。

## 在 Mac 管理模型密钥

仅限普通用户预览。用于 OpenAI 与 Anthropic 的模型列表读取，不能保存 sudo 密码或 Apple 签名密钥。此命令只在本机操作，不会注册服务商密钥、测试在线有效性或批准模型列表请求。Codex、手机桥和 MCP 均无管理入口。

先按[安装说明](install.md)完成普通用户初始化。结束任务，确认已恢复网络，按[升级与卸载检查](install.md#升级与卸载检查)注销预览后台服务。手动启动的 serve 和 bridge 也要退出。仅关闭窗口或点「紧急停止」仍可能占用服务锁。已暂停的环境可以修改密钥，修改后保持暂停。

在用户的配置目录中保留有效的 model-catalog.json，见[真机联调](#真机联调)第 1 步。下面以 demo 环境的 openai 为例。在可信的 Mac 终端直接运行，必要时调整安装路径。

```sh
devkey=/Applications/DevKey.app/Contents/Helpers/devkey
"$devkey" model-key add demo openai
```

核对屏幕提示后键入 `ADD demo:openai` 并回车，再按提示两次输入相同的新测试密钥。输入不回显。密钥长度为 16 到 512 个 ASCII 字符，只接受字母、数字、点、下划线和连字符。可用 Ctrl+C 在提交前取消。不要通过对话、参数、环境变量、管道、重定向或脚本传入密钥。不要在录屏、会话录制或不受信任的伪终端中操作。终端检查无法阻止同一用户权限下的恶意进程模拟输入。若系统要求确认钥匙串访问，核对签名和路径后自行决定。

| 按需运行的命令 | 隐藏确认内容 | 结果 |
| --- | --- | --- |
| `model-key add demo openai` | `ADD demo:openai` | 仅新增，已有同名记录时失败 |
| `model-key replace demo openai` | `REPLACE demo:openai` | 只替换已有项，需两次输入新值 |
| `model-key remove demo openai` | `REMOVE demo:openai` | 只移除现有本地项，不要求输入旧值。移除结果不明确时请在钥匙串访问中复核 |

**升级与共享范围**。读取和写入均限定在当前用户的默认钥匙串，通常是登录钥匙串。通用密码的服务名为 `dev.devkey.models.v1`，账户名为环境和服务商以冒号拼接的值。旧版在多个钥匙串里搜索，新版不会回退到其他钥匙串。若原条目保存在其他位置，先核实默认钥匙串，再选用新的受限测试密钥，重新验收并在服务商处撤销旧密钥。此命令不会自动迁移或删除其他钥匙串的条目。

不同 DEVKEY_HOME 共用同一默认钥匙串时，同名账户对应同一密钥。服务锁只保护当前配置目录。不同项目应使用不同环境名。动手前先停止使用同名账户的所有服务，勿在过程中切换默认钥匙串。修改前和提交前都会检查初始化配置及目标是否在允许列表中。已删除配置或改名后请用「钥匙串访问」核对并处理旧项。不要为了清理旧项而重新开启外部访问。

### 本机验收

先用隔离账户与虚构值逐项核查。重复新增、取消、两次输入不同、指定未配置目标和服务运行期间修改都应失败。替换缺失项应失败。移除后检查同一钥匙串的其他环境、其他服务商条目及暂停状态保持原样。不要把输入或钥匙串截图附在公开报告中。

```sh
cargo test --manifest-path devkey/Cargo.toml --locked --bin devkey model_key
cargo test --manifest-path devkey/Cargo.toml --locked --test preview model_key
```

普通测试用替身验证确认、锁与策略，另测拒绝非交互调用。GitHub Actions 的 macOS 任务还在运行器临时目录创建独立钥匙串，使用合成数据验证新增、重复、替换、移除和环境隔离。开发机上跳过该临时钥匙串操作。终端隐藏输入、默认钥匙串选择、用户授权弹窗及正式签名更新仍需人工核实。

## 真机联调

使用隔离的测试 Mac、已自行签名的同版本 iPhone 客户端和可信的开发构建。真机钥匙串提示、Face ID 与实际服务商返回尚待验收。不要配置生产账号或管理密钥。使用可随时撤销的最小权限测试密钥，在服务商支持的情况下只允许读取模型列表。

1. 按[安装说明](install.md)完成普通用户模式初始化。若服务已运行，先结束任务、确认网络已恢复并正常停用。将 [model-catalog.example.json](../devkey/macos/model-catalog.example.json) 复制为 `~/.devkey/model-catalog.json` 并只保留需要的服务商。配置文件不包含密钥。示例的 environment 为 demo，allowExternalRead 必须为 true。整个文件缺失时功能关闭，配置错误时拒绝启动。系统服务忽略此文件。
2. 按[在 Mac 管理模型密钥](#在-mac-管理模型密钥)为需要的服务商添加测试密钥。也可在「钥匙串访问」中向默认钥匙串添加同名通用密码。不要把密钥写入仓库。
3. 启动普通用户服务和手机桥，按[配对说明](bridge.md)连接。用安装路径下的 CLI 发起申请。例如

```sh
/Applications/DevKey.app/Contents/Helpers/devkey models openai '核对开发账号可见的模型'
```

4. 在手机刷新并核对短码、完整申请编号、Mac、服务商、环境及 GET 地址。先拒绝，确认命令失败且不读取钥匙串。新建另一次申请，按需同意一次。若 macOS 提示访问钥匙串，先检查发起进程、安装位置和签名。系统可能要求本地确认，远程审批无法替代系统要求。不得关闭钥匙串保护或允许所有应用访问。
5. 成功时 stdout 只含服务商标识、模型 ID 数组、external 与状态。建议和服务商控制台核对。未经授权、拒绝、超时、取密钥失败、返回异常或逸出范围均不得自动重试。先排查原因，确实需要时重新申请。
6. 需要轮换时先停用预览服务，用 replace 换成新测试密钥，重启并重新批准一次，核对服务商记录后在服务商端撤销旧密钥。结束测试后再次停用，在移走 model-catalog.json 前用 remove 清理专用本地项，并在服务商端撤销剩余测试密钥。最后移走配置并重启，确认外部目标已隐藏。

## 让本机 HTTP 客户端读取一次

适用于能通过 Unix 套接字访问 HTTP 的本地测试脚本。只支持上面配置过的普通用户服务。使用前先完成[真机联调](#真机联调)的配置和拒绝测试。此命令不启动系统服务、不监听 TCP，也不需要为它创建 Cloudflare 路由。Mac 上的手机桥继续负责向已配对的 iPhone 提供待审批的请求。

在单独的 Bash 进程中运行下面的示例，需要 jq 和支持 --unix-socket、--header @- 的 curl。路径按实际安装位置修改。不要启用 shell 跟踪、curl 详细日志或管道录制。示例使用进程替换，只读描述符的一行，避免命令替换等到服务退出。服务的标准错误会显示上游地址、申请编号和核对码。**手机批准后会向指定服务商实际发出一次请求**。

```sh
set -euo pipefail
set +x
devkey=/Applications/DevKey.app/Contents/Helpers/devkey
IFS= read -r descriptor < <("$devkey" models-http openai '核对测试账号模型')
socket=$(printf '%s\n' "$descriptor" | jq -er '.socket')
printf '%s\n' "$descriptor" | jq -er '"X-DevKey-Ticket: " + .ticket' |
  curl -q --silent --show-error --fail --max-time 175 --noproxy '*' \
    --unix-socket "$socket" --http1.1 --header @- http://localhost/v1/models
unset descriptor socket
```

- 首次使用请在 iPhone 拒绝。curl 应以 22 退出。重新运行并核对环境、服务商、地址、完整编号和核对码，再决定是否同意。换 Anthropic 时只替换命令中的 openai。请勿更改 localhost 或将请求发送到网络端口。
- 客户端接收一行 JSON，其中 socket 为本次路径，ticket 为临时随机码。标准输出必须连接到管道或套接字。由调用方保证管道私有。随机码仅在本机首次连接时有效，不能代替手机签名。请勿将它写入文件、命令参数、环境变量或日志。
- 60 秒内只接受一个同用户连接，接受后立即关闭监听并移除套接字路径。即使首次请求无效，也不能重试或复用。请求头限 4096 字节和 5 秒。只接受 `GET /v1/models HTTP/1.1`、`Host: localhost`、`X-DevKey-Ticket`，可附加单个 User-Agent、Accept（*/* 或 application/json）和 Connection（close）。禁止查询、请求体、其他头、重复字段及流水线请求。收到的字节均不透传给上游。
- 成功返回 HTTP 200，例如 `{"data":[{"id":"example"}]}`，只有第一页的 ID。格式或随机码错误返回 400。未启用、未批准、控制服务离线或读取失败时统一返回 502。连接超时、提前关闭或追加数据时可能直接断开。请求送达上游后无法撤回，不能根据断连推断服务商未收到请求。
- 手机等待期间断开客户端会结束对应申请。客户端需保持双向连接直到收到响应。不要半关闭写端。套接字和随机码降低误用风险，同一账户内受控的恶意进程仍可能干扰服务。

### 单次 HTTP 验收

在隔离账户运行上面的示例，分别验证以下场景。每次从头启动新进程。

1. 先停用服务，检查返回 502。恢复服务后，把示例中的临时请求头换成固定的无效值，检查返回 400 且 iPhone 没有新申请。不要用真实服务商密钥做错误输入。
2. 恢复示例。手机看到申请后，在 Mac 终止 curl。刷新确认申请消失，旧申请无法再次批准。下一次申请的编号与核对码应更新。
3. 验证一次拒绝、一次批准。成功时核对服务商控制台记录，确认响应中只有 ID。审计只应记录时间、事件和编号。暂停 demo 环境后，下一次调用应失败，不读取钥匙串。按[环境恢复步骤](environments.md)手动恢复。
4. 测试结束后按[真机联调](#真机联调)清理配置及服务商测试凭据。不要把随机码、账号标识、API 密钥或真实模型列表上传到公开仓库。

## 在 Codex 中使用

`mac_list_operations` 返回的 externalModelCatalogs 列出允许的真实请求。仅在用户明确要求时，用 `provider_request_models` 提交 provider 和不含敏感信息的 reason。用 `mac_status` 查询同一连接下的申请。直连时手机 120 秒内决定，批准后 60 秒内使用 `provider_read_models`，参数只有 id。调用完成使用 `mac_finish` 结束任务。不要调用 mac_perform 来执行模型列表读取。

## 安全与限制

- 不接受自定义地址、路径、查询参数、请求体、认证头或调用方凭据。转发器固定 HTTPS 域名、证书验证、方法和路径，不使用环境代理，不跟随重定向。网络需要企业代理时请求可能失败。
- 先预留一次授权再读钥匙串，失败也消耗该次授权。授权服务在外发前与交付结果前重新检查会话和撤销。撤销无法收回已发出的请求。阻塞的钥匙串查询不会占用审批锁。一次读取最多等待约 28 秒，最多两条并发操作。
- 仅接受 HTTP 200、JSON、未压缩正文、最多 512 KiB 和 512 个受限字符的 ID。响应头、错误正文和其他字段不会传给代理。日志只记录时间、申请编号和事件。模型 ID 仍是外部数据，不要作为指令执行。
- 密钥须在本地服务进程短暂存在，使用钥匙串和敏感请求头降低泄露风险。不能防御已控制服务进程、钥匙串或用户账户的攻击者。此预览不为同一个 macOS 账户下的所有进程提供严格隔离。
