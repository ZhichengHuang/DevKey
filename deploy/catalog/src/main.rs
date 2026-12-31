//! Generate a single reviewed D1 statement. No network, subprocess or database.
use base64::{Engine, engine::general_purpose::STANDARD};
use devkey_protocol::{
    catalog::{Asc, Provider, cloud_resource},
    phone_keys,
};
use serde::Deserialize;
use std::{
    env,
    io::{self, Read, Write},
    process::ExitCode,
};

const LIMIT: usize = 2048;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    binding: String,
    approver: String,
    host: String,
    resource: String,
}

fn canonical_point(key: &str) -> bool {
    let Ok(bytes) = STANDARD.decode(key) else {
        return false;
    };
    bytes.len() == 65
        && bytes[0] == 4
        && STANDARD.encode(&bytes) == key
        && p256::PublicKey::from_sec1_bytes(&bytes).is_ok()
}

// Two independent inputs: one JSON line from the Mac, then the public pair
// from the phone. Never accept an approval key taken only from the JSON.
fn statement(args: &[String], data: &[u8]) -> Option<String> {
    let [operation, host, environment, provider, rest @ ..] = args else {
        return None;
    };
    let (resource, expected_binding, expected_phone) = match (provider.as_str(), rest) {
        ("asc", [app_id, bundle_id, binding, phone]) => {
            let app = Asc {
                app_id: app_id.clone(),
                bundle_id: bundle_id.clone(),
            };
            (app.resource(environment, host)?, binding, phone)
        }
        ("openai" | "anthropic", [binding, phone]) => {
            let p = if provider == "openai" {
                Provider::Openai
            } else {
                Provider::Anthropic
            };
            (cloud_resource(environment, p, host)?, binding, phone)
        }
        _ => return None,
    };
    if data.len() > LIMIT {
        return None;
    }
    let mut lines = std::str::from_utf8(data).ok()?.lines();
    let registration: Registration = serde_json::from_str(lines.next()?).ok()?;
    let (reader, approver) = lines.next()?.split_once('.')?;
    let binding = &registration.binding;
    if lines.next().is_some()
        || binding != expected_binding
        || binding.len() != 64
        || !binding
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || &registration.host != host
        || registration.resource != resource
        || registration.approver != approver
        || !canonical_point(reader)
        || !canonical_point(approver)
        || &phone_keys(reader, approver).ok()?.1 != expected_phone
    {
        return None;
    }
    // Only canonical lower hex, a checked base64 point and the reconstructed
    // fixed resource reach SQL. Escape literals even if a future grammar widens.
    let literal = |s: &str| format!("'{}'", s.replace('\'', "''"));
    let (id, key, target) = (literal(binding), literal(approver), literal(&resource));
    let exact = format!("binding={id} AND approver={key} AND resource={target}");
    Some(match operation.as_str() {
        "stage" => format!(
            "INSERT INTO phone_access(binding,approver,resource,enabled) VALUES({id},{key},{target},0) ON CONFLICT(binding) DO NOTHING;"
        ),
        "enable" => format!("UPDATE phone_access SET enabled=1 WHERE {exact} AND enabled=0;"),
        // Keep the row as a tombstone so a saved stage/enable script cannot
        // rearm it. Only an administrator can separately review replacement.
        "retire" => format!("UPDATE phone_access SET enabled=0, resource='retired' WHERE {exact};"),
        _ => return None,
    })
}
fn main() -> ExitCode {
    let Ok(args) = env::args_os()
        .skip(1)
        .map(|v| v.into_string())
        .collect::<Result<Vec<_>, _>>()
    else {
        return ExitCode::FAILURE;
    };
    let mut data = Vec::new();
    if matches!(args.len(), 6 | 8)
        && io::stdin()
            .take((LIMIT + 1) as u64)
            .read_to_end(&mut data)
            .is_ok()
        && let Some(sql) = statement(&args, &data)
        && writeln!(io::stdout().lock(), "{sql}").is_ok()
    {
        return ExitCode::SUCCESS;
    }
    eprintln!(
        "Refused. Usage: devkey-catalog stage|enable|retire HOST ENV (openai|anthropic|asc APP_ID BUNDLE_ID) BINDING PHONE_ID\nstdin: one catalog-binding JSON line then the independent public READER.APPROVER line."
    );
    ExitCode::FAILURE
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::elliptic_curve::sec1::ToEncodedPoint;

    fn point(n: u8) -> String {
        let key = p256::SecretKey::from_slice(&[n; 32]).unwrap();
        STANDARD.encode(key.public_key().to_encoded_point(false).as_bytes())
    }
    fn input(reader: &str, approver: &str) -> (Vec<String>, Vec<u8>) {
        let host = "catalog.example.com";
        let binding = "a".repeat(64);
        let phone = phone_keys(reader, approver).unwrap().1;
        let data = serde_json::json!({
            "approver":approver,"binding":binding,"host":host,
            "resource":cloud_resource("demo",Provider::Openai,host).unwrap()
        });
        let args = ["stage", host, "demo", "openai", &binding, &phone]
            .map(str::to_string)
            .to_vec();
        (args, format!("{data}\n{reader}.{approver}\n").into_bytes())
    }
    #[test]
    fn off_curve_points_are_refused_even_with_matching_fingerprint() {
        let mut wrong = [0; 65];
        wrong[0] = 4;
        let bad = STANDARD.encode(wrong);
        for (reader, approver) in [(bad.clone(), point(2)), (point(1), bad)] {
            let (args, body) = input(&reader, &approver);
            assert!(statement(&args, &body).is_none());
        }
    }
    #[test]
    fn one_record_with_exact_identity_and_reviewed_operation() {
        let (mut args, body) = input(&point(1), &point(2));
        for operation in ["stage", "enable", "retire"] {
            args[0] = operation.into();
            let sql = statement(&args, &body).unwrap();
            assert_eq!(sql.matches(';').count(), 1);
            assert!(!sql.contains("phone_used"));
            for suffix in ["\n", "extra", "{}"] {
                assert!(statement(&args, &[body.as_slice(), suffix.as_bytes()].concat()).is_none());
            }
        }
        args[0] = "enable;".into();
        assert!(statement(&args, &body).is_none());
        args[0] = "stage".into();
        args[5] = phone_keys(&point(2), &point(1)).unwrap().1;
        assert!(statement(&args, &body).is_none());
    }
}
