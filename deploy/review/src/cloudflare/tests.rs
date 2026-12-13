use super::*;
use std::{cell::RefCell, path::PathBuf, rc::Rc};
const GROUP_ID: &str = "0123456789abcdef0123456789abcdef";
pub(crate) const CHILD: &str = "1234567890abcdef1234567890abcdef";
const SECRET: &str = "cfat_SyntheticSecretNeverPersist";
const VERSION: &str = "eaf07f55-98e5-46c5-97d8-e903e14b03ab";
const ID: &str = "ca-abababababababababababab";
const AT: u64 = 1800000000;
pub(crate) fn scope() -> Stage {
    Stage {
        account: "ab".repeat(16),
        script: "cd".repeat(16),
        database: "c3c269e9-a564-400c-895e-30d23c758747".into(),
        namespace: "9921".into(),
    }
}
#[derive(Default)]
pub(crate) struct Mock {
    pub dir: Option<PathBuf>,
    pub trace: Rc<RefCell<Vec<&'static str>>>,
    pub modules: Vec<Vec<u8>>,
    pub fault: &'static str,
}
impl Api for Mock {
    fn clock(&self) -> Result<u64> {
        if self.dir.is_some() {
            return now();
        }
        if self.trace.borrow().contains(&"read") {
            match self.fault {
                "late" => return Ok(AT + 80),
                "rollback" => return Ok(AT - 1),
                _ => (),
            }
        }
        Ok(AT)
    }
    fn call(&mut self, op: Call<'_>) -> Result<Value> {
        if let Some(dir) = &self.dir {
            assert_eq!(crate::load(dir)?.view(ID)?["status"], "used");
            assert!(!dir.join(format!("{ID}.zip")).exists());
            assert!(recovery::lock(dir, ID).is_err());
        }
        let mut trace = self.trace.borrow_mut();
        match op {
            Call::List(page) => {
                assert_eq!(self.fault, "repair");
                assert_eq!(page, 1);
                trace.push("list");
                Ok(
                    json!({"result_info":{"page":1,"per_page":50,"count":1,"total_count":1,"total_pages":1},
                    "result":[{"id":CHILD,"name":format!("devkey-stage-{ID}")}]}),
                )
            }
            Call::Details(id) => {
                assert_eq!(self.fault, "repair");
                assert_eq!(id, CHILD);
                trace.push("detail");
                let disk = status(self.dir.as_ref().unwrap(), ID)?;
                Ok(
                    json!({"id":id,"name":disk["tokenName"],"expires_on":disk["expiresOn"],"issued_on":timestamp(now()?)?,
                    "policies":[{"effect":"allow","permission_groups":[{"id":GROUP_ID}],"resources":resource(&scope())}]}),
                )
            }
            Call::Groups => {
                trace.push("groups");
                let group = json!({"name":GROUP,"id":GROUP_ID});
                Ok(match self.fault {
                    "broad" => json!([{"name":"Workers Scripts Write","id":GROUP_ID}]),
                    "duplicate" => json!([group, group]),
                    _ => json!([group]),
                })
            }
            Call::Issue(data) => {
                trace.push("issue");
                let mut request: Value = serde_json::from_slice(data)?;
                let mut exp = timestamp(AT + 80)?;
                if self.dir.is_some() {
                    exp = request["expires_on"].as_str().unwrap().to_owned();
                    let delta =
                        OffsetDateTime::parse(&exp, &Rfc3339)?.unix_timestamp() - now()? as i64;
                    assert!((40..=120).contains(&delta));
                }
                assert_eq!(
                    request,
                    json!({"name":format!("devkey-stage-{ID}"),"expires_on":exp,
                    "policies":[{"effect":"allow","permission_groups":[{"id":GROUP_ID}],"resources":{
                        "com.cloudflare.api.account.abababababababababababababababab":{"com.cloudflare.edge.worker.script.cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd":"*"}
                    }}]})
                );
                request["id"] = json!(CHILD);
                request["value"] = json!(SECRET);
                match self.fault {
                    "timeout" => anyhow::bail!("timeout"),
                    "scope" => request["policies"][0]["resources"] = json!({"*":"*"}),
                    "long" => request["expires_on"] = json!(timestamp(AT + 121)?),
                    "missing" => request["value"] = Value::Null,
                    "unsafe" => request["id"] = json!("../../tokens"),
                    _ => (),
                }
                Ok(request)
            }
            Call::Read(key, path) => {
                trace.push("read");
                assert_eq!(key, SECRET);
                match path {
                    "services/test" => Ok(
                        json!({"default_environment":{"script":{"tag":if self.fault=="tag"{"ef".repeat(16)}else{scope().script}}}}),
                    ),
                    "scripts/test/subdomain" => Ok(
                        json!({"enabled":self.fault=="public","previews_enabled":self.fault=="previews"}),
                    ),
                    path if path == format!("scripts/test/versions/{VERSION}") => {
                        Ok(json!({"id":if self.fault=="wrong-version"{""}else{VERSION}}))
                    }
                    _ => panic!("wrong path"),
                }
            }
            Call::Upload(key, worker, boundary, data) => {
                trace.push("upload");
                assert_eq!((key, worker), (SECRET, "test"));
                if !self.modules.is_empty() {
                    let mut parts = data;
                    let end = parts.windows(2).position(|w| w == b"\r\n").unwrap();
                    assert_eq!(&parts[..end], format!("--{boundary}").as_bytes());
                    let mut line = || {
                        let n = parts.windows(2).position(|w| w == b"\r\n").unwrap();
                        let value = &parts[..n];
                        parts = &parts[n + 2..];
                        value
                    };
                    line();
                    assert_eq!(line(), b"Content-Disposition: form-data; name=\"metadata\"");
                    assert_eq!(line(), b"");
                    let metadata: Value = serde_json::from_slice(line())?;
                    assert_eq!(metadata["main_module"], "index.js");
                    assert_eq!(
                        metadata["bindings"],
                        json!([
                            {"name":"AUDIENCE","type":"plain_text","text":"https://accounts.example.org"},
                            {"name":"REGISTRATION","type":"plain_text","text":"closed"},
                            {"type":"d1","name":"DB","database_id":scope().database},
                            {"type":"ratelimit","name":"AUTH_LIMIT","namespace_id":"9921","simple":{"limit":30,"period":60}}
                        ])
                    );
                    for ((name, mime), bytes) in [
                        ("index.js", "application/javascript+module"),
                        ("index_bg.wasm", "application/wasm"),
                    ]
                    .iter()
                    .zip(&self.modules)
                    {
                        let header = format!(
                            "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"{name}\"\r\nContent-Type: {mime}\r\n\r\n"
                        );
                        parts = parts
                            .strip_prefix(header.as_bytes())
                            .unwrap()
                            .strip_prefix(bytes.as_slice())
                            .unwrap()
                            .strip_prefix(b"\r\n")
                            .unwrap();
                    }
                    assert_eq!(parts, format!("--{boundary}--\r\n").as_bytes());
                }
                ensure!(self.fault != "upload", "lost reply");
                Ok(json!({"id":VERSION}))
            }
            Call::Delete(id) => {
                trace.push("delete");
                assert_eq!(id, CHILD);
                ensure!(self.fault != "delete", "cleanup timeout");
                Ok(if self.fault == "absent" {
                    Value::Null
                } else {
                    json!({"id":id})
                })
            }
        }
    }
}
#[test]
fn single_worker_only_no_fallback_and_cleanup_on_every_known_issue() -> Result<()> {
    let scope = scope();
    for fault in [
        "broad",
        "duplicate",
        "timeout",
        "unsafe",
        "scope",
        "long",
        "missing",
        "tag",
        "public",
        "previews",
        "late",
        "rollback",
        "upload",
        "wrong-version",
        "delete",
        "absent",
        "ok",
    ] {
        let dir = tempfile::tempdir()?;
        let mock = Mock {
            fault,
            ..Default::default()
        };
        let trace = mock.trace.clone();
        let plan = Plan {
            scope: &scope,
            id: ID,
            worker: "test",
            boundary: String::new(),
            form: vec![],
        };
        assert_eq!(
            plan.upload(dir.path(), mock, AT, AT + 80).is_ok(),
            fault == "ok",
            "{fault}"
        );
        let report = status(dir.path(), ID)?;
        assert!(!report.to_string().contains(SECRET));
        let calls = trace.borrow();
        if matches!(fault, "broad" | "duplicate") {
            assert_eq!(calls.as_slice(), ["groups"]);
            assert!(report.is_null());
        } else if matches!(fault, "timeout" | "unsafe") {
            assert_eq!(calls.as_slice(), ["groups", "issue"]);
            assert!(report["tokenId"].is_null());
            assert_eq!(report["cleanup"], "unknown");
        } else {
            assert_eq!(calls.last(), Some(&"delete"));
            assert_eq!(report["tokenId"], CHILD);
            let uploaded = matches!(
                fault,
                "upload" | "wrong-version" | "delete" | "absent" | "ok"
            );
            assert_eq!(
                calls.iter().filter(|&&v| v == "upload").count(),
                usize::from(uploaded)
            );
            assert_eq!(
                report["upload"],
                if !uploaded {
                    "not-attempted"
                } else if matches!(fault, "upload" | "wrong-version") {
                    "unknown"
                } else {
                    "verified"
                }
            );
            assert_eq!(
                report["cleanup"],
                match fault {
                    "delete" => "unknown",
                    "absent" => "absent",
                    _ => "confirmed",
                }
            );
        }
    }
    Ok(())
}

#[test]
fn issuer_never_signs_worker_requests_and_only_versions_can_be_written() -> Result<()> {
    let issuer = "synthetic-issuer-credential";
    assert!(Client::new(&scope(), &format!("{issuer}\r\n")).is_err());
    let client = Client::new(&scope(), issuer)?;
    for (op, method, tail, key) in [
        (Call::Groups, "GET", "tokens/permission_groups", issuer),
        (Call::List(2), "GET", "tokens?per_page=50&page=2", issuer),
        (
            Call::Details(CHILD),
            "GET",
            "tokens/1234567890abcdef1234567890abcdef",
            issuer,
        ),
        (Call::Issue(b"{}"), "POST", "tokens", issuer),
        (
            Call::Read(SECRET, "services/test"),
            "GET",
            "workers/services/test",
            SECRET,
        ),
        (
            Call::Upload(SECRET, "test", "boundary", b"form"),
            "POST",
            "workers/scripts/test/versions?bindings_inherit=strict",
            SECRET,
        ),
        (
            Call::Delete(CHILD),
            "DELETE",
            "tokens/1234567890abcdef1234567890abcdef",
            issuer,
        ),
    ] {
        let req = client.request(op)?;
        assert_eq!(
            req.uri().to_string(),
            format!(
                "https://api.cloudflare.com/client/v4/accounts/{}/{tail}",
                scope().account
            )
        );
        assert_eq!(req.method(), method);
        assert_eq!(req.headers()["Authorization"], format!("Bearer {key}"));
        assert!(req.headers()["Authorization"].is_sensitive());
        assert!(!format!("{req:?}").contains(key));
        if tail.contains("versions") {
            assert_eq!(
                req.headers()["Content-Type"],
                "multipart/form-data; boundary=boundary"
            );
            assert_eq!(*req.body(), b"form");
        }
    }
    Ok(())
}
