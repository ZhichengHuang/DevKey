# 为独立站点生成部署模板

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
2. 仅需要手机审批时可跳过账号服务。若要部署账号服务，将 accounts/wrangler.site.toml 复制为同目录的私有 wrangler.toml，按[账号包说明](../cloud/PACKAGE.md)替换 D1 占位符并核对已有路由，保留唯一一份 routes 配置。先在预发布环境完成备份恢复演练与迁移。先用 closed 验证，试用时可改为 approved 逐个批准账号。
3. 先验证普通用户模式。按[隧道部署说明](../docs/bridge.md#cloudflare-tunnel-部署示例)填入本地管理的隧道编号和私有凭据路径，再重复离线检查。只将预览主机绑定至预览隧道。系统模式须在隔离测试 Mac 上完成签名、公证安装与本地验收后另用独立隧道。不要把凭据、修改后的配置或日志提交到仓库。
4. 按[真机验收](../docs/acceptance.md)核对设备、网络恢复和账号隔离。若需停止，先在 Mac 主动撤销授权、核对网络恢复，再停止相应隧道并解除该测试主机关联。账号侧关闭注册、停用受影响账号并撤销会话，恢复时先隔离访问。手机丢失还需在 Mac 单独撤销配对。
