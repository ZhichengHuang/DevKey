use std::io::Write;
pub fn package(revision: &str, replacement: &str, extra: bool) -> Vec<u8> {
    customized(revision, &[("README.md", replacement)], extra)
}

pub fn customized(revision: &str, changes: &[(&str, &str)], extra: bool) -> Vec<u8> {
    use devkey_protocol::deployment::digest;
    use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};
    let mut writer = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .unix_permissions(0o644);
    let mut entries = vec![];
    let mut manifest = String::new();
    for name in [
        "LICENSE",
        "REVISION",
        "README.md",
        "wrangler.example.toml",
        "build/index.js",
        "build/index_bg.wasm",
        "build/package.json",
        "migrations/0001_accounts.sql",
        "migrations/0002_sessions.sql",
        "migrations/0003_registration_approvals.sql",
        "migrations/0004_catalog_grants.sql",
    ] {
        let text = match name {
            "REVISION" => format!("{revision}\n"),
            "migrations/0001_accounts.sql" => {
                include_str!("../../../../cloud/migrations/0001_accounts.sql").to_string()
            }
            "migrations/0002_sessions.sql" => {
                include_str!("../../../../cloud/migrations/0002_sessions.sql").to_string()
            }
            "migrations/0003_registration_approvals.sql" => {
                include_str!("../../../../cloud/migrations/0003_registration_approvals.sql")
                    .to_string()
            }
            "migrations/0004_catalog_grants.sql" => {
                include_str!("../../../../cloud/migrations/0004_catalog_grants.sql").to_string()
            }
            _ => format!("synthetic {name}"),
        };
        let text = changes
            .iter()
            .find(|(key, _)| *key == name)
            .map_or(text, |(_, value)| value.to_string());
        manifest.push_str(&format!("{}  {name}\n", digest(text.as_bytes())));
        entries.push((name, text));
    }
    entries.insert(0, ("SHA256SUMS", manifest));
    if extra {
        entries.push(("extra", "extra".into()));
    }
    for (name, value) in entries {
        writer.start_file(name, opts).unwrap();
        writer.write_all(value.as_bytes()).unwrap();
    }
    writer.finish().unwrap().into_inner()
}
