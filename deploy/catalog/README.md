# 离线核对手机网关登记

站点管理员可以用 Rust 工具从 Mac 申请和独立取得的手机公钥生成**一条待审阅的 SQL**，代替手工复制长字段。程序只读标准输入、向标准输出写语句，不连接 Cloudflare 或执行 SQL。配对和账号注册不会自动启用云端授权。适用于[手机单次读取模型列表](../../edge/PHONE.md)和[手机核对 Apple 应用](../../edge/ASC.md#用配对-iphone-批准一次核对)。两种实例使用各自的专用 D1。

## 在可信管理终端准备

在仓库根目录或开发验证包的 source 下运行。先核对开发验证包的 BUILDS、SHA256SUMS 和网关 REVISION。使用稳定版 Rust。

```sh
umask 077
tools="$(mktemp -d)"
cargo build --locked --manifest-path deploy/catalog/Cargo.toml --target-dir "$tools/target"
planner="$tools/target/debug/devkey-catalog"
```

1. 按 [手机网关指南](../../edge/PHONE.md) 准备已关闭的 Worker 和专用数据库。在 Mac 普通用户服务离线时运行 `devkey catalog-binding`，通过受保护渠道把原始单行 JSON 放入 `$tools/registration.txt` 第一行。
2. 在手机上查看配对用的两把公钥，按读取、批准的顺序复制 `READER.APPROVER` 为第二行。不得从第一行推导批准公钥。禁止输入私钥、服务商密钥或包含连接信息的 URL。
3. 在独立可信渠道核实 Mac 用户和目标项目，直接查看该 Mac 的 binding（64 位小写十六进制），并对照手机展示的配对指纹（4 组 8 位小写十六进制，短横线分隔）。把核实后的值分别赋给下文的 binding 和 phone。命令行参数可能对本机其他进程及历史记录可见，只在受保护的管理终端上使用。将登记文件和核实记录安全留存到退役完成，手机丢失时仍可据此生成撤销语句。

## 分步操作

将示例域名、环境和提供商换成管理员核实过的值。三条命令分别按需运行，每次都应检查退出状态。不要把输出通过管道交给数据库客户端。

```sh
"$planner" stage catalog.example.com demo openai "$binding" "$phone" < "$tools/registration.txt"
```

核对数据库 ID 和输出的域名、提供商、目标、批准公钥及 binding。用 D1 控制台在专用库中执行这一条语句。应新增一行且 enabled 为 0。若已存在，工具不会替换旧登记。检查 D1 变更行数和实际内容。不是预期的一行时停止并核查。

```sh
"$planner" enable catalog.example.com demo openai "$binding" "$phone" < "$tools/registration.txt"
```

核对登记用户、设备和目标仍与首次登记一致，再在控制台执行。只会启用匹配的那条未启用记录。启用后按网关指南验证拒绝和批准，核对服务商访问记录。测试完成后停用。

```sh
"$planner" retire catalog.example.com demo openai "$binding" "$phone" < "$tools/registration.txt"
```

仅用于永久退役这条登记。执行后 enabled 为 0 且 resource 为 retired，原公钥和绑定摘要保留，已使用申请记录不变。旧的 stage 和 enable 均不能重新启用该行。若只需临时暂停，请按网关指南设 enabled 为 0 并妥善保管所有历史启用脚本。明确需要换机时，在确认旧机已撤销、旧批准均已过期后，管理员独立核对新机，单独审阅替换流程。工具不执行重新配对或覆盖旧条目。不要删除 phone_used 或恢复旧备份。

损坏的登记文件、缺少原始公钥或紧急事件不应导致撤销等待。可直接通过可信控制台按绑定禁用对应登记，必要时停用入口并撤销服务商测试密钥。对同一台手机登记过的每个项目、每个环境分别处理，并在所有相关 Mac 本机撤销配对。

## 离线复测

在仓库根目录或验证包的 source 目录，以普通用户执行。使用临时 P-256 身份、真实预览服务和 SQLite 内存库。无线上部署，不读取钥匙串。

```sh
export CARGO_TARGET_DIR="$tools/target"
cargo build --locked --manifest-path devkey/Cargo.toml --bin devkey
python3 -I .github/kit/check-catalog.py
```

如需验证独立站点上两个用户的边界，先按网关 README.md 配置 Node 24 和 NODE_PATH，解压并校验网关包。下列命令使用两个临时 Mac 配置和临时手机密钥，在 workerd 和本地 D1 中执行同一套生成的语句。它会检查跨用户签名、独立退役、旧脚本重放和剩余用户的访问。所有上游请求都由本地接收程序处理。

```sh
node checks/catalog-operator.cjs /path/to/verified/edge "$CARGO_TARGET_DIR/debug"
```


## 核对 App Store Connect 的登记

使用上文同样的两行独立输入和核对方法。管理员需独立确认数字 ID 和 Bundle ID。每次只生成一条语句，分别检查操作结果，退役时再用 retire。

```sh
"$planner" stage asc-phone.example.com demo asc 1234567890 org.example.DevKey "$binding" "$phone" < "$tools/registration.txt"
```

仅在人工复核该行后将 stage 换成 enable。退役时将 stage 换成 retire。不要把语句发到聊天或项目日志。
