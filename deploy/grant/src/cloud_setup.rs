//! Render an installation plan offline. Installation never enrolls a device.
//! No user-supplied paths, repository names, credentials or shell fragments.
use super::*;
use serde_json::json;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Route {
    site: String,
    target: Target,
}

impl Route {
    fn parse(bytes: &[u8]) -> Result<Self> {
        let r: Self = decode(bytes)?;
        // Do not suggest network allowlists for local names, IP literals or
        // alternate numeric host forms. A DNS name is not proof of ownership.
        let host = |name: &str| {
            name.rsplit_once('.').is_some_and(|(_, suffix)| {
                suffix.len() >= 2
                    && suffix.bytes().all(|b| b.is_ascii_lowercase())
                    && !matches!(suffix, "localhost" | "local" | "internal" | "invalid")
            })
        };
        if !r.target.valid(&r.site)
            || !host(r.site.trim_start_matches("https://"))
            || !host(&r.target.gateway)
        {
            return Err(INVALID);
        }
        Ok(r)
    }
}

pub(super) fn route(bytes: &[u8], owner: Option<&str>) -> Result<String> {
    let r = Route::parse(bytes)?;
    match owner {
        None => Ok(r.target.resource(&r.site)),
        Some(owner) if grants::id(owner) => serde_json::to_string(&Profile {
            site: r.site,
            owner: owner.into(),
            target: r.target,
        })
        .map_err(|_| INVALID),
        _ => Err(INVALID),
    }
}

pub(super) struct Options<'a> {
    platform: &'a str,
    revision: &'a str,
    output: &'a str,
    where_to: &'static str,
}

impl<'a> Options<'a> {
    pub(super) fn parse(args: &'a [String]) -> Result<Self> {
        let [p, platform, flag, revision, rest @ ..] = args else {
            return Err(USAGE);
        };
        if p != "--platform"
            || flag != "--ref"
            || revision.len() != 40
            || !revision
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
            || revision.bytes().all(|b| b == b'0')
        {
            return Err(USAGE);
        }
        let output = match rest {
            [] => "markdown",
            [opt] if opt == "--script" || opt == "--json" => opt.as_str(),
            _ => return Err(USAGE),
        };
        let where_to = match platform.as_str() {
            "codex" => {
                "Codex Cloud 环境设置的 Setup script。更新后重新构建容器，确认任务使用相同的 HOME 和用户。"
            }
            "claude" => {
                "Claude Code 网页版的云环境 Setup script。更新环境缓存后，在新会话检查安装目录。"
            }
            "cursor" => {
                "保存为 .cursor/devkey-setup.sh，在 .cursor/environment.json 中合并 install 字段。保留原安装步骤。"
            }
            "copilot" => {
                "合并到默认分支 .github/workflows/copilot-setup-steps.yml 的 copilot-setup-steps 作业。检查现有权限和步骤。"
            }
            "generic" => {
                "在 Linux 开发容器的初始化步骤中运行 Bash 脚本。为后续任务保留同一用户的 HOME。"
            }
            _ => return Err(USAGE),
        };
        Ok(Self {
            platform,
            revision,
            output,
            where_to,
        })
    }

    pub(super) fn render(&self, bytes: &[u8]) -> Result<String> {
        let r = Route::parse(bytes)?;
        let data = serde_json::to_string(&r).map_err(|_| INVALID)?;
        let resource = r.target.resource(&r.site);
        let slot = format!(".devkey-cloud/{}-{resource}", self.revision);
        let install = include_str!("cloud_install.sh")
            .replace("@COMMIT@", self.revision)
            .replace("@RESOURCE@", &resource)
            .replace("@ROUTE@", &data);
        if self.output == "--script" {
            return Ok(install.trim_end().into());
        }
        // These are snippets to review, never writes to a user's settings.
        let (language, body) = match self.platform {
            "copilot" => (
                "yaml",
                format!(
                    "name: DevKey setup\non: workflow_dispatch\njobs:\n  copilot-setup-steps:\n    runs-on: ubuntu-latest\n    permissions:\n      contents: read\n    steps:\n      - name: Install DevKey\n        shell: bash\n        run: |\n{}",
                    install
                        .lines()
                        .map(|l| format!("          {l}"))
                        .collect::<Vec<_>>()
                        .join("\n")
                ),
            ),
            "cursor" => (
                "json",
                r#"{"install":"bash .cursor/devkey-setup.sh"}"#.to_string(),
            ),
            _ => ("bash", install.trim_end().to_string()),
        };
        let verify = format!(
            "bin=\"$HOME/{slot}\"\n\"$bin/devkey-grant\" cloud-route < \"$bin/route.json\""
        );
        let hosts = [
            r.site.trim_start_matches("https://"),
            r.target.gateway.as_str(),
        ];
        let build = ["github.com", "index.crates.io", "static.crates.io"];
        let instructions = "只在已核实的独立容器内安装。不要在设置、缓存或镜像中放入私钥。登记客户端时由管理员核对公钥或签发一次性登记码。登记码只能在可信终端使用，禁止写入初始化设置。读取前仍需手机逐次批准。";
        if self.output == "--json" {
            return serde_json::to_string(&json!({
                "platform":self.platform,"ref":self.revision,"repository":"https://github.com/ZhichengHuang/DevKey.git",
                "route":r,"resource":resource,"audience":r.target.audience(),"directory":slot,
                "buildHosts":build,"runtimeHosts":hosts,"script":install,
                "steps":[{"where":self.where_to,"language":language,"body":body},
                         {"where":"在新任务中核对公开路由","language":"bash","body":verify}],
                "instructions":instructions,"enrolled":false,"runtimeChecked":false,"renewsWithoutOwner":false
            })).map_err(|_|INVALID);
        }
        let file = if self.platform == "cursor" {
            format!("\n.cursor/devkey-setup.sh\n\n```bash\n{install}```\n")
        } else {
            String::new()
        };
        Ok(format!(
            "# DevKey · {}\n\n{}\n\n1. 核对公开部署与构建来源\n\n- ZhichengHuang/DevKey @ {}\n- {} · {} · {}\n- Linux、Bash、Git、GNU coreutils、tar、稳定版 Rust 与系统编译工具。安装时允许 {}。\n- 后续登记和使用时仅需访问 {}。当前未检查连通性。\n\n2. {}\n{}\n```{language}\n{body}\n```\n\n3. 在新任务核对公开路由，预期输出 `{resource}`。\n\n```bash\n{verify}\n```\n\n4. 在可信终端按 deploy/grant/README.md 登记。未授予任何权限，未更改云端设置。",
            self.platform,
            instructions,
            self.revision,
            r.site,
            r.target.environment,
            r.target.audience(),
            build.join("、"),
            hosts.join("、"),
            self.where_to,
            file
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    const PIN: &str = "0123456789abcdef0123456789abcdef01234567";

    fn example() -> Value {
        json!({"site":"https://accounts.example.org","target":{
            "provider":"openai","environment":"demo","gateway":"catalog.example.org",
            "issuer":"11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo"
        }})
    }
    fn options(platform: &str, revision: &str) -> Vec<String> {
        ["--platform", platform, "--ref", revision, "--json"]
            .map(String::from)
            .to_vec()
    }
    #[test]
    fn plans_for_five_platforms_are_public_pinned_and_offline() {
        let data = example().to_string();
        for platform in ["codex", "claude", "cursor", "copilot", "generic"] {
            let mut args = options(platform, PIN);
            let render = |a: &[String]| Options::parse(a).unwrap().render(data.as_bytes()).unwrap();
            let plan: Value = serde_json::from_str(&render(&args)).unwrap();
            assert_eq!(plan["ref"], PIN);
            assert_eq!(plan["platform"], platform);
            assert_eq!(plan["route"], example());
            assert_eq!(
                plan["runtimeHosts"],
                json!(["accounts.example.org", "catalog.example.org"])
            );
            assert_eq!(plan["resource"], route(data.as_bytes(), None).unwrap());
            assert_eq!(plan["enrolled"], false);
            assert_eq!(plan["runtimeChecked"], false);
            assert_eq!(plan["renewsWithoutOwner"], false);
            args[4] = "--script".into();
            let script = render(&args);
            assert_eq!(plan["script"].as_str().unwrap().trim_end(), script);
            assert!(
                script.contains(PIN)
                    && script.contains("FETCH_HEAD^{commit}")
                    && script.contains("--locked")
            );
            for forbidden in [
                "sudo ",
                "client.key",
                "issuer.seed",
                "--system",
                "SHIPKEY_ENV_KEY",
                "@COMMIT@",
                "@RESOURCE@",
                "@ROUTE@",
            ] {
                assert!(!script.contains(forbidden));
            }
            args.pop();
            let human = render(&args);
            assert!(human.contains(plan["steps"][0]["body"].as_str().unwrap()));
            assert!(human.contains(plan["resource"].as_str().unwrap()));
        }
    }

    #[test]
    fn setup_rejects_mutable_refs_extra_fields_and_non_public_targets() {
        for pin in [
            "main",
            "abcdefg",
            &"0".repeat(40),
            &"A".repeat(40),
            &format!("{};", &PIN[..39]),
            &format!("{PIN}\n"),
        ] {
            assert!(Options::parse(&options("codex", pin)).is_err());
        }
        let mut args = options("other", PIN);
        assert!(Options::parse(&args).is_err());
        args[1] = "codex".into();
        args.push("--script".into());
        assert!(Options::parse(&args).is_err());
        for (key, bad) in [
            ("gateway", "localhost"),
            ("gateway", "127.0.0.1"),
            ("gateway", "127.1"),
            ("gateway", "catalog.local"),
            ("gateway", "host.example;cmd"),
            ("gateway", "accounts.example.org"),
            ("environment", "$(uname)"),
            ("environment", "a\nb"),
            ("issuer", "bad"),
            ("provider", "custom"),
            ("token", "hidden"),
        ] {
            let mut r = example();
            r["target"][key] = json!(bad);
            assert!(route(r.to_string().as_bytes(), None).is_err());
        }
        let mut r = example();
        r["owner"] = json!(B64.encode([9; 32]));
        assert!(route(r.to_string().as_bytes(), None).is_err());
        assert!(route(example().to_string().as_bytes(), Some("bad")).is_err());
    }

    #[test]
    fn cloud_route_binds_the_profile_and_all_six_provider_paths() {
        let mut seen = std::collections::HashSet::new();
        for provider in [
            "openai",
            "anthropic",
            "gemini",
            "xai",
            "deepseek",
            "openrouter",
        ] {
            let mut r = example();
            r["target"]["provider"] = json!(provider);
            for environment in ["demo", "other"] {
                r["target"]["environment"] = json!(environment);
                let data = r.to_string();
                let binding = route(data.as_bytes(), None).unwrap();
                assert!(seen.insert(binding.clone()));
                let owner = B64.encode([7; 32]);
                let profile = route(data.as_bytes(), Some(&owner)).unwrap();
                let check: Value =
                    serde_json::from_str(&Profile::inspect(profile.as_bytes()).unwrap()).unwrap();
                assert_eq!(check["resource"], binding);
                assert_eq!(check["environment"], environment);
                assert_eq!(check["provider"], provider);
                assert_eq!(check["owner"], owner);
            }
        }
    }
}
