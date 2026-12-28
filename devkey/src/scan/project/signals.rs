//! Provider and permission hints ported from ShipKey src/scanner/permissions.ts.
//! MIT, Copyright (c) 2026 chekusu, Inc. See LICENSE.
//! Hints are informational only. Never turn them into grant requests.
use super::*;

const SCRIPT: Label = "Workers Scripts: Edit";
const KV: Label = "Workers KV Storage: Edit";
const R2: Label = "R2 Storage: Edit";
const D1: Label = "D1: Edit";
const CF: Label = "Cloudflare";

impl Project {
    fn hint(&mut self, provider: Label, permission: Label, source: Label) {
        self.hints.insert(Hint {
            provider,
            permission,
            source,
        });
    }
    pub(super) fn dependencies(&mut self, v: &Value) -> Result<()> {
        ensure!(v.is_object(), INVALID);
        for section in ["dependencies", "devDependencies"] {
            let Some(map) = v.get(section) else { continue };
            for key in map.as_object().context(INVALID)?.keys() {
                let (provider, permission) = match key.as_str() {
                    "@aws-sdk/client-s3" => ("AWS", "S3"),
                    "@aws-sdk/client-dynamodb" => ("AWS", "DynamoDB"),
                    "@aws-sdk/client-ses" => ("AWS", "SES"),
                    "@aws-sdk/client-sqs" => ("AWS", "SQS"),
                    "@aws-sdk/client-sns" => ("AWS", "SNS"),
                    "@aws-sdk/client-lambda" => ("AWS", "Lambda"),
                    "@aws-sdk/client-secrets-manager" => ("AWS", "Secrets Manager"),
                    "@aws-sdk/client-cloudfront" => ("AWS", "CloudFront"),
                    "@aws-sdk/client-cognito-identity-provider" => ("AWS", "Cognito"),
                    "@aws-sdk/client-ssm" => ("AWS", "Systems Manager (SSM)"),
                    "@supabase/supabase-js" => {
                        ("Supabase", "anon key (client) / service_role key (admin)")
                    }
                    "stripe" => ("Stripe", "Secret key (full API access)"),
                    _ => continue,
                };
                self.hint(provider, permission, "package.json");
            }
        }
        Ok(())
    }

    pub(super) fn wrangler(&mut self, name: &str, text: &str, prefix: &str) -> Result<()> {
        let selected = self.targets.workers.includes(prefix);
        let (v, source): (Value, Label) = match name {
            "wrangler.toml" => (toml::from_str(text).ok().context(INVALID)?, "wrangler.toml"),
            "wrangler.jsonc" => (jsonc(text, selected)?, "wrangler.jsonc"),
            _ => (parse_json(text.as_bytes(), selected)?, "wrangler.json"),
        };
        let top = v.as_object().context(INVALID)?;
        if selected {
            self.targets.workers.check(prefix, &v)?;
        }
        self.hint(CF, SCRIPT, source);
        let mut sections = vec![top];
        if let Some(env) = top.get("env") {
            for section in env.as_object().context(INVALID)?.values() {
                sections.push(section.as_object().context(INVALID)?);
            }
        }
        for section in sections {
            for key in section.keys() {
                let permission = match key.as_str() {
                    "kv_namespaces" => KV,
                    "r2_buckets" => R2,
                    "d1_databases" => D1,
                    "queues" => "Queues: Edit",
                    "analytics_engine_datasets" => "Analytics Engine: Edit",
                    "ai" => "Workers AI: Run",
                    "durable_objects" => SCRIPT,
                    "route" | "routes" => "Zone > Workers Routes: Edit",
                    _ => continue,
                };
                self.hint(CF, permission, source);
            }
        }
        Ok(())
    }

    pub(super) fn workflow(&mut self, text: &str) -> Result<()> {
        // No YAML include or property interpolation features enabled.
        let v: Value = serde_saphyr::from_str_with_options(
            text,
            serde_saphyr::options! {
                budget:serde_saphyr::budget!{
                    max_aliases:0,max_events:32768,max_nodes:16384,max_documents:1,
                    max_depth:40,max_total_scalar_bytes:262144,
                },
            },
        )
        .ok()
        .context(INVALID)?;
        ensure!(v.is_object(), INVALID);
        self.visit(&v, false);
        Ok(())
    }

    fn visit(&mut self, v: &Value, environment_job: bool) {
        match v {
            Value::Object(map) => {
                if map
                    .get("uses")
                    .and_then(Value::as_str)
                    .is_some_and(|u| u.starts_with("cloudflare/wrangler-action@"))
                {
                    if let Some(commands) = v["with"].get("command").and_then(Value::as_str) {
                        for line in commands.lines() {
                            let mut words = line.split_whitespace();
                            let permission = match (words.next(), words.next()) {
                                (Some("pages"), Some("deploy" | "publish")) => {
                                    "Cloudflare Pages: Edit"
                                }
                                (Some("deploy" | "publish"), _) => SCRIPT,
                                (Some("r2"), _) => R2,
                                (Some("d1"), _) => D1,
                                (Some(s), _) if s == "kv" || s.starts_with("kv:") => KV,
                                _ => continue,
                            };
                            self.hint(CF, permission, "workflow");
                        }
                    } else {
                        self.hint(CF, SCRIPT, "workflow");
                    }
                }
                if v["secrets"] == "inherit" {
                    self.unresolved_workflow_references += 1;
                }
                for (key, value) in map {
                    if key == "if"
                        && let Some(t) = value.as_str()
                        && !t.contains("${{")
                    {
                        self.expression(t, environment_job);
                    } else if key.eq_ignore_ascii_case("jobs")
                        && let Some(jobs) = value.as_object()
                    {
                        for job in jobs.values() {
                            let scoped = job.as_object().is_some_and(|m| {
                                m.keys().any(|k| k.eq_ignore_ascii_case("environment"))
                            });
                            self.visit(job, environment_job || scoped);
                        }
                    } else {
                        self.visit(value, environment_job);
                    }
                }
            }
            Value::Array(a) => {
                for item in a {
                    self.visit(item, environment_job)
                }
            }
            Value::String(t) => {
                let mut s = t.as_str();
                while let Some((_, rest)) = s.split_once("${{") {
                    let Some((expr, tail)) = rest.split_once("}}") else {
                        self.unresolved_workflow_references += 1;
                        break;
                    };
                    self.expression(expr, environment_job);
                    s = tail;
                }
            }
            _ => (),
        }
    }

    fn expression(&mut self, expr: &str, environment_job: bool) {
        // Skip single-quoted expression strings and look for the secrets context.
        let mut s = expr;
        while !s.is_empty() {
            if let Some(rest) = s.strip_prefix('\'') {
                let Some((_, tail)) = rest.split_once('\'') else {
                    self.unresolved_workflow_references += 1;
                    break;
                };
                s = tail;
                continue;
            }
            let n = s
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
                .count();
            if n == 0 {
                s = &s[s.chars().next().unwrap().len_utf8()..];
                continue;
            }
            let (token, rest) = s.split_at(n);
            s = rest;
            let name = if token.eq_ignore_ascii_case("secrets") {
                let Some(index) = rest.trim_start().strip_prefix('[') else {
                    self.unresolved_workflow_references += 1;
                    continue;
                };
                let Some((v, tail)) = index.split_once(']') else {
                    self.unresolved_workflow_references += 1;
                    continue;
                };
                s = tail;
                v.trim()
                    .strip_prefix('\'')
                    .and_then(|k| k.strip_suffix('\''))
                    .unwrap_or("")
            } else if let Some((context, name)) = token.split_once('.')
                && context.eq_ignore_ascii_case("secrets")
            {
                name
            } else {
                continue;
            };
            if name.is_empty()
                || name.len() > 256
                || name.as_bytes()[0].is_ascii_digit()
                || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                self.unresolved_workflow_references += 1;
                continue;
            }
            if name
                .get(..7)
                .is_some_and(|p| p.eq_ignore_ascii_case("GITHUB_"))
            {
                continue;
            }
            if let Some(fields) = self.draft_fields.as_mut() {
                if self.targets.github.is_some() {
                    if environment_job {
                        self.targets
                            .environment_secrets
                            .insert(name.to_ascii_uppercase());
                    } else {
                        self.targets.secrets.insert(name.to_owned());
                    }
                }
                fields.insert(name.to_string());
            }
            let label = providers::guess(name);
            self.providers.insert(label);
            *self.workflow_references.entry(label).or_default() += 1;
        }
    }
}

// Whitespace substitution keeps tokens separated. Preserve URLs, escaped
// quotes and comment markers in strings. Reject unterminated block comments.
fn jsonc(text: &str, unique: bool) -> Result<Value> {
    let mut bytes = Zeroizing::new(text.as_bytes().to_vec());
    let mut i = 0;
    let mut comma = None;
    while i < bytes.len() {
        match bytes[i] {
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && !matches!(bytes[i], b'\r' | b'\n') {
                    bytes[i] = b' ';
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                let end = i
                    + 4
                    + bytes[i + 2..]
                        .windows(2)
                        .position(|w| w == b"*/")
                        .context(INVALID)?;
                bytes[i..end].fill(b' ');
                i = end;
            }
            b'"' => {
                comma = None;
                i += 1;
                while i < bytes.len() {
                    let c = bytes[i];
                    i += 1;
                    if c == b'"' {
                        break;
                    }
                    if c == b'\\' {
                        i += 1;
                    }
                }
            }
            c => {
                if matches!(c, b'}' | b']')
                    && let Some(pos) = comma.take()
                {
                    bytes[pos] = b' ';
                }
                if !c.is_ascii_whitespace() {
                    if c == b',' {
                        ensure!(
                            !matches!(
                                bytes[..i].iter().rev().find(|b| !b.is_ascii_whitespace()),
                                None | Some(b'[' | b'{' | b',')
                            ),
                            INVALID
                        );
                    }
                    comma = (c == b',').then_some(i);
                }
                i += 1;
            }
        }
    }
    parse_json(&bytes, unique)
}

fn parse_json(bytes: &[u8], unique: bool) -> Result<Value> {
    if unique {
        draft::unique_json(bytes)
    } else {
        serde_json::from_slice(bytes).ok().context(INVALID)
    }
}
