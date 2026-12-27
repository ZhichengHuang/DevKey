//! Prepare or compare a private deployment plan. No credentials or network I/O.
use crate::{ACCOUNT_ROUTES, block, valid_zone, worker};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs,
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

pub const USAGE: &str = "devkey-site prepare|check ZONE DIRECTORY [--accounts WORKER DATABASE D1_UUID LIMIT_NAMESPACE [--subdomain LABEL]] [--registration approved] [--preview MAC TUNNEL_UUID CREDENTIALS_DIRECTORY [--subdomain LABEL] [--private-home HOME]] [--system MAC TUNNEL_UUID CREDENTIALS_DIRECTORY [--subdomain LABEL] [--private-home HOME]]";
type Result<T> = std::result::Result<T, &'static str>;
const MISMATCH: &str =
    "Configuration missing, changed or unsafe. Compare the private files with a fresh plan.";
const WRITE: &str = "Cannot create private files. Use a new directory with an existing parent. Do not deploy a partial plan.";

/// Metadata from a freshly matched, private plan. No account credentials.
#[derive(Debug, PartialEq)]
pub struct Accounts {
    pub host: String,
    pub database: String,
    pub uuid: String,
    pub config: PathBuf,
    pub approved: bool,
}

#[derive(Default)]
struct Plan {
    // Generated names only. The CLI cannot choose the relative output paths.
    files: BTreeMap<String, String>,
    ids: BTreeSet<String>,
    database: Option<(String, String)>,
    hosts: BTreeMap<String, (String, String)>,
    sockets: BTreeMap<String, PathBuf>,
}

fn label(value: &str) -> bool {
    (1..=48).contains(&value.len())
        && value.starts_with(|c: char| c.is_ascii_lowercase())
        && !value.ends_with('-')
        && value
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

// A custom label applies only to the immediately preceding service.
// It can never change the zone, output path, bridge mode or local port.
fn service_host(zone: &str, default: &str, args: &mut &[&str]) -> Result<String> {
    let prefix = if let ["--subdomain", name, rest @ ..] = *args {
        if !label(name) || name.starts_with("xn--") {
            return Err("Expected one lowercase subdomain label.");
        }
        *args = rest;
        *name
    } else {
        default
    };
    let host = format!("{prefix}.{zone}");
    if host.len() > 253 {
        return Err("Hostname too long.");
    }
    Ok(host)
}

fn credentials_directory(dir: &str) -> bool {
    dir.starts_with('/')
        && dir.len() <= 960
        && dir.split('/').skip(1).all(|part| {
            !matches!(part, "" | "." | "..")
                && part.trim() == part
                && part.len() <= 255
                && part
                    .chars()
                    .all(|c| c.is_alphanumeric() || " ._-".contains(c))
        })
}

impl Plan {
    fn reserve(&mut self, value: &str) -> Result<String> {
        let id = value.to_ascii_lowercase();
        if id.len() != 36
            || !id.bytes().enumerate().all(|(i, b)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit()
                }
            })
            || id == "00000000-0000-0000-0000-000000000000"
            || matches!(
                id.as_str(),
                "00000000-0000-4000-8000-000000000001" | "00000000-0000-4000-8000-000000000002"
            )
        {
            return Err("Expected a UUID from Cloudflare, not an example, token or file.");
        }
        if !self.ids.insert(id.clone()) {
            return Err("Each tunnel and database must have a distinct ID.");
        }
        Ok(id)
    }

    fn accounts(
        &mut self,
        host: String,
        name: &str,
        database: &str,
        id: &str,
        namespace: &str,
    ) -> Result<()> {
        if self.hosts.contains_key("accounts") {
            return Err("Only one account service is allowed per plan.");
        }
        if !label(name)
            || !label(database)
            || namespace.starts_with('0')
            || !namespace.bytes().all(|b| b.is_ascii_digit())
            || namespace.parse::<u32>().is_err()
        {
            return Err(
                "Invalid Worker name, database name or positive numeric rate limit namespace.",
            );
        }
        let id = self.reserve(id)?;
        let config = worker(&host).map_err(|_| "Invalid Worker template.")?;
        let mut output = String::new();
        let mut replaced = BTreeSet::new();
        for line in config.lines() {
            let field = match line {
                "name = \"devkey-accounts\"" => Some(("name", name)),
                "database_name = \"devkey-accounts\"" => Some(("database_name", database)),
                "database_id = \"REPLACE_WITH_YOUR_D1_ID\"" => Some(("database_id", id.as_str())),
                "namespace_id = \"10761\"" => Some(("namespace_id", namespace)),
                _ => None,
            };
            if let Some((key, value)) = field {
                output.push_str(&format!("{key} = \"{value}\""));
                if !replaced.insert(key) {
                    return Err("Duplicate Worker setting.");
                }
            } else {
                output.push_str(line);
            }
            output.push('\n');
        }
        if replaced.len() != 4 {
            return Err("Worker template has changed.");
        }
        self.database = Some((database.into(), id));
        self.hosts
            .insert("accounts".into(), (host, "Worker".into()));
        self.files.insert("accounts/wrangler.toml".into(), output);
        Ok(())
    }

    fn bridge(
        &mut self,
        host: String,
        system: bool,
        mac: &str,
        id: &str,
        dir: &str,
        home: Option<&str>,
    ) -> Result<()> {
        if !label(mac) || !credentials_directory(dir) {
            return Err("Expected a lowercase Mac label and an absolute credentials directory.");
        }
        let (mode, port) = if system {
            ("system", 8792)
        } else {
            ("preview", 8791)
        };
        let key = format!("{mode}-{mac}");
        if self.hosts.contains_key(&key) {
            return Err("Duplicate bridge.");
        }
        let id = self.reserve(id)?;
        let (origin, summary) = if let Some(home) = home {
            let socket = format!("{home}/.devkey-bridge/{mode}.sock");
            if !credentials_directory(home) || socket.len() >= 104 {
                return Err("Use a private absolute home path short enough for a Mac socket.");
            }
            self.sockets.insert(key.clone(), PathBuf::from(&socket));
            // Omit personal paths from hosts.tsv and the firewall summary.
            (format!("'unix:{socket}'"), format!("unix:{mode}.sock"))
        } else {
            let url = format!("http://127.0.0.1:{port}");
            (url.clone(), url)
        };
        let yml = format!(
            "tunnel: {id}\ncredentials-file: '{dir}/{id}.json'\ningress:\n  - hostname: {host}\n    path: ^/devkey/v2$\n    service: {origin}\n  - service: http_status:404\n"
        );
        self.hosts.insert(key.clone(), (host, summary));
        self.files.insert(format!("{key}/tunnel.yml"), yml);
        Ok(())
    }

    fn build(zone: &str, mut args: &[&str]) -> Result<Self> {
        if !valid_zone(zone) || args.is_empty() {
            return Err(USAGE);
        }
        let zone = zone.to_ascii_lowercase();
        let mut plan = Self::default();
        let mut approved = false;
        while !args.is_empty() {
            match args {
                ["--registration", "approved", rest @ ..] if !approved => {
                    approved = true;
                    args = rest;
                }
                ["--accounts", name, database, id, namespace, rest @ ..] => {
                    args = rest;
                    let host = service_host(&zone, "devkey-accounts", &mut args)?;
                    plan.accounts(host, name, database, id, namespace)?;
                }
                [mode @ ("--preview" | "--system"), mac, id, dir, rest @ ..] => {
                    args = rest;
                    let system = *mode == "--system";
                    let prefix = if system { "system" } else { "mac" };
                    let host = service_host(&zone, &format!("devkey-{prefix}-{mac}"), &mut args)?;
                    let home = if let ["--private-home", home, rest @ ..] = args {
                        args = rest;
                        Some(*home)
                    } else {
                        None
                    };
                    plan.bridge(host, system, mac, id, dir, home)?;
                }
                _ => return Err(USAGE),
            }
        }
        if approved {
            let config = plan.files.get_mut("accounts/wrangler.toml").ok_or(USAGE)?;
            // worker() has already verified that the closed setting occurs exactly once.
            *config = config.replace(r#"REGISTRATION = "closed""#, r#"REGISTRATION = "approved""#);
        }
        let mut hosts = String::from("service\thostname\torigin\n");
        let mut rules = String::from(
            "Cloudflare WAF · 为每个主机单独创建 Block 规则。另行配置限流和禁用缓存。\n",
        );
        let mut unique = BTreeSet::new();
        for (name, (host, origin)) in &plan.hosts {
            if !unique.insert(host) {
                return Err("Each service needs its own hostname.");
            }
            hosts.push_str(&format!("{name}\t{host}\t{origin}\n"));
            let paths = if name == "accounts" {
                ACCOUNT_ROUTES
            } else {
                &["/devkey/v2"]
            };
            rules.push_str(&format!("\n{name}\n\n{}\n", block(host, paths)));
        }
        plan.files.insert("hosts.tsv".into(), hosts);
        plan.files.insert("edge-rules.txt".into(), rules);
        plan.files.insert(".gitignore".into(), "*\n".into());
        Ok(plan)
    }

    fn save(&self, dest: &Path) -> Result<()> {
        let mkdir = |p: &Path| {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(p)
                .map_err(|_| WRITE)
        };
        mkdir(dest)?;
        for name in self.hosts.keys() {
            mkdir(&dest.join(name))?;
        }
        for (file, data) in &self.files {
            fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(dest.join(file))
                .and_then(|mut f| f.write_all(data.as_bytes()))
                .map_err(|_| WRITE)?;
        }
        Ok(())
    }

    fn check(&self, dest: &Path) -> Result<()> {
        let meta = |p: &Path| fs::symlink_metadata(p).map_err(|_| MISMATCH);
        let owner = meta(dest)?.uid();
        for path in std::iter::once(dest.to_owned()).chain(self.hosts.keys().map(|k| dest.join(k)))
        {
            let m = meta(&path)?;
            if !m.is_dir() || m.uid() != owner || m.mode() & 0o7777 != 0o700 {
                return Err(MISMATCH);
            }
        }
        // The prebuilt Worker and Wrangler state may be added to accounts/.
        // All other directories are exclusively managed by this command.
        for dir in std::iter::once("").chain(
            self.hosts
                .keys()
                .map(String::as_str)
                .filter(|name| *name != "accounts"),
        ) {
            for entry in fs::read_dir(dest.join(dir)).map_err(|_| MISMATCH)? {
                let name = entry.map_err(|_| MISMATCH)?.file_name();
                let name = name.to_str().ok_or(MISMATCH)?;
                if dir.is_empty() {
                    if !self.hosts.contains_key(name) && !self.files.contains_key(name) {
                        return Err(MISMATCH);
                    }
                } else if name != "tunnel.yml" {
                    return Err(MISMATCH);
                }
            }
        }
        for (name, data) in &self.files {
            let path = dest.join(name);
            let m = meta(&path)?;
            if !m.is_file()
                || m.uid() != owner
                || m.nlink() != 1
                || m.mode() & 0o7777 != 0o600
                || m.len() != data.len() as u64
            {
                return Err(MISMATCH);
            }
            let f = fs::File::open(path).map_err(|_| MISMATCH)?;
            let opened = f.metadata().map_err(|_| MISMATCH)?;
            if opened.dev() != m.dev() || opened.ino() != m.ino() {
                return Err(MISMATCH);
            }
            let mut bytes = Vec::new();
            f.take(m.len() + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| MISMATCH)?;
            if bytes != data.as_bytes() {
                return Err(MISMATCH);
            }
        }
        Ok(())
    }
}

fn parse(args: &[OsString]) -> Result<(Plan, &Path)> {
    let [zone, dir, options @ ..] = args else {
        return Err(USAGE);
    };
    let options = options
        .iter()
        .map(|a| a.to_str().ok_or(USAGE))
        .collect::<Result<Vec<_>>>()?;
    Ok((
        Plan::build(zone.to_str().ok_or(USAGE)?, &options)?,
        Path::new(dir),
    ))
}

/// A connector may use only a dedicated single-bridge plan. Routing inputs
/// come from the caller, never from parsing an arbitrary YAML document.
#[derive(Debug, PartialEq)]
pub struct Bridge {
    pub host: String,
    pub system: bool,
    pub socket: Option<PathBuf>,
    pub uuid: String,
    pub credentials: PathBuf,
    pub config: PathBuf,
}

pub fn verify_bridge(args: &[OsString]) -> Result<Bridge> {
    let [_, _, mode, mac, id, dir, ..] = args else {
        return Err(USAGE);
    };
    let (plan, dest) = parse(args)?;
    if plan.hosts.len() != 1 || (mode != "--preview" && mode != "--system") {
        return Err("Use a dedicated plan with exactly one bridge.");
    }
    plan.check(dest)?;
    let system = mode == "--system";
    let prefix = if system { "system" } else { "preview" };
    let key = format!("{prefix}-{}", mac.to_str().ok_or(USAGE)?);
    let uuid = id.to_str().ok_or(USAGE)?.to_ascii_lowercase();
    Ok(Bridge {
        host: plan.hosts.get(&key).ok_or(MISMATCH)?.0.clone(),
        system,
        socket: plan.sockets.get(&key).cloned(),
        config: dest.join(key).join("tunnel.yml"),
        credentials: Path::new(dir).join(format!("{uuid}.json")),
        uuid,
    })
}

/// Create an offline plan in a new directory, requiring an account service.
/// The caller is responsible for staging and publishing the verified package.
pub fn prepare_accounts(args: &[OsString]) -> Result<()> {
    let (plan, dest) = parse(args)?;
    if plan.database.is_none() {
        return Err(USAGE);
    }
    plan.save(dest)?;
    plan.check(dest)
}

/// Rebuild the entire plan from operator-supplied inputs. Never select the
/// database from an arbitrary configuration file.
pub fn verify_accounts(args: &[OsString]) -> Result<Accounts> {
    let (plan, dest) = parse(args)?;
    plan.check(dest)?;
    let (database, uuid) = plan.database.ok_or("The plan must include --accounts.")?;
    Ok(Accounts {
        host: plan.hosts["accounts"].0.clone(),
        config: dest
            .join("accounts/wrangler.toml")
            .canonicalize()
            .map_err(|_| MISMATCH)?,
        approved: plan.files["accounts/wrangler.toml"].contains(r#"REGISTRATION = "approved""#),
        database,
        uuid,
    })
}

pub fn run(args: &[OsString]) -> Result<()> {
    let Some((action, rest)) = args.split_first() else {
        return Err(USAGE);
    };
    let (plan, dest) = parse(rest)?;
    if action == "prepare" {
        plan.save(dest)?;
    } else if action != "check" {
        return Err(USAGE);
    }
    plan.check(dest)?;
    println!(
        "Verified {} selected service configurations offline. No Cloudflare resources were changed.",
        plan.hosts.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests;
