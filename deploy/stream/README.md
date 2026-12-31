# DevKey 独立文本流客户端

开发预览。Rust 程序支持 OpenAI、xAI、DeepSeek、OpenRouter 与火山方舟（北京） 的受限文本流。只连接明确指定的 DevKey 网关。服务商可能计费。需要已经部署并经管理员核实的[独立文本流实例](../../edge/STREAM.md)和外部签发方。默认没有有效的站点、签发凭据或生成授权。

另有两个独立编译的 [App Store Connect 只读工具](../../edge/ASC.md)共用本包的 HTTPS 依赖。文本生成客户端不读取 Apple 凭据。

## 构建和本地复测

从仓库根目录或完整预览包的 source 目录以普通用户运行。需要 Rust 稳定版。

```sh
export CARGO_TARGET_DIR="$(mktemp -d)"
cargo test --locked --manifest-path deploy/stream/Cargo.toml
cargo build --locked --manifest-path deploy/stream/Cargo.toml
stream="$CARGO_TARGET_DIR/debug/devkey-stream"
```

若已按[重编说明](../../docs/edge-compatibility.md#从整包复核)准备了独立构建的 Worker，可用 Node 24 和 miniflare@5.20261208.1 做隔离联测。EDGE_DIR 必须指向可信的 edge 目录，内含 build/index.js 和 build/index_bg.wasm。以下脚本会执行这份代码。不要传入未经核实的目录。

```sh
tools="$(mktemp -d)"
npm install --prefix "$tools" --no-audit --no-fund miniflare@5.20261208.1
export NODE_PATH="$tools/node_modules"
node deploy/stream/check.cjs "$EDGE_DIR"
```

脚本使用合成凭据和测试构建独有的回环地址。五个服务商各验证正常完成、缺少结束标记、预先撤销、上游处理时撤销、错误受众、重定向、压缩标头和错误媒体类型。40 组客户端测试中有 25 次模拟上游调用。正式二进制没有 HTTP 测试开关。

## 离线核对

管理员应通过可信渠道提供网关域名、环境、模式、预期模型和独立的 Ed25519 签发公钥。公钥是无填充 Base64URL。以下只使用占位符，请替换为已核实的公开值。不要使用账号站点或其他用途的公钥。

```sh
host=stream.example.com
environment=demo
mode=chat-deepseek
model=example-text
issuer=REPLACE_WITH_VERIFIED_PUBLIC_KEY
"$stream" inspect "$host" "$environment" "$mode" "$model" "$issuer"
```

inspect 不联网、不读入票据。核对输出的完整 audience、upstream、provider、model、environment 和 issuer。核实网关已使用正确的模式、模型、撤销源、额度以及计费账号。此输出仅根据本地参数计算，无法证明远端部署状态。

| 模式 | 服务商 | 网关路径 |
| --- | --- | --- |
| chat-stream | OpenAI | /openai/v1/chat/completions |
| chat-xai | xAI | /xai/v1/chat/completions |
| chat-deepseek | DeepSeek | /deepseek/v1/chat/completions |
| chat-openrouter | OpenRouter | /openrouter/v1/chat/completions |
| chat-ark | 火山方舟（北京） | /ark/api/v3/chat/completions |

模型名遵循[网关约束](../../edge/STREAM.md#选择一个服务商)。OpenRouter 需要明确的组织和模型名。网关验证模型是否等于当前部署的 CHAT_MODEL。票据只绑定接口、权限和时限，未绑定提示词、模型或某次消费。切换模型前停用并等待旧票据失效。

## 已批准的单次请求

先确定发送内容及付款方已获批准。签发方应限制服务商、完整路径、额度和时限。客户端仅接受 v1、cg- 前缀、单个 p、单字符串 aud、环境相符、有效期至多 120 秒的 Ed25519 sk1。客户端提交前校验签名，网关独立校验及查询撤销 KV。测试池模型读取、Mac 管理员授权及手机登录都不能用作计费票据。

使用可信的本地凭据代理通过匿名管道发送一份 JSON 对象到标准输入。不要在终端输入真实票据，不要将它放在命令行、环境变量、项目或日志中。输入示意如下。

```json
{"grant":"REPLACE_IN_MEMORY","text":"只回复 OK","maxTokens":32}
```

若可信代理已经将私有管道接到文件描述符 3，且已完成上述核对，可使用下列命令。默认不会创建这个管道。未提供签发服务或凭据代理时，请只运行离线核对和本地测试。

```sh
"$stream" send-approved "$host" "$environment" "$mode" "$model" "$issuer" <&3
```

- 只允许单条用户消息，最多 4096 UTF-8 字节和 1 到 64 个输出 token。客户端拒绝带 sk1. 或 sk- 的内容。该过滤不识别所有敏感信息，提交前请自行确认提示词可以交给服务商。
- 仅走 HTTPS，禁用环境代理和重定向。每次最多向网关提交一条请求，客户端不保存或续签票据。票据在有效期内可能被重复使用。服务商仍可能按输入、推理和其他项目收费。
- 接收 SSE 并在内存中缓冲至多 256 KiB。收到 stop 或 length 及 [DONE] 后才输出一行 JSON，字段是 model、text、finishReason。length 表示已到上限。只把 text 当作不可信数据。
- 缺少结束标记、异常数据、过期、撤销或断连时以非零状态退出，不输出部分结果。请求可能已在上游处理，核对用量后再决定是否重新申请。撤销无法收回已发送的内容，KV 存在传播延迟。
- 停用时先停止签发并撤销未到期票据，按网关指引关闭实例。客户端无需安装服务或修改系统网络，删除单独保存的二进制文件即可卸载。
