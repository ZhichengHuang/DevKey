//! Render an installation plan offline. Installation never enrolls a device.
//! No user-supplied paths, repository names, credentials or shell fragments.
mod inventory;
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
        decode::<Self>(bytes)?.validate()
    }

    fn validate(self) -> Result<Self> {
        // Do not suggest network allowlists for local names, IP literals or
        // alternate numeric host forms. A DNS name is not proof of ownership.
        let host = |name: &str| {
            name.rsplit_once('.').is_some_and(|(_, suffix)| {
                suffix.len() >= 2
                    && suffix.bytes().all(|b| b.is_ascii_lowercase())
                    && !matches!(suffix, "localhost" | "local" | "internal" | "invalid")
            })
        };
        if !self.target.valid(&self.site)
            || !host(self.site.trim_start_matches("https://"))
            || !host(&self.target.gateway)
        {
            return Err(INVALID);
        }
        Ok(self)
    }
}

pub(super) fn routes(options: &[String], source: impl Read) -> Result<String> {
    match options {
        [] => inventory::report(&read_limit(source, inventory::MAX_BYTES)?),
        [flag, digest, resource] if flag == "--select" => {
            let selection = inventory::Selection::new(digest, resource)?;
            let (route, _) = selection.select(&read_limit(source, inventory::MAX_BYTES)?)?;
            serde_json::to_string(&route).map_err(|_| INVALID)
        }
        _ => Err(USAGE),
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

// A public fingerprint, never a credential. Generate it from independently
// verified enrollment data, outside the container where it will be checked.
pub(super) fn pin(bytes: &[u8], owner: &str, device: &str) -> Result<String> {
    grants::client_fingerprint(&route(bytes, None)?, owner, device).ok_or(INVALID)
}

pub(super) const CHANGED: &str = "Cannot verify the original cloud client. Check the private directory, route, account and device fingerprint. Do not initialize or enroll another device automatically.";

pub(super) fn verify(profile: &Profile, key: &SigningKey, expected: &str) -> Result<()> {
    let client = Enrollment::new(profile, key)?;
    client.verify(&profile.site, &profile.owner, &client.device)?;
    let actual = grants::client_fingerprint(
        &profile.target.resource(&profile.site),
        &profile.owner,
        &client.device,
    )
    .ok_or(CHANGED)?;
    if expected != actual {
        return Err(CHANGED);
    }
    Ok(())
}

pub(super) const UNCONFIRMED: &str = "Could not confirm device registration. Check the site, account, device, enrollment endpoint and clock. No gateway request was made. Do not automatically enroll another device.";
const NO_GATEWAY: &str = "Registration confirmed, but the gateway health response could not be verified. No grant requested.";

// Explicit opt-in only. A successful local match does not imply enrollment.
// Check the account first so an unconfirmed device never contacts a gateway.
// Keep identity, signatures and the enrollment receipt out of diagnostic output.
pub(super) fn probe(
    profile: &Profile,
    key: &SigningKey,
    expected: &str,
    http: read::Transport,
) -> Result<String> {
    verify(profile, key, expected).map_err(|_| CHANGED)?;
    read::enroll::run(profile, key, http, false).map_err(|_| UNCONFIRMED)?;
    read::gateway(profile, true, http).map_err(|_| NO_GATEWAY)?;
    Ok(json!({
        "localOnly":false,"identityMatched":true,"enrollmentChecked":true,
        "enrollment":"active","gatewayHealth":"up","permissionChecked":false,
        "grantRequested":false
    })
    .to_string())
}

pub(super) struct Options<'a> {
    platform: &'a str,
    revision: &'a str,
    output: &'a str,
    selection: Option<inventory::Selection<'a>>,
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
        let (selection, rest) = match rest {
            [flag, digest, resource, tail @ ..] if flag == "--inventory" => {
                (Some(inventory::Selection::new(digest, resource)?), tail)
            }
            _ => (None, rest),
        };
        let output = match rest {
            [] => "markdown",
            [opt] if opt == "--script" || opt == "--json" => opt.as_str(),
            _ => return Err(USAGE),
        };
        let where_to = match platform.as_str() {
            "codex" => {
                "Codex Cloud 环境设置的 Setup script。更新后重新构建容器，确认任务使用相同的 HOME 和用户。核实设备指纹后，按 GRANT.md 用 codex-config 生成专用配置，用 codex-check 核对 Codex 选中的条目。"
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
            "gemini" => {
                "Gemini CLI 的独立 Linux 作业。先在可信的初始化步骤运行安装脚本。由本人确认设备后，用 cloud-client DIR PIN gemini-config 生成专用配置，再用 gemini-check 核对。仅在已审阅的专用工作目录执行 gemini mcp list。不要自动信任目录或工具。"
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
            selection,
            where_to,
        })
    }

    pub(super) fn input_limit(&self) -> usize {
        if self.selection.is_some() {
            inventory::MAX_BYTES
        } else {
            4096
        }
    }

    pub(super) fn render(&self, bytes: &[u8]) -> Result<String> {
        let (r, same_name) = match self.selection {
            Some(selection) => selection.select(bytes)?,
            None => (Route::parse(bytes)?, 1),
        };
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
        let instructions = "只在已核实的独立容器内安装。不要在设置、缓存或镜像中放入私钥。新容器中即使环境同名也要核实原身份。已登记时用 cloud-client 和独立保存的指纹核对，缺少原目录或指纹不符时停止，不要自动重复登记。恢复中断的模型列表申请前，用 check-resume 和原申请完整编号做离线核对，勿自动重发。首次登记由管理员核对公钥或签发一次性登记码。登记码只能在可信终端使用，禁止写入初始化设置。读取前仍需手机逐次批准。";
        let instructions = if same_name > 1 {
            format!(
                "清单中有 {same_name} 个同名目标（忽略大小写）。请核对站点、服务商、网关和签发公钥，勿复用其他目标的身份。{instructions}"
            )
        } else {
            instructions.to_owned()
        };
        if self.output == "--json" {
            let mut plan = json!({
                "platform":self.platform,"ref":self.revision,"repository":"https://github.com/ZhichengHuang/DevKey.git",
                "route":r,"resource":resource,"audience":r.target.audience(),"directory":slot,
                "buildHosts":build,"runtimeHosts":hosts,"script":install,
                "steps":[{"where":self.where_to,"language":language,"body":body},
                         {"where":"在新任务中核对公开路由","language":"bash","body":verify}],
                "instructions":instructions,"enrolled":false,"runtimeChecked":false,"renewsWithoutOwner":false
            });
            if let Some(selection) = self.selection {
                plan["inventorySha256"] = json!(selection.digest);
                plan["sameNameCount"] = json!(same_name);
            }
            return serde_json::to_string(&plan).map_err(|_| INVALID);
        }
        let file = if self.platform == "cursor" {
            format!("\n.cursor/devkey-setup.sh\n\n```bash\n{install}```\n")
        } else {
            String::new()
        };
        Ok(format!(
            "# DevKey · {}\n\n{}\n\n1. 核对公开部署与构建来源\n\n- ZhichengHuang/DevKey @ {}\n- {} · {} · {}\n- Linux、Bash、Git、GNU coreutils、tar、稳定版 Rust 与系统编译工具。安装时允许 {}。\n- 后续登记和使用时仅需访问 {}。当前未检查连通性。\n\n2. {}\n{}\n```{language}\n{body}\n```\n\n3. 在新任务核对公开路由，预期输出 `{resource}`。\n\n```bash\n{verify}\n```\n\n4. 已登记的客户端用 `cloud-client DIR PIN check` 核对原身份。首次登记请在可信终端按 deploy/grant/README.md 操作。未授予任何权限，未更改云端设置。",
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

    #[test]
    fn inventory_names_never_select_or_merge_resources() {
        let mut entries = vec![example()];
        for (field, value) in [
            ("environment", "Demo"),
            ("gateway", "other.example.org"),
            ("provider", "gemini"),
            ("issuer", "3p7bfXt9wbTTW2HC7OQ1Nz-DQ8hbeGdNrfx-FG-IK08"),
        ] {
            let mut next = example();
            next["target"][field] = json!(value);
            entries.push(next);
        }
        let mut site = example();
        site["site"] = json!("https://another.example.org");
        entries.push(site);
        let raw = json!({"routes":entries}).to_string();
        let report: Value =
            serde_json::from_str(&inventory::report(raw.as_bytes()).unwrap()).unwrap();
        assert_eq!(report["sameNameGroups"], 1);
        for row in report["entries"].as_array().unwrap() {
            assert_eq!(row["sameNameCount"], entries.len());
            let digest = report["inventorySha256"].as_str().unwrap();
            let key = row["resource"].as_str().unwrap();
            let select = inventory::Selection::new(digest, key).unwrap();
            let (route, count) = select.select(raw.as_bytes()).unwrap();
            assert_eq!(count, entries.len());
            assert_eq!(serde_json::to_value(route).unwrap(), row["route"]);
        }
        entries.reverse();
        let reordered = json!({"routes":entries}).to_string();
        assert_eq!(
            inventory::report(raw.as_bytes()).unwrap(),
            inventory::report(reordered.as_bytes()).unwrap()
        );
    }

    #[test]
    fn inventory_checks_the_whole_set_before_preparing_any_installation() {
        let mut entries = vec![];
        for n in 0..64 {
            let mut entry = example();
            entry["target"]["environment"] = json!(format!("demo-{n}"));
            entries.push(entry);
        }
        let raw = json!({"routes":entries}).to_string();
        let report: Value =
            serde_json::from_str(&inventory::report(raw.as_bytes()).unwrap()).unwrap();
        let digest = report["inventorySha256"].as_str().unwrap();
        let selected = route(entries[0].to_string().as_bytes(), None).unwrap();
        let selection = inventory::Selection::new(digest, &selected).unwrap();
        assert_eq!(selection.select(raw.as_bytes()).unwrap().1, 1);
        assert_eq!(report["sameNameGroups"], 0);
        assert!(inventory::Selection::new(digest, "demo-0").is_err());
        assert!(inventory::Selection::new(&digest.to_uppercase(), &selected).is_err());
        entries[63]["target"]["environment"] = json!("changed");
        assert!(
            selection
                .select(json!({"routes":entries}).to_string().as_bytes())
                .is_err()
        );
        entries.push(example());
        assert!(inventory::report(json!({"routes":entries}).to_string().as_bytes()).is_err());
        assert!(routes(&[], vec![b' '; 65537].as_slice()).is_err());
    }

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
    fn cloud_client_pin_binds_route_owner_and_original_device() {
        let raw = example().to_string();
        let owner = B64.encode([4; 32]);
        let p: Profile = decode(route(raw.as_bytes(), Some(&owner)).unwrap().as_bytes()).unwrap();
        let key = SigningKey::from_slice(&[9; 32]).unwrap();
        let device = Enrollment::new(&p, &key).unwrap().device;
        let expected = pin(raw.as_bytes(), &owner, &device).unwrap();
        assert!(verify(&p, &key, &expected).is_ok());
        assert!(verify(&p, &SigningKey::from_slice(&[10; 32]).unwrap(), &expected).is_err());
        assert!(pin(raw.as_bytes(), "", &device).is_err());
        assert!(pin(raw.as_bytes(), &owner, "").is_err());
        for other in [
            pin(raw.as_bytes(), &device, &owner).unwrap(),
            pin(raw.as_bytes(), &B64.encode([6; 32]), &device).unwrap(),
            pin(raw.as_bytes(), &owner, &B64.encode([5; 32])).unwrap(),
            p.target.resource(&p.site),
            expected[4..].to_owned(),
            format!("{expected}x"),
            String::new(),
        ] {
            assert_eq!(verify(&p, &key, &other), Err(CHANGED));
        }
        for (from, to) in [
            ("accounts.", "other."),
            ("catalog.", "other."),
            ("openai", "xai"),
            ("demo", "test"),
            (
                "11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo",
                &B64.encode(
                    grants::key(&B64.encode([19; 32]))
                        .unwrap()
                        .verifying_key()
                        .as_bytes(),
                ),
            ),
        ] {
            let another = pin(raw.replace(from, to).as_bytes(), &owner, &device).unwrap();
            assert_eq!(verify(&p, &key, &another), Err(CHANGED));
        }
    }

    #[test]
    fn probe_never_contacts_an_unpinned_site_or_device() {
        let raw = example().to_string();
        let owner = B64.encode([4; 32]);
        let p: Profile = decode(route(raw.as_bytes(), Some(&owner)).unwrap().as_bytes()).unwrap();
        let key = SigningKey::from_slice(&[9; 32]).unwrap();
        let other = SigningKey::from_slice(&[8; 32]).unwrap();
        let device = Enrollment::new(&p, &key).unwrap().device;
        let pin = pin(raw.as_bytes(), &owner, &device).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let t = read::Transport {
            loopback: Some(listener.local_addr().unwrap()),
        };
        assert_eq!(probe(&p, &other, &pin, t), Err(CHANGED));
        assert_eq!(probe(&p, &key, "", t), Err(CHANGED));
        let mut changed = p;
        changed.site = "https://swapped.example.org".into();
        assert_eq!(probe(&changed, &key, &pin, t), Err(CHANGED));
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn plans_for_six_platforms_are_public_pinned_and_offline() {
        let data = example().to_string();
        for platform in ["codex", "claude", "cursor", "copilot", "gemini", "generic"] {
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
    fn cloud_route_binds_the_profile_and_all_catalog_provider_paths() {
        let mut seen = std::collections::HashSet::new();
        for provider in [
            "openai",
            "anthropic",
            "gemini",
            "elevenlabs",
            "ark",
            "fish",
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
