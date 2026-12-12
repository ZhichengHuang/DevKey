# 本地检查项目的环境配置

在准备把开发密钥迁入密钥库时，用 `devkey scan` 对照模板定位缺少、重复和可能仍保存明文的行。直接在 Mac 普通用户终端运行，无需配对、启动 Mac 服务或注册账号。命令只读取当前目录中明确指定的文件，不联系服务商、钥匙串或云端，不运行项目代码，也不会修改文件或生成 shipkey.json。

## 先用示例试跑

在已核实的应用中找到辅助程序，按安装位置修改下方路径。只在新建临时目录做演练。示例中的引用是虚构的。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
(
  set -eu
  umask 077
  cd "$(mktemp -d)"
  printf '%s\n' 'OPENAI_API_KEY=' 'ANTHROPIC_API_KEY=' > .env.example
  printf '%s\n' 'OPENAI_API_KEY=op://demo/app/token' 'PORT=8080' > .env
  "$helper" scan --compare .env.example .env
)
```

第一份文件的第 2 行只在模板中出现。第二份文件的第 2 行只在本地出现，并被标记为 literal。这里的 8080 是普通配置，所以看到 literal 只代表需要人工分类。第 1 行的引用形式符合约定，程序没有向密钥库验证其内容。

## 检查自己的项目

先进入有权检查的项目目录。仅选择本次需要核对的文件。不要把密钥放到命令参数、文件名、终端录屏或 Codex 对话中。

```sh
helper=/Applications/DevKey.app/Contents/Helpers/devkey
"$helper" scan .env.local .dev.vars
"$helper" scan --compare .env.example .env.local
"$helper" scan --check --compare .dev.vars.example .dev.vars
```

- 普通扫描允许 1 至 16 个不同文件名。文件名只能为 .env、.dev.vars 或加点号后缀的变体。后缀只接受英文字母、数字、点、下划线、中划线。禁止路径、目录、递归和符号链接。请显式列出文件，不使用通配符。
- --compare 要求恰好两份文件。先传模板，再传实际配置。以点分隔的文件名中含独立的 example 或 template 段时视为模板。按区分大小写的完整变量名比较，不比较值，不假定两份文件中的行顺序一致。
- 默认输出一份 JSON，检查顺利完成即返回 0。需要严格检查时把 --check 放在第一个文件或 --compare 之前。若 checkPassed 为 false，仍输出完整报告并返回非零。读取失败或语法不支持时整体失败，标准输出不返回部分结果。错误中的文件序号从 1 开始，行号 0 表示文件级编码或换行问题。
- 仅允许当前用户拥有的单链接普通文件，每份最多 128 KiB、1024 个赋值项，变量名最长 256 字节。支持 UTF-8、开头的 BOM、LF 和 CRLF、export、单引号、双引号与跨行引号。未加引号时，空白后的 # 开始注释。不会求值变量替换、命令替换或插值。不能用于完整 shell 脚本。

## 读懂报告

| 字段 | 怎样使用 |
| --- | --- |
| files[].index、rows[].line | 按命令参数中的文件顺序和原始行号定位。多行值使用起始行 |
| template | 根据文件名识别模板。模板中的非空占位值也会进行分类 |
| groupOrOtherReadBit | 文件模式中有组读或其他用户读权限位。请检查权限是否符合项目要求。没有核验父目录和 ACL，不能据此断定谁实际可读 |
| provider | 仅按变量名推断，未知为 General。服务商名称可能有误，不代表存在账号、密钥或访问权限 |
| kind | empty 为空值。referenceLike 为形式匹配的 op:// 引用。literal 是其余内容，包括普通配置、占位符、变量表达式和无法确认的引用 |
| duplicateOf | 同一文件中首次定义该变量的行号。重复项不做合并或覆盖 |
| difference.missingTemplateLines | 模板中存在而实际配置缺少的变量，返回模板中的首次定义行号 |
| difference.extraLocalLines | 实际配置中多出的变量，返回实际文件中的首次定义行号 |
| literalCount、duplicateCount | 全部输入的 literal 项数与重复项数 |
| checkPassed | 每份文件至少有一个赋值项，所有值均为空或像引用，没有重复项，若要求对比则两份文件的变量集合相同 |

referenceLike 只接受 op:// 后的三段或四段非空路径，段内限英文字母、数字、点、下划线和中划线，不接受单独的点或双点。含空格等其他形式需要人工复核。检查通过仍可能有空配置、无效引用、凭据被写在注释里或历史版本中。权限位不计入 checkPassed。只在约定文件仅含引用或空值时，把 --check 用于项目流程。

程序不输出路径、变量名、原值、引用目标、片段或值摘要。报告仍有服务商、行号等元数据，请保留在本地。程序短暂读取明文，结束分析后清零输入缓冲区，无法防止已控制本机或进程的攻击者读取内存。没有接入 MCP，其他本来就能读取这些文件的进程仍可自行读取。

## 迁移范围与回归

Rust 实现沿用 [ShipKey 5f0f7d6 的服务商顺序和匹配规则](https://github.com/chekusu/shipkey/blob/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/packages/core/src/providers/registry.ts)，参考其 [dotenv 解析器](https://github.com/chekusu/shipkey/blob/5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac/src/scanner/parsers/dotenv.ts)。[139 条虚构样本](../devkey/tests/fixtures/provider-hints.tsv)由上游解析器和 guessProvider 生成预期结果，覆盖全部 50 个服务商及 General。包含前缀规则、冲突顺序和多行输入。对于未闭合引号、引号后额外内容或不支持的语法，DevKey 会报错。该结果只覆盖受支持的子集。

```sh
cargo test --manifest-path devkey/Cargo.toml --locked --test scan
cargo test --manifest-path devkey/Cargo.toml --locked --bin devkey scan::
```

后续仍需实现项目级发现、工作流与部署配置解析、密钥库迁移、同步和回滚。当前命令不能验证引用可读取或替换应用运行时的环境变量。不要因为扫描成功就删除原有配置。
