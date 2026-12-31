//! One local Keychain item, most recently verified connection first. The
//! bridge transport and the independent account session have no access to it.
use super::{Entry, Inbox, connection, enclave};
use anyhow::{Result, ensure};
use devkey_protocol::{Network, catalog, grant};
use serde::{Deserialize, Serialize};

pub(super) const LIMIT: usize = 8;
const MAX_BYTES: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Preview,
    System,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Site {
    pub host: String,
    pub code: String,
    // The single-site format did not record a mode. It cannot be used to
    // sign a decision until the first authenticated refresh.
    mode: Option<Mode>,
}

impl Site {
    pub fn verified_mode(&self) -> bool {
        self.mode.is_some()
    }

    pub fn label(&self) -> String {
        let mode = match self.mode {
            Some(Mode::System) => "系统服务",
            Some(Mode::Preview) => "预览服务",
            None => "待验证",
        };
        let id = self.code.split_once('.').map_or("", |(mac, _)| mac);
        format!("{mode} · {}\n{id}", self.host)
    }

    // Recompute from the authenticated binding, never a pasted lookup link.
    pub fn destination(&self) -> String {
        self.mode
            .and_then(|m| {
                devkey_protocol::pairing::Pairing::new(&self.host, &self.code, m == Mode::System)
                    .ok()
            })
            .map(|pair| pair.summary())
            .unwrap_or_else(|| self.label())
    }

    pub fn accepts(&self, entry: &Entry) -> bool {
        let Some((mac, _)) = self.code.split_once('.') else {
            return false;
        };
        let s = &entry.scope;
        if !entry.matches_scope(mac) {
            return false;
        }
        let preview = match s.operation.as_str() {
            "service.restart" => s.resource == "preview",
            grant::OPERATION | catalog::OPERATION | catalog::ASC_OPERATION => true,
            _ => match Network::parse(&s.operation, &s.resource) {
                Some((_, preview)) => preview,
                None => return false,
            },
        };
        self.mode == Some(if preview { Mode::Preview } else { Mode::System })
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct Book(Vec<Site>);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    version: u8,
    sites: Vec<Site>,
}

impl Book {
    pub fn all(&self) -> &[Site] {
        &self.0
    }

    pub fn selected(&self, host: &str, code: &str) -> Option<&Site> {
        self.0.iter().find(|s| s.host == host && s.code == code)
    }

    // Reject changes to a saved binding before signing even a read request.
    // Never silently evict an existing site to make room for a new one.
    pub fn check(&self, host: &str, code: &str) -> Result<()> {
        let (_, id, pin) = connection(host, code)?;
        ensure!(host == host.to_ascii_lowercase(), "noncanonical host");
        if self.selected(host, code).is_some() {
            return Ok(());
        }
        ensure!(self.0.len() < LIMIT, "connection limit reached");
        for other in &self.0 {
            let (other_id, other_pin) = other.code.split_once('.').unwrap();
            ensure!(
                other.host != host && other_id != id && other_pin != pin,
                "conflicting Mac, host or key"
            );
        }
        Ok(())
    }

    // Call only on an authenticated inbox, never on pasted material alone.
    pub fn verified(&self, host: &str, code: &str, inbox: &Inbox) -> Result<Self> {
        ensure!(inbox.warning().is_none(), "Mac unavailable");
        let site = self.check_reply(host, code, inbox)?;
        let mut updated = self.clone();
        updated.0.retain(|s| s.code != code);
        updated.0.insert(0, site);
        Ok(updated)
    }

    // A read-only overview can report a stopped service after checking its
    // identity and mode. It must never commit or change a saved connection.
    pub fn check_reply(&self, host: &str, code: &str, inbox: &Inbox) -> Result<Site> {
        self.check(host, code)?;
        let (_, id, _) = connection(host, code)?;
        ensure!(inbox.mac == id, "Mac unavailable");
        let mode = match devkey_protocol::pairing::system_service(&inbox.service) {
            Some(false) => Mode::Preview,
            Some(true) => Mode::System,
            None => anyhow::bail!("invalid service"),
        };
        if let Some(old) = self.selected(host, code).and_then(|site| site.mode) {
            ensure!(mode == old, "service mode changed");
        }
        let site = Site {
            host: host.into(),
            code: code.into(),
            mode: Some(mode),
        };
        // Apply the same unambiguous identity rule to discovery, filtered
        // lookup and manual refresh, before filtering any terminal entries.
        ensure!(inbox.grants.len() <= 32, "oversized inbox");
        let mut ids = std::collections::HashSet::new();
        ensure!(
            inbox.grants.iter().all(|entry| ids.insert(&entry.scope.id)
                && site.accepts(entry)
                && super::inbox::consistent(entry)
                && (entry.scope.operation != "service.restart"
                    || entry.scope.resource == inbox.service)),
            "inconsistent request"
        );
        Ok(site)
    }

    pub fn without(&self, host: &str, code: &str) -> Result<Self> {
        ensure!(self.selected(host, code).is_some(), "unknown connection");
        let mut updated = self.clone();
        updated.0.retain(|s| s.code != code);
        Ok(updated)
    }

    fn decode(bytes: &[u8]) -> Result<Self> {
        ensure!(bytes.len() <= MAX_BYTES, "oversize record");
        let sites = if let Ok((host, code)) = serde_json::from_slice::<(String, String)>(bytes) {
            vec![Site {
                host: host.to_ascii_lowercase(),
                code,
                mode: None,
            }]
        } else {
            let data: Stored = serde_json::from_slice(bytes)?;
            ensure!(data.version == 3, "unknown format");
            data.sites
        };
        ensure!(
            (1..=LIMIT).contains(&sites.len()),
            "invalid connection count"
        );
        let mut result = Self::default();
        for site in sites {
            result.check(&site.host, &site.code)?;
            ensure!(
                result.selected(&site.host, &site.code).is_none(),
                "duplicate site"
            );
            result.0.push(site);
        }
        Ok(result)
    }

    fn encoded(&self) -> Result<Option<Vec<u8>>> {
        if self.0.is_empty() {
            return Ok(None);
        }
        let data = serde_json::to_vec(&Stored {
            version: 3,
            sites: self.0.clone(),
        })?;
        ensure!(data.len() <= MAX_BYTES, "oversize record");
        Ok(Some(data))
    }

    pub fn load() -> Result<Self> {
        Ok(enclave::saved()?
            .as_deref()
            .map(Self::decode)
            .transpose()?
            .unwrap_or_default())
    }

    pub fn commit(&self, next: &Self) -> Result<()> {
        self.store(next, Self::load, enclave::save)
    }

    fn store(
        &self,
        next: &Self,
        read: impl FnOnce() -> Result<Self>,
        write: impl FnOnce(Option<&[u8]>) -> Result<()>,
    ) -> Result<()> {
        // A failed Keychain read must never be treated as an empty book.
        ensure!(&read()? == self, "saved connections changed");
        if next != self {
            write(next.encoded()?.as_deref())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Scope, screen};
    use devkey_protocol::wire::Identity;
    use nsh_core::prelude::*;
    use serde_json::json;
    use uuid::Uuid;

    fn site(n: u8, mode: Mode) -> Site {
        Site {
            host: format!("mac{n}.example.org"),
            code: format!(
                "{}.{}",
                Uuid::from_u128(n.into()),
                Identity::load(&[n; 32]).unwrap().public()
            ),
            mode: Some(mode),
        }
    }

    fn response(s: &Site) -> Inbox {
        let mac = s.code.split_once('.').unwrap().0.to_string();
        let preview = s.mode == Some(Mode::Preview);
        let target = Network::Dns {
            service: "Wi-Fi".into(),
        };
        Inbox {
            alerts: None,
            refresh_code: serde_json::Value::Null,
            lock_hint: None,
            file_lock: serde_json::Value::Null,
            selected_file_lock: serde_json::Value::Null,
            file_episode: serde_json::Value::Null,
            lock_continuity: serde_json::Value::Null,
            lock_alert_armed: false,
            lock_alert_challenge: None,
            file_alert_challenge: None,
            file_alert_armed: false,
            mac: mac.clone(),
            service: if preview { "preview" } else { "network-only" }.into(),
            stopped: false,
            recovery_required: false,
            paused: vec![],
            grants: vec![Entry {
                reported_code: None,
                network_rounds: false,
                network_receipt: false,
                network_baseline: false,
                restart_receipt: false,
                reason_revision: 0,
                state: "waiting".into(),
                remaining: 0,
                scope: Scope {
                    mac,
                    id: Uuid::new_v4().to_string(),
                    session: Uuid::new_v4().to_string(),
                    uid: 501,
                    project: "Test".into(),
                    resource: target.resource(preview),
                    reason: "test".into(),
                    details: None,
                    operation: target.operation().into(),
                    deadline: crate::now() + 120,
                },
            }],
        }
    }

    #[test]
    fn decision_target_rejects_stale_controls_even_when_the_id_is_unchanged() {
        use crate::review::Target;
        for mode in [Mode::Preview, Mode::System] {
            let s = site(1, mode);
            let list = response(&s).grants;
            let id = &list[0].scope.id;
            let control = Target::capture(Some(s.clone()), &list, None).unwrap();
            assert!(control.matches(Some(&s), &list, None));
            assert!(!control.matches(None, &list, None));
            assert!(!control.matches(Some(&s), &[], None));
            assert!(!control.matches(Some(&s), &list, Some(id)));
            let confirm = Target::capture(Some(s.clone()), &list, Some(id.clone())).unwrap();
            assert!(confirm.matches(Some(&s), &list, Some(id)));
            assert!(!confirm.matches(Some(&s), &list, None));
            let mut moved = s.clone();
            moved.host = "other.example.org".into();
            let mut rotated = s.clone();
            rotated.code = format!(
                "{}.{}",
                list[0].scope.mac,
                Identity::load(&[2; 32]).unwrap().public()
            );
            for changed in [site(2, mode), moved, rotated] {
                assert!(!control.matches(Some(&changed), &list, None));
            }
            for edit in 0..7 {
                let mut changed = list.clone();
                let row = &mut changed[0];
                match edit {
                    0 => row.scope.reason.push_str(" changed"),
                    1 => row.scope.session = Uuid::new_v4().to_string(),
                    2 => row.scope.deadline -= 1,
                    3 => row.remaining = 1,
                    4 => row.reason_revision = 1,
                    5 => row.state = "active".into(),
                    _ => row.scope.id = Uuid::new_v4().to_string(),
                }
                assert!(!control.matches(Some(&s), &changed, None));
            }
            let mut other = s.clone();
            other.mode = Some(if mode == Mode::Preview {
                Mode::System
            } else {
                Mode::Preview
            });
            assert!(!control.matches(Some(&other), &list, None));
            assert!(Target::capture(Some(other.clone()), &list, None).is_none());
            assert_ne!(s.destination(), other.destination());
            assert!(!s.destination().contains(s.code.split_once('.').unwrap().1));
        }
    }

    #[test]
    fn entire_inbox_must_be_bounded_and_unique_before_selection() {
        let s = site(3, Mode::Preview);
        let book = add(&Book::default(), &s);
        let mut inbox = response(&s);
        let check = |input: &Inbox| book.check_reply(&s.host, &s.code, input).is_ok();
        for _ in 1..32 {
            inbox.grants.push(response(&s).grants.pop().unwrap());
        }
        assert!(check(&inbox));
        inbox.grants.push(response(&s).grants.pop().unwrap());
        assert!(!check(&inbox));
        inbox.grants.truncate(2);
        inbox.grants[1].scope.id = inbox.grants[0].scope.id.clone();
        assert!(!check(&inbox));
        inbox.grants[1].state = "expired".into();
        inbox.grants[1].scope.reason = "old request".into();
        assert!(!check(&inbox));
        assert!(book.verified(&s.host, &s.code, &inbox).is_err());
    }

    #[test]
    fn restart_receipt_requires_matching_mode_counts_and_original_decision() -> Result<()> {
        use crate::confirmation::Last;
        use devkey_protocol::{Phone, receipt};
        for mode in [Mode::System, Mode::Preview] {
            let site = site(1, mode);
            let preview = mode == Mode::Preview;
            let mut entry = response(&site).grants.remove(0);
            entry.restart_receipt = true;
            assert!(!site.accepts(&entry));
            entry.scope.operation = "service.restart".into();
            entry.scope.resource = if preview {
                "preview"
            } else {
                "devkey.test.sample"
            }
            .into();
            entry.restart_receipt = false;
            let p = Phone {
                id: entry.scope.id.clone(),
                action: "session".into(),
                signature: "synthetic".into(),
            };
            let old = Last::sent(site.clone(), &entry, &p)?;
            entry.restart_receipt = true;
            let recent = Last::sent(site, &entry, &p)?;
            let decision = json!({"mac":entry.scope.mac,"id":p.id,"digest":receipt::digest(&p),"action":"session","state":"active","stopped":false,"recoveryRequired":false,"pauseSaved":null});
            let body = json!({"decision":decision,"preview":preview,"progress":{"attempts":3,"succeeded":3,"auditMissing":false}});
            assert!(!old.describe(&decision.to_string())?.contains("重启尝试"));
            assert!(old.describe(&body.to_string()).is_err());
            assert!(recent.describe(&decision.to_string()).is_err());
            let (text, live) = recent.report(&body.to_string())?;
            assert!(!live && text.contains("重启尝试 3 次，返回成功 3 次"));
            assert_eq!(text.contains("服务是否可用仍需单独检查"), !preview);
            for (path, value) in [
                ("/preview", json!(!preview)),
                ("/progress/attempts", json!(11)),
                ("/decision/state", json!("applied")),
                ("/decision/state", json!("spent")),
                ("/progress/attempts", json!(10)),
                ("/progress/succeeded", json!(4)),
                ("/progress/auditMissing", json!(true)),
                ("/decision/digest", json!("other")),
                (
                    "/progress",
                    json!({"attempts":3,"succeeded":3,"auditMissing":false,"callId":"extra"}),
                ),
            ] {
                let mut bad = body.clone();
                *bad.pointer_mut(path).unwrap() = value;
                assert!(recent.describe(&bad.to_string()).is_err(), "{path}");
            }
            let mut failed = body;
            failed["decision"]["state"] = json!("spent");
            failed["progress"]["auditMissing"] = json!(true);
            failed["progress"]["succeeded"] = json!(2);
            let note = recent.describe(&failed.to_string())?;
            assert!(note.contains("勿重复执行") && note.contains("审计写入失败"));
        }
        Ok(())
    }

    #[test]
    fn network_receipt_requires_matching_mode_attempt_and_decision() -> Result<()> {
        use crate::confirmation::Last;
        use devkey_protocol::{Phone, receipt};
        for mode in [Mode::System, Mode::Preview] {
            let site = site(1, mode);
            let preview = mode == Mode::Preview;
            let mut entry = response(&site).grants.remove(0);
            let p = Phone {
                action: "once".into(),
                id: entry.scope.id.clone(),
                signature: "synthetic".into(),
            };
            let legacy = Last::sent(site.clone(), &entry, &p)?;
            let decision = json!({"mac":entry.scope.mac,"id":p.id,"digest":receipt::digest(&p),"action":"once","state":"finished","stopped":false,"recoveryRequired":false,"pauseSaved":null});
            assert!(
                !legacy
                    .describe(&decision.to_string())?
                    .contains("已核实恢复")
            );
            entry.network_baseline = true;
            assert!(!entry.matches_scope(&entry.scope.mac));
            entry.network_receipt = true;
            let prior = Last::sent(site.clone(), &entry, &p)?;
            entry.network_baseline = false;
            let history_only = Last::sent(site, &entry, &p)?;
            assert!(!history_only.supports_baseline());
            let body = json!({"decision":decision,"preview":preview,"progress":{"attempt":1,"recovery":"restored"}});
            let message = prior.describe(&body.to_string())?;
            assert!(message.contains(if preview {
                "预览模拟"
            } else {
                "系统网络"
            }));
            assert!(message.contains("当时已核实恢复"));
            assert!(prior.describe(&decision.to_string()).is_err());
            assert!(legacy.describe(&body.to_string()).is_err());
            let check = |receipt: &serde_json::Value, baseline: &str| {
                json!({"receipt":receipt,"baseline":baseline}).to_string()
            };
            let ready = check(&body, "ready");
            assert!(prior.describe_baseline(&ready)?.contains(if preview {
                "未检查系统网络"
            } else {
                "实际流量仍需单独确认"
            }));
            assert!(history_only.describe_baseline(&ready).is_err());
            assert!(prior.describe(&ready).is_err());
            assert!(prior.describe_baseline(&body.to_string()).is_err());
            assert!(
                prior
                    .describe_baseline(&check(&body, "notChecked"))
                    .is_err()
            );
            assert!(
                prior
                    .describe_baseline(&check(&body, "alreadyActive"))?
                    .contains("已启用")
            );
            for (field, value) in [
                ("/preview", json!(!preview)),
                ("/decision/state", json!("applied")),
                ("/decision/id", json!("other")),
                ("/decision/digest", json!("other")),
                ("/progress/attempt", json!(0)),
                ("/progress/attempt", json!(2)),
                ("/progress/recovery", json!("pending")),
                ("/progress/recovery", json!("needsRecovery")),
                ("/progress/recovery", json!("unknown")),
                (
                    "/progress",
                    json!({"attempt":1,"recovery":"restored","extra":"untrusted"}),
                ),
            ] {
                let mut bad = body.clone();
                *bad.pointer_mut(field).unwrap() = value;
                assert!(prior.describe(&bad.to_string()).is_err(), "{field}");
                assert!(
                    prior.describe_baseline(&check(&bad, "ready")).is_err(),
                    "{field}"
                );
            }
            let mut failed = body.clone();
            failed["progress"]["recovery"] = json!("restoredWithoutLog");
            assert!(prior.describe_baseline(&check(&failed, "ready")).is_err());
            assert!(
                prior
                    .describe_baseline(&check(&failed, "notChecked"))?
                    .contains("未读取设置")
            );
            assert!(
                prior
                    .describe(&failed.to_string())?
                    .contains("审计写入失败")
            );
            failed["progress"]["recovery"] = json!("needsRecovery");
            failed["decision"]["stopped"] = json!(true);
            failed["decision"]["recoveryRequired"] = json!(true);
            let warning = prior.describe(&failed.to_string())?;
            assert!(warning.contains("恢复未确认") && !warning.contains("已核实恢复"));
        }
        Ok(())
    }

    fn add(book: &Book, s: &Site) -> Book {
        book.verified(&s.host, &s.code, &response(s)).unwrap()
    }

    #[test]
    fn migrates_legacy_only_after_refresh_and_keeps_last_verified_first() {
        let a = site(1, Mode::Preview);
        let b = site(2, Mode::System);
        let legacy = serde_json::to_vec(&(a.host.to_uppercase(), &a.code)).unwrap();
        let old = Book::decode(&legacy).unwrap();
        let req = &response(&a).grants[0];
        assert!(!old.all()[0].accepts(req));
        let verified = add(&old, &a);
        assert!(verified.all()[0].accepts(req));
        let both = add(&verified, &b);
        assert!(both.all() == [b.clone(), a.clone()]);
        let serialized = both.encoded().unwrap().unwrap();
        assert!(Book::decode(&serialized).unwrap() == both);
        let switched = add(&both, &a);
        assert!(switched.all() == [a.clone(), b.clone()]);
        assert!(add(&switched, &a) == switched);
        assert!(switched.without(&b.host, &a.code).is_err());
        let only_a = switched.without(&b.host, &b.code).unwrap();
        assert!(only_a == verified);
        let empty = only_a.without(&a.host, &a.code).unwrap();
        assert!(empty.encoded().unwrap().is_none());
    }

    #[test]
    fn rejects_rebinding_and_cross_site_or_cross_mode_requests() {
        let a = site(1, Mode::Preview);
        let b = site(2, Mode::System);
        let book = add(&Book::default(), &a);
        let (id, pin) = a.code.split_once('.').unwrap();
        let (other_id, other_pin) = b.code.split_once('.').unwrap();
        assert!(book.check(&a.host, &b.code).is_err());
        assert!(book.check(&b.host, &a.code).is_err());
        assert!(book.check(&b.host, &format!("{id}.{other_pin}")).is_err());
        assert!(book.check(&b.host, &format!("{other_id}.{pin}")).is_err());
        assert!(book.verified(&a.host, &a.code, &response(&b)).is_err());
        let changed = Site {
            mode: Some(Mode::System),
            ..a.clone()
        };
        assert!(
            book.verified(&a.host, &a.code, &response(&changed))
                .is_err()
        );
        for altered in [&b, &changed] {
            let mut inbox = response(&a);
            inbox.grants.extend(response(altered).grants);
            assert!(!a.accepts(&inbox.grants[1]));
            assert!(book.verified(&a.host, &a.code, &inbox).is_err());
        }
        let mut inbox = response(&b);
        inbox.service = "unknown".into();
        assert!(book.verified(&b.host, &b.code, &inbox).is_err());
        inbox.service = "devkey.test.worker".into();
        inbox.grants[0].scope.operation = "service.restart".into();
        inbox.grants[0].scope.resource = "devkey.test.other".into();
        assert!(book.verified(&b.host, &b.code, &inbox).is_err());
        inbox.grants[0].scope.resource = inbox.service.clone();
        assert!(book.verified(&b.host, &b.code, &inbox).is_ok());
        inbox.recovery_required = true;
        assert!(book.verified(&b.host, &b.code, &inbox).is_err());
    }

    #[test]
    fn bounded_storage_never_evicts_a_connection_or_replaces_unreadable_data() {
        let mut book = Book::default();
        for n in 1..=LIMIT as u8 {
            let mut s = site(n, Mode::Preview);
            let part = "x".repeat(63);
            s.host = format!("{part}.{part}.{part}.{}{n}", "x".repeat(60));
            assert_eq!(s.host.len(), 253);
            book = add(&book, &s);
        }
        assert!(Book::decode(&book.encoded().unwrap().unwrap()).unwrap() == book);
        let extra = site(10, Mode::System);
        assert!(book.check(&extra.host, &extra.code).is_err());
        let last = &book.all()[LIMIT - 1];
        assert_eq!(add(&book, last).all().len(), LIMIT);
        let original = book.without(&last.host, &last.code).unwrap();
        assert!(
            book.store(
                &original,
                || anyhow::bail!("locked"),
                |_| panic!("unexpected write")
            )
            .is_err()
        );
        assert!(
            book.store(&original, || Ok(Book::default()), |_| panic!("stale write"))
                .is_err()
        );
        book.store(&book, || Ok(book.clone()), |_| panic!("redundant write"))
            .unwrap();
        assert!(
            book.store(&original, || Ok(book.clone()), |_| anyhow::bail!("full"))
                .is_err()
        );
        assert_eq!(book.all().len(), LIMIT);
        let s = site(3, Mode::Preview);
        for bad in [
            json!({"version":4,"sites":[s]}),
            json!({"version":3,"sites":[s,s]}),
            json!({"version":3,"sites":[]}),
            json!(["invalid", &s.code]),
            json!([s.host, "bad"]),
        ] {
            assert!(Book::decode(&serde_json::to_vec(&bad).unwrap()).is_err());
        }
        assert!(Book::decode(&[0; MAX_BYTES + 1]).is_err());
    }

    #[component]
    fn Paired() -> impl IntoElement {
        screen(Ok(Book(vec![
            site(1, Mode::Preview),
            site(2, Mode::System),
        ])))
    }

    #[test]
    fn unsolicited_pairing_links_never_replace_the_active_site() {
        use devkey_protocol::pairing::{Pairing, SCHEME};
        let mut app = nsh_testing::Headless::start(nsh_engine::EngineConfig::new(
            nsh_engine::Root::of::<Paired>().url_schemes([SCHEME]),
        ))
        .unwrap();
        let saved = site(1, Mode::Preview);
        let other = site(3, Mode::System);
        let url = Pairing::new(&other.host, &other.code, true).unwrap().url();
        app.wait_for(&saved.label()).unwrap();
        app.send_url_scheme(&url);
        app.press("连接设置").unwrap();
        app.press("添加连接").unwrap();
        app.wait_for("复制配对公钥").unwrap();
        app.send_url_scheme(&Pairing::new(&saved.host, &other.code, true).unwrap().url());
        app.wait_for("连接已存在或与现有记录冲突，请核对 Mac")
            .unwrap();
        assert!(!app.shows("核对 Mac 连接"));
        app.send_url_scheme(&url);
        app.wait_for("核对 Mac 连接").unwrap();
        app.press("取消添加").unwrap();
        app.wait_for(&saved.label()).unwrap();
        assert!(!app.shows("核对 Mac 连接"));
    }

    #[test]
    fn switch_and_cancel_leave_only_the_selected_mac_in_view() {
        let mut app =
            nsh_testing::Headless::start(nsh_engine::EngineConfig::new(nsh_engine::Root::of::<
                Paired,
            >()))
            .unwrap();
        let preview = site(1, Mode::Preview).label();
        let system = site(2, Mode::System).label();
        let brief = std::time::Duration::from_millis(250);
        app.wait_for(&preview).unwrap();
        app.wait_for("等待申请 · 前台最多 2 分钟").unwrap();
        app.press("独立部署账号设置").unwrap();
        app.wait_for_gone("等待申请 · 前台最多 2 分钟", brief)
            .unwrap();
        app.press("收起账号设置").unwrap();
        app.press("连接设置").unwrap();
        app.wait_for_gone("等待申请 · 前台最多 2 分钟", brief)
            .unwrap();
        app.wait_for("选择连接 · 2/8").unwrap();
        app.press(&system).unwrap();
        app.wait_for_gone(&preview, brief).unwrap();
        app.wait_for("刷新申请").unwrap();
        app.press("连接设置").unwrap();
        app.press("添加连接").unwrap();
        app.wait_for("复制配对公钥").unwrap();
        app.press("取消添加").unwrap();
        app.wait_for(&system).unwrap();
        app.wait_for_gone(&preview, brief).unwrap();
        app.press("连接设置").unwrap();
        app.press("移除当前连接").unwrap();
        app.wait_for("确认移除当前连接").unwrap();
        app.press("取消移除").unwrap();
        app.wait_for_gone("确认移除当前连接", brief).unwrap();
        app.wait_for("选择连接 · 2/8").unwrap();
        app.press("收起").unwrap();
        app.wait_for(&system).unwrap();
        app.wait_for_gone("拒绝", brief).unwrap();
    }
}
