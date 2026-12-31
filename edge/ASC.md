# 核对 App Store Connect 的应用标识

开发预览。打包前可以检查 App Store Connect 中一个已知的 Apple 数字 App ID 是否与预期的 Bundle ID 一致。适合核对开发版和正式版是否指向各自的应用。不能检查本地签名身份、描述文件、TestFlight 构建或上架状态。

每个独立 Worker 只接受一个环境和一个固定应用。可选[配对 iPhone 批准一次核对](#用配对-iphone-批准一次核对)或[管理员签发短期票据](#分开保管三类凭据)。前者仅接受 `POST /v1/phone-asc`，后者仅接受 `GET /asc/v1/apps/{数字ID}`。查询参数、其他应用、用户、邀请和写入请求均不可用。不接收上传、安装或发布任务。原版 ShipKey 的 [asc 配置](https://github.com/chekusu/shipkey/blob/173d037eb1e9eecea939e1b47850de7bdbc054a8/packages/gateway/src/providers.ts#L80-L88)和 [JWT 签名实现](https://github.com/chekusu/shipkey/blob/173d037eb1e9eecea939e1b47850de7bdbc054a8/packages/gateway/src/jwt.ts)用于对照。DevKey 以 Rust 实现了其中一个只读操作。

## 先做本地验证

使用整包的 source 目录或可信仓库。工具和测试共用 deploy/stream 的 Rust HTTPS 依赖，执行核对时不会生成文本或使用模型服务商。

```sh
cargo build --locked --manifest-path deploy/stream/Cargo.toml --example devkey-asc --example devkey-asc-issuer
```

设置好 [Worker 测试依赖](README.md)后，将 EDGE_DIR 指向已验证的独立网关解包目录，内含 build/index.js 和 build/index_bg.wasm。以下两项均用本地 workerd、临时密钥及模拟 Apple 响应。不要为测试提供真实密钥。

```sh
(cd "$EDGE_DIR" && node check-asc.cjs)
node deploy/stream/check-asc.cjs "$EDGE_DIR"
```

第一项在本地验证 56 次请求，包括个人与团队两种 API 密钥的 JWT、限流、拒绝其他路径、过期、查询期间撤销、重定向、错误或过大响应。第二项运行 Rust 签发工具、客户端和 Worker 的 10 组联调，检查 6 次模拟 Apple 请求。测试专用的回环适配器不在普通客户端中。另有 9 组使用固定版本 ShipKey 签名库的[兼容性测试](https://github.com/ZhichengHuang/DevKey/blob/main/checks/shipkey-asc.cjs)。签发规则、个人 API 密钥以及 Apple 服务端的 scope 接受情况均需独立验收。

## 用配对 iPhone 批准一次核对

这个模式只需已配对的普通用户版 Mac、iPhone 和专用 Worker。Mac 不读取 Apple 私钥或本地签名钥匙串。**锁屏时若 Mac 保持唤醒、服务仍运行且网络可用，可以尝试这项查询。** 查询成功不表示 Mac 已解锁、私钥可访问或构建可上传。真实锁屏行为需要单独验证。

1. 在已验证的网关解包目录运行 `node check-asc-phone.cjs`。本地 60 次隔离请求覆盖两类临时 Apple 凭据、并发重放、错应用、期间撤销与失败后再次提交。再运行 `wrangler deploy --dry-run --config wrangler.asc-phone.example.toml`。这两步无需线上凭据。
2. 在独立测试账号复制该模板到私有配置，替换域名、应用数字 ID、Bundle ID、环境、两个未使用的限流编号和新 D1 的名称及 ID。保持 disabled，在这个专用数据库执行一次 migrations/0001_phone.sql。核对两张空表。先离线检查，再部署关闭状态的 Worker，绑定专属域名。仅为这个实例配置下文说明的 ASC_PRIVATE_KEY Secret。无需签发种子、KV、模型密钥或账号服务。关闭缓存、公开预览、请求体及授权头日志。
3. 在 Mac 核实配对，停止普通用户服务。请使用独立的开发预览环境。以下配置占用 `~/.devkey/model-catalog.json` 的外部读取位置，不能同时启用模型列表。原来有配置时先妥善备份，勿覆盖他人设置。保存为当前用户所有，权限 0600。替换为与网关完全相同的值。

```json
{"allowExternalRead":true,"providers":[],"phoneGateway":"asc-phone.example.com","environment":"demo","asc":{"appId":"1234567890","bundleId":"org.example.DevKey"}}
```

4. 在服务停用期间运行 `devkey catalog-binding`。核对 Mac、用户、项目、完整目标和 iPhone 的批准公钥。参照 [登记工具](https://github.com/ZhichengHuang/DevKey/blob/main/deploy/catalog/README.md) 从独立来源取得公钥和指纹，分别生成、检查并执行 stage 和 enable 两条语句。先核对新增行 enabled 为 0，再单独启用。每个绑定单独登记。
5. 在核实过的专用实例设 `CATALOG_STATE = "asc-phone"` 并重新检查和部署。启动 Mac 预览服务和桥接。按当前配置重新生成 Codex 连接，旧连接配置不可沿用。先用 `devkey asc-check "打包前核实目标应用"` 请求一次并在手机拒绝，核对没有 Apple 请求。再申请，核实手机显示的 Mac、核对码、网关、环境、数字 ID 和 Bundle ID，选择「允许核对一次 Apple 应用」。从申请起共 60 秒。成功时只返回这两个配置值、external 和 spent 状态。失败或不确定时不要自动重试。
6. Codex 可在同一条已绑定连接调用 `list_capabilities`，仅在出现 `gateway.asc` 时用 `asc_request` 提交 reason。展示完整申请编号、核对码和目标。用 `mac_wait_for_approval` 或 `mac_status` 观察。只有 active 时才用原 id 调用一次 `asc_check`，最后以该 id 调用 `mac_finish` 并核对清理结果。Agent 不能指定应用、域名或凭据。

网关收到绑定摘要、申请摘要、编号、期限和签名。签名绑定完整目标和原 Mac 申请。网关验证已登记的手机公钥和摘要，无法独立确认本地进程、申请理由或 Face ID。保护传输和终端，泄漏的有效证明可能被抢先使用。D1 在上游调用前占用编号，即使失败也不会释放。返回前复核登记与时间。已经发送的查询无法收回。

**暂停和卸载。** Mac 的撤销和暂停不会同步更新 D1。丢失手机时先在 D1 禁用该行，再撤销本机配对。永久退役使用 retire，保留已用编号和撤销记录。停止实例时关闭入口、改回 disabled、撤销专用 Apple 密钥并移除 Secret。停服后移除专用本机配置或恢复核实过的备份，重启并更新 Codex 绑定。升级和回滚均应保留同一 D1，详见 [手机网关维护](PHONE.md#安全边界与维护)。

## 分开保管三类凭据

以下为管理员签发 sk1 的独立模式。

| 凭据 | 由谁持有 | 用途 |
| --- | --- | --- |
| App Store Connect API 密钥 | 管理员保管原件，专用 Worker 的加密 Secret 保存副本 | 签名请求 Apple |
| 独立 Ed25519 签发种子 | 只有受信签发方 | 给客户端签发短期 sk1 |
| 短期票据 | 指定客户端 | 在有效期内核对这个应用 |

使用隔离的测试应用、专用环境和独立网关域名。Apple 开发者会员类型和 App Store Connect API 密钥类型是两件事。先登录 App Store Connect 核实该账号的 API 权限、可访问应用和最小角色。没有 API 访问权限时，只做本地验证。不要使用 APNs 密钥、代码签名证书、登录密码、Mac 授权服务的密钥或其他网关的签发密钥。

**部署风险**　线上使用时，Worker 运行环境可以访问 Apple 私钥。部署权限相当于能使用该密钥。仅在可信 Cloudflare 账号中启用，限制脚本修改权限，关闭请求内容记录与请求跟踪，不向 Codex 开放管理员会话或签发种子。如果无法接受托管 Apple 私钥，请保持关闭。

## 在隔离站点配置

1. 在受信管理员设备上用私有密钥管理工具生成并保管独立的 32 字节随机 Ed25519 种子。下文的 SEED_FILE 仅表示受保护的原始二进制输入，位于仓库外，仅管理员可读。也可用密钥管理器直接以二进制管道提供。不能把十六进制、Base64 文本、Apple .p8 或附带换行的值传给签发工具。将 ISSUER_BIN 指向管理员专用的 devkey-asc-issuer，运行 `"$ISSUER_BIN" public < "$SEED_FILE"`，将输出的公开值通过可信渠道交给部署者和客户端。
2. 从独立网关解包目录复制 wrangler.asc.example.toml 作为私有配置。保留 disabled，使用独立 Worker 名称、网关主机和限流编号。设置 ENVIRONMENT、ASC_ISSUER_ED25519、ASC_APP_ID 和 ASC_BUNDLE_ID。数字 ID 来自 App Store Connect 中该应用的 Apple ID，Bundle ID 按大小写精确匹配。不要填写团队 ID、登录邮箱或 API 密钥 ID。
3. 绑定隔离的 REVOCATIONS KV。可信管理员根据真实授权记录维护固定键 revoked，格式为 `{"at":<Unix 毫秒>,"revoked":["asc-已撤销编号"],"environments":[]}`，时间戳是整数。每分钟至少更新一次完整快照，撤销时立即发布，保留撤销项直至票据到期。不要仅刷新时间戳。发布器需自行部署。过期超过 120 秒、时间在未来、缺失或回退均拒绝。KV 存在传播延迟，紧急情况应关闭路由、停用 Worker 并在 Apple 端撤销相应密钥。
4. 在网关解包目录先用 `wrangler deploy --dry-run --config wrangler.asc.example.toml` 检查模板。核实目标账号和私有配置后，仅部署关闭状态的测试实例。使用 Cloudflare 管理界面加密 Secret 或 `wrangler secret put ASC_PRIVATE_KEY --config <私有配置路径>` 的受保护输入。不要将值放到命令参数、聊天、日志或 TOML。密钥必须是 JSON 对象，key 为完整的 PKCS#8 PEM，换行按 JSON 转义。按实际密钥类型二选一。
   - 团队 API 密钥形如 `{"kid":"十位密钥ID","iss":"颁发者UUID","key":"PEM内容"}`。
   - 个人 API 密钥形如 `{"kid":"十位密钥ID","sub":"user","key":"PEM内容"}`。没有权限时请停止，程序不会改用团队密钥。
5. 确认撤销源可用，再设置 `CATALOG_STATE = "asc-app"` 并部署至独立的 HTTPS 地址。关闭 workers.dev、预览地址和缓存。只为唯一应用的精确路径提供访问，禁止改写来源路径。网关仅向 `https://api.appstoreconnect.apple.com/v1/apps/{数字ID}?fields%5Bapps%5D=bundleId` 发送 GET，使用 ES256、appstoreconnect-v1、60 秒 JWT 和单条 GET scope，每次重新签名。Apple 向 Worker 返回的其他字段和错误不会转交客户端。
6. 停用时先移除路由并部署 disabled，确认旧票据被拒绝。更换应用、环境、签发密钥或 Apple 账户前等所有旧票据失效，核实撤销记录和路由。测试结束后从 Apple 撤销临时密钥并移除 Worker Secret。账号 Worker 的注销不会撤销这里的独立凭据。

## 核对和签发

客户端只需 devkey-asc。操作者从可信来源独立确认下列公开值。测试用占位符不对应已部署的服务。inspect 无需票据，不会联网。

```sh
host=asc.example.com
environment=demo
app_id=1234567890
bundle_id=org.example.DevKey
issuer=REPLACE_WITH_VERIFIED_ASC_GRANT_PUBLIC_KEY
"$CLIENT_BIN" inspect "$host" "$environment" "$app_id" "$bundle_id" "$issuer"
```

管理员确认用途、主机、环境和对应的应用后才可签发。签发工具不会另外询问或触发手机审批。请在受信管理员终端操作，下例只适用于管理员在本机执行一次自检。不要允许 Agent 调用签发端。严禁打开 shell 跟踪或把票据打印到终端。

```sh
set -o pipefail
"$ISSUER_BIN" issue "$host" "$environment" "$app_id" "$bundle_id" "$issuer" < "$SEED_FILE" |
  "$CLIENT_BIN" check "$host" "$environment" "$app_id" "$bundle_id" "$issuer"
```

签发工具在标准错误输出授权编号 gid、签发时间 iat 和到期时间 exp，供管理员登记和撤销。标准输出只向管道提供票据。分机使用时，由审批系统将票据通过受保护的通道交给客户端标准输入。票据限单一受众（带数字 ID 的完整 HTTPS 地址）、单一服务 asc、指定环境、asc- 前缀和最多 60 秒。**票据在有效期内可重复读取。** Bundle ID 由 Worker 和客户端分别核对。签名使用数字 ID 定位应用，未另外绑定 Bundle ID。

命令成功时只输出当前绑定的两项应用标识，例如 `{"data":{"type":"apps","id":"1234567890","attributes":{"bundleId":"org.example.DevKey"}}}`。出错时先检查签发公钥、环境、票据、两端时钟、撤销源、Apple 应用权限和标识。客户端不会转发错误正文或自动重试。结果仅说明这次查询收到了匹配的应用标识。

## 上线前验收

用本人有权管理的隔离测试应用，分别验证实际拥有的 API 密钥类型。人工对照 App Store Connect 管理界面和打包产物中的 Bundle ID。用错误的预期 Bundle ID、过期或已撤销的票据及另一应用路径复测拒绝。核对日志不含票据、JWT、私钥或 Apple 响应正文。记录撤销延迟和关闭后的结果。尚未核验生产账号、真实 Apple 返回、Cloudflare 公网路由和密钥轮换。
