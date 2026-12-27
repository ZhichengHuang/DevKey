# 为独立站点配置 Cloudflare

只用 iPhone 审批一台 Mac 的预览任务时，准备一个本地管理的 Cloudflare Tunnel 即可。账号 Worker、D1 和系统桥都可单独选装。工具在 macOS 或 Linux 上离线生成并复核配置，不创建隧道、不部署 Worker，也不需要 API Token 或私钥。还没有资源编号时，可先[生成通用模板](#生成通用模板)。

若需对账号服务发布包做人工复核，先在隔离的发布机上按 [iPhone 离线审批](review/README.md)验证提交并导出副本，核对域名和 Worker 名与本站计划一致。它不授权修改 DNS、D1、隧道或生产流量。

有预览套件时，可先[一次准备独立账号站点](review/README.md#一次准备独立账号站点)。prepare-accounts 生成包括 Worker 和四份迁移的新计划，check-accounts 对照原始发布包复查完整文件。支持下文相同的站点选项，必须包含 --accounts。[升级和回退](review/README.md#在新目录生成升级或回滚计划)用 revise-accounts 在新目录复用原站点参数，显式指定目标注册策略。纯 Mac 桥接计划继续用 devkey-site。

## 按设备生成配置

从可信来源下载开发验证包，在解压后的 DevKey 目录核对 `shasum -a 256 -c SHA256SUMS`。使用稳定版 Rust 构建工具。若在 Git 仓库根目录运行，去掉 `source/` 前缀。请把计划放在仓库外由当前用户控制的目录下。

```sh
cargo build --locked --offline --manifest-path source/deploy/Cargo.toml --target-dir "$HOME/.cache/devkey-site"
tool="$HOME/.cache/devkey-site/debug/devkey-site"
```

### 使用指定测试域名

默认主机名见下表。如已有测试域名规划，可在相应的 `--preview`、`--system` 或 `--accounts` 参数组后紧跟 `--subdomain 标签`。每个标签只影响前一个服务，必须在指定区域下，不能填完整域名、协议、通配符、国际化编码或路径。标签长度为 1 至 48 字符，以小写字母开头，仅含小写字母、数字和中划线，不以中划线结尾。每个服务必须占用不同的主机名，包含自动生成的默认名称。未指定标签时沿用原规则。

下面演示一个 Mac 预览桥和一个独立账号服务。先按下文分别准备专用的隧道和 D1。若只测试 Mac 与手机配对，可省略数据库输入和整个 `--accounts` 参数组。使用已有可信工具包时，先在工具目录运行 `tool="$(pwd -P)/devkey-site"`，然后进入完整验证包的 DevKey 目录。示例中的区域名、Worker 名、数据库名和限流命名空间均需按实际情况核对。

```sh
zone=example.org
plan="$HOME/devkey-isolated"
printf '预览隧道 UUID > '
read -r preview_id
printf '隔离 D1 UUID > '
read -r database_id
args=("$zone" "$plan"
  --preview studio "$preview_id" "$HOME/.cloudflared" --subdomain mac-test
  --accounts devkey-accounts-test devkey-d1-test "$database_id" 28170 --subdomain accounts-test)
"$tool" prepare "${args[@]}"
"$tool" check "${args[@]}"
cat "$plan/hosts.tsv"
```

核对 mac-test.example.org 仅指向预览桥，accounts-test.example.org 仅用于账号 Worker。工具会同步生成隧道配置、Worker 自定义域名与 AUDIENCE、主机清单及访问规则。系统桥需要独立隧道，建议另用 system-test。切换域名必须重新核实 DNS 归属、证书、配对、客户端站点、批准名单来源和其他外部配置。已部署实例应先备份，请勿原地改写旧计划。

后续每次 check 和 devkey-accounts 管理操作都要带上原来的子域名参数。下文使用默认主机名的 cloudflared、路由和注册示例，应先按 hosts.tsv 改为实际值。**不要把原默认域名直接用于已改名的计划。** 先验证规则和隔离数据库，再考虑上线。生成和核对计划都不会访问 Cloudflare 或查询域名是否已占用。账号 Worker 部署后，可用同一组参数执行[公开 HTTPS 检查](admin/README.md#检查公开-https-入口)，确认登录和会话列表都拒绝空请求。

### 一台 Mac 的预览桥

首次部署 iPhone 审批建议使用[单桥私有套接字计划](tunnel/README.md#单桥检查)，先在 Mac 运行 [devkey-tunnel check --json](tunnel/README.md#离线排查凭据) 核对本地配置，再按该指南测试桥和公网连接。下方 TCP 示例用于手工管理 cloudflared，不可直接交给 devkey-tunnel 或其登录项。

先在自己的 Cloudflare 账号核对区域，准备独立的本地管理隧道。若已有未绑定其他服务的专用隧道，直接使用其 UUID。若需新建，下面两条命令会登录 Cloudflare、创建远程隧道并在本机保存凭据。仅在管理该区域的可信电脑上执行，已有有效登录时跳过第一条。先确认隧道名称未使用。

```sh
cloudflared tunnel login
cloudflared tunnel create devkey-preview-studio
```

管理证书 cert.pem 可以管理多个隧道，请与单个隧道的凭据分开保护。仅运行隧道的 Mac 只需相应的 UUID.json。输入隧道 UUID，保留凭据 JSON 在 Mac 上，不要粘贴文件内容。示例使用 `example.com`，请换成自己的区域名。使用 Bash 或 zsh，在同一终端运行。下面的命令不需要管理员权限。

```sh
zone=example.com
plan="$HOME/devkey-preview"
printf '预览隧道 UUID > '
read -r preview_id
args=("$zone" "$plan" --preview studio "$preview_id" "$HOME/.cloudflared")
"$tool" prepare "${args[@]}"
cat "$plan/hosts.tsv"
"$tool" check "${args[@]}"
```

每一步都要先确认成功。得到 `preview-studio/tunnel.yml`，只允许 `devkey-mac-studio.example.com` 的 `/devkey/v2` 进入 127.0.0.1 的 8791 端口。隧道凭据文件应为指定目录中的 `<隧道 UUID>.json`，由运行 cloudflared 的用户私有。工具不读取或复制该文件。核对[加密桥部署要求](../docs/bridge.md#cloudflare-tunnel-部署示例)，再用 cloudflared 做本地路由检查。

```sh
cfg="$plan/preview-studio/tunnel.yml"
cloudflared tunnel --config "$cfg" ingress validate
cloudflared tunnel --config "$cfg" ingress rule "https://devkey-mac-studio.$zone/devkey/v2"
cloudflared tunnel --config "$cfg" ingress rule "https://devkey-system-studio.$zone/devkey/v2"
cloudflared tunnel --config "$cfg" ingress rule "https://devkey-mac-studio.$zone/"
```

只应有第一条匹配 8791，其他两条均应匹配 404。核对 `edge-rules.txt`，按主机验证 WAF、限流、禁用缓存和禁止重定向。确认域名及证书无冲突后再单独绑定隧道。Mac 扫码配对页面要填写 `hosts.tsv` 中对应的主机名。已配对的旧域名不会自动迁移，换域名后须重新核对设备和指纹。

### 绑定预览域名和停用

完成以上检查，确认 Mac 上的 DevKey 预览桥正在运行，先在本机验证配对配置。下面第一条命令会在 Cloudflare 创建 CNAME，第二条会启动对外连接。只在测试域名未被占用、已配置边缘规则且获得区域管理授权时执行。使用本节对应的预览计划。切勿覆盖原有 DNS，若路由命令报错请先停止并核对现有记录。

```sh
env -u TUNNEL_FORCE_PROVISIONING_DNS cloudflared tunnel route dns "$preview_id" "devkey-mac-studio.$zone"
cloudflared tunnel --config "$cfg" run "$preview_id"
```

保持前台运行。从 iPhone 蜂窝网络通过[扫码连接](../docs/bridge.md#扫码连接-mac)确认正确的预览 Mac 和指纹。首次测试先拒绝一次申请，再做一次模拟审批并核对恢复结果。按[已配对设备验收](../docs/paired.md)记录结果。出现异常时在 Mac 主动撤销任务并核实恢复，按 Control-C 停止前台连接。若不再使用，请在 Cloudflare 控制台核实 CNAME 仍指向刚创建的隧道，单独解除该绑定。停止进程不会自动清除 DNS 或撤销手机配对。

### 可选的 Mac 登录项

上面的 TCP 示例适用于手动调试。旧计划在本机桥停止后仍会指向同一端口，停桥前先停隧道。使用登录项时应改用私有套接字。每个桥参数组可在最后添加 `--private-home "$HOME"`，排在可选的 `--subdomain 标签` 之后。该值是目标 Mac 登录用户的绝对主目录，适用与凭据目录相同的路径限制。工具将模式和文件名固定为 .devkey-bridge/preview.sock 或 .devkey-bridge/system.sock，完整套接字路径必须少于 104 字节。hosts.tsv 不含主目录，完整路径仅在相应的私有 tunnel.yml 中。账号服务不支持这个选项。

在目标 Mac 可用 [devkey-tunnel](tunnel/README.md) 核对私有凭据、单桥规则和加密回执，再按需开启前台连接或生成登录项。只支持包含 --private-home 的独立单桥计划，不能沿用旧 TCP 登录项。前台运行后可用 [verify-https 和 wait-inbox](tunnel/README.md#核实域名和手机刷新) 分别检查计划域名的加密回执及新的手机签名刷新。先完成前台与手机验收，再决定是否加载。卸载和升级前先停用登录项，确认外部入口已关闭。

### 多台 Mac 和独立注册

已有隧道可沿用上一节的 `zone` 和 `preview_id`。下例为两台 Mac 的预览桥与一个独立账号服务创建新计划。请按实际情况替换第二台 Mac 的凭据目录、Worker 名、D1 名和限流命名空间。若只部署账号服务，可移除两项 `--preview`。新 D1 需先在自己的账号创建，已有实例先备份。

```sh
plan="$HOME/devkey-team"
printf '第二台 Mac 的独立预览隧道 UUID > '
read -r air_id
printf '独立 D1 数据库 UUID > '
read -r database_id
args=("$zone" "$plan"
  --preview studio "$preview_id" "$HOME/.cloudflared"
  --preview air "$air_id" "/Users/Example/.cloudflared"
  --accounts devkey-stage devkey-stage-db "$database_id" 28170)
"$tool" prepare "${args[@]}"
cat "$plan/hosts.tsv"
unzip -n DevKey-accounts.zip -d "$plan/accounts"
(cd "$plan/accounts" && shasum -a 256 -c SHA256SUMS)
"$tool" check "${args[@]}"
(cd "$plan/accounts" && npx wrangler@4.173.1 deploy --dry-run --config wrangler.toml)
```

此时已有私有 `accounts/wrangler.toml`，不要再用样例覆盖。预演应显示专用数据库、AUTH_LIMIT、账号域名对应的 AUDIENCE 和 closed。使用 [Worker 首次上线流程](../cloud/PACKAGE.md#首次上线)核对账号、迁移与部署，命令中的数据库名必须换成计划中的名称。预演不验证数据库归属。切换至按账号批准注册时，需在原参数数组中追加一次 `--registration approved` 并用 check 复核新配置。保持原参数会报告模式不匹配。复核后按前述说明重新部署。使用 [Rust 账号管理命令](admin/README.md)可查询单个账号、批准注册、取消待用批准或停用已注册账号。这个命令另行编译并调用 Wrangler。站点上线和备份恢复后，可先做[只读检查](admin/README.md#站点检查与备份恢复)，核对迁移、触发器及会话清理。

| 选项 | 每项参数 | 域名和隔离要求 |
| --- | --- | --- |
| `--preview` | Mac 标签、隧道 UUID、绝对凭据目录 | `devkey-mac-<标签>.<区域>`，只用 8791 |
| `--system` | Mac 标签、另一条隧道 UUID、绝对凭据目录 | `devkey-system-<标签>.<区域>`，只用 8792。仅在隔离 Mac 完成签名、公证、安装和本机验收后单独添加 |
| `--accounts` | Worker 名、D1 名、D1 UUID、限流命名空间 | 每份计划最多一次。使用 `devkey-accounts.<区域>`，与桥分开。命名空间使用 1 至 4294967295 的十进制数，无前导零 |

`--registration approved` 只适用于含 --accounts 的计划。生成和检查时省略此参数，期望的注册模式均为 closed。工具不接受 open。

每台 Mac 只取对应模式的 `tunnel.yml`。同一计划中每个 UUID 只能出现一次。标签和资源名以小写英文字母开始，仅用小写英文字母、数字和中划线，结尾不能是中划线，最长 48 字符。标签会出现在公开 DNS，避免使用个人信息。凭据目录按目标 Mac 填写，支持字母、数字、内部空格、点、中划线和下划线，不能有相对路径段或尾部斜杠。使用独立的测试区域，按目标主机重复路由检查。每台手机最多保留 8 条连接。

### 检查范围和回退

`prepare` 要求新目录，按目录 0700、文件 0600 写入。参数错误不会生成文件，磁盘或权限错误可能留下不完整目录，此时不要上线。使用另一新目录重做。`check` 按相同的资源清单重新计算配置，检查内容、权限位、归属一致性、链接和多余的桥目录。它不会修复文件。Worker 目录只核对 wrangler.toml，其余内容用包内校验清单另验。检查期间请勿并发修改目录。工具不验证上级目录、ACL、UUID 的实际归属、凭据是否存在或 DNS、TLS 和线上规则。规划文件含设备目录与资源编号，请保留在本地。

变更前保留旧计划。按下方[逐项启用与回退](#逐项启用与回退)处理。回退时先确认授权与网络恢复，再停止相应的隧道。请勿把同一个主机名指向两台 Mac，切勿将系统桥凭据复制到普通预览机。

## 生成通用模板

在解压的 DevKey 验证包根目录运行。需要稳定版 Rust 和 Cargo。将 `example.com` 改为自己管理的 Cloudflare 区域名，输出路径的父目录必须存在。命令仅在本地生成四份模板，不请求账号凭据，不检查域名归属或现有 DNS，不会创建远程资源。

```sh
shasum -a 256 -c SHA256SUMS
cargo run --locked --offline --manifest-path source/deploy/Cargo.toml --target-dir "$HOME/.cache/devkey-site" -- example.com "$HOME/devkey-staging"
unzip -n DevKey-accounts.zip -d "$HOME/devkey-staging/accounts"
cd "$HOME/devkey-staging"
(cd accounts && shasum -a 256 -c SHA256SUMS)
```

按顺序逐步执行，任何一步失败都应停止。输出目录必须是新目录，工具拒绝覆盖已有文件。若直接使用 Git 仓库，把清单校验替换为核对提交及[独立账号包](../cloud/README.md#直接使用预编译包)的校验，并去掉命令中的 `source/`。应使用来自同一验证包或相同源码版本的组件，避免新旧接口与边缘规则不一致。

| 输出文件 | 计划的主机名 | 用途 |
| --- | --- | --- |
| accounts/wrangler.site.toml | devkey-accounts.example.com | 预编译 Worker、自定义域名与专用 D1，默认禁止新注册 |
| tunnel.example.yml | devkey-mac.example.com | 普通用户预览桥，回环端口 8791 |
| tunnel-system.example.yml | devkey-system.example.com | 可选的独立系统桥，回环端口 8792 |
| edge-rules.txt | 上述三个主机分别配置 | Cloudflare WAF 自定义规则草案，按需启用 |

## 部署前预检

在输出目录执行。使用 Node.js 24、Wrangler 和 cloudflared。下例只做本地预检，首次运行 npx 可能下载依赖。使用自己的区域名替换示例中的 example.com。

```sh
(cd accounts && npx wrangler@4.173.1 deploy --dry-run --config wrangler.site.toml)
cloudflared tunnel --config tunnel.example.yml ingress validate
cloudflared tunnel --config tunnel.example.yml ingress rule https://devkey-mac.example.com/devkey/v2
cloudflared tunnel --config tunnel.example.yml ingress rule https://devkey-system.example.com/devkey/v2
cloudflared tunnel --config tunnel.example.yml ingress rule https://devkey-mac.example.com/
```

应看到账号专用来源、注册关闭和 DB、AUTH_LIMIT 绑定。三次规则匹配应依次命中 8791、404、404。若启用系统桥，换成系统模板后重复验证，确保只有系统域名的精确路径命中 8792。离线匹配只检查主机和路径。真实 DNS、TLS、边缘规则、限流与手机审批需要独立验证。

## 逐项启用与回退

1. 确认 Cloudflare 账号、区域、DNS、Worker 名、D1 名和数字限流命名空间未与现有服务冲突。模板的服务名和命名空间为固定示例，同一账号下各环境应独立分配。先核对套餐的子域名证书覆盖范围。在测试区域验证 edge-rules.txt，按主机分别配置 Block 规则和限流，停用缓存、跳转、交互挑战与敏感日志。升级时先核对八个账号路径，包括查看和退出其他会话的三条路径。
2. 仅需要手机审批时可跳过账号服务。若要部署账号服务，将 accounts/wrangler.site.toml 复制为同目录的私有 wrangler.toml，按[账号包说明](../cloud/PACKAGE.md)替换 D1 占位符并核对已有路由，保留唯一一份 routes 配置。先在预发布环境完成备份恢复演练与迁移。先用 closed 验证，试用时可改为 approved 逐个批准账号。保存独立的注册和停用记录，便于[逐个核对账号与公钥](admin/README.md#逐个核对账号与公钥)。
3. 先验证普通用户模式。按[隧道部署说明](../docs/bridge.md#cloudflare-tunnel-部署示例)填入本地管理的隧道编号和私有凭据路径，再重复离线检查。只将预览主机绑定至预览隧道。系统模式须在隔离测试 Mac 上完成签名、公证安装与本地验收后另用独立隧道。不要把凭据、修改后的配置或日志提交到仓库。
4. 按[真机验收](../docs/acceptance.md)核对设备、网络恢复和账号隔离。若需停止，先在 Mac 主动撤销授权、核对网络恢复，再停止相应隧道并解除该测试主机关联。账号侧关闭注册、停用受影响账号并撤销会话，恢复时先隔离访问。手机丢失还需在 Mac 单独撤销配对。
