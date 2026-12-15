---
name: app
description: 用户显式选择后，说明如何获得 DevKey 的 iPhone 开发版、核实安装条件并区分安装、配对与审批。
---

## 在 iPhone 上获取 DevKey

仅提供下面的公开说明。无需已绑定的 Mac。不要调用工具、运行命令、访问链接或读取本机文件，不检查站点、身份或设备。不索取账号、签名材料、设备编号、日志、配对码、链接或截图。不要复述用户粘贴的私密信息。

1. 提供[开发者真机安装指南](https://github.com/ZhichengHuang/DevKey/blob/main/docs/apple.md#iphone-%E7%9C%9F%E6%9C%BA)。本版本从源码构建，需要 Apple Silicon Mac、Xcode、已登记的 iPhone、Apple Development 身份与描述文件。个人开发者团队可按指南操作。模拟器包不能安装到真机。没有随包提供的 App Store 或 TestFlight 直装链接。
2. 用户有已核实的 Mac 工具包时，可由本人在解压目录运行 `./devkey-tunnel app --qr`，只显示公开指南二维码。从已核实的源码根目录运行 `cargo run --quiet --locked --manifest-path xtask/Cargo.toml -- preflight iphone` 可自行检查构建前提。不要自动执行，预检通过不代表已签名或安装。
3. 当前版本不支持网页审批通用链接。安装后还需要登记公钥、准备专用 HTTPS 桥，另选 `$devkey:pair` 查看配对流程。用户在手机里刷新收件箱，逐项核对目标和申请后自行决定。指南二维码不配对、不审批，也不证明设备或站点状态。
