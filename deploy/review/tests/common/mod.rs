use std::io::Write;
pub fn package(revision: &str, replacement: &str, extra: bool) -> Vec<u8> {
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
            "README.md" => replacement.to_string(),
            _ => format!("synthetic {name}"),
        };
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
