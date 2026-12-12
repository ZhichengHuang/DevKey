//! Separate offline panel. Never send a decision through a Mac bridge or
//! accept a signing payload from the pasteboard without rebuilding it.
use super::{enclave, now};
use anyhow::{Result, ensure};
use devkey_protocol::deployment::{APPROVED, BRANCH, Decision, Receipt, Request, WORKFLOW, digest};
use nsh_base::{button, theme};
use nsh_core::{platform::Lifecycle, prelude::*, time::Instant};

#[derive(Clone, PartialEq)]
struct Review {
    request: Request,
    seen: u64,
    opened: Instant,
}
fn fingerprint(create: bool) -> Result<(String, String)> {
    let key = enclave::release_public(create)?;
    let hash = digest(key.as_bytes());
    Ok((key, hash))
}
impl Review {
    fn load(text: &str) -> Result<Self> {
        let request = Request::parse(text.strip_suffix('\n').unwrap_or(text))?;
        let seen = now();
        ensure!(
            request.pending_at(seen) && request.rule.reviewer == fingerprint(false)?.1,
            "unavailable"
        );
        Ok(Self {
            request,
            seen,
            opened: nsh_core::time::now(),
        })
    }
    fn live(&self, at: u64) -> bool {
        let tick = nsh_core::time::now();
        at >= self.seen
            && self.request.pending_at(at)
            && tick >= self.opened
            && tick.duration_since(self.opened).as_secs() < self.request.expires() - self.seen
    }
    fn decide(&self, decision: Decision) -> Result<String> {
        ensure!(
            self.request.rule.reviewer == fingerprint(false)?.1,
            "reviewer changed"
        );
        let at = now();
        ensure!(self.live(at), "stale request");
        let message = self.request.message(decision, at)?;
        let start = nsh_core::time::now();
        let signature = enclave::release_sign(message.as_bytes())?;
        let after = now();
        let end = nsh_core::time::now();
        ensure!(
            self.live(after)
                && (at..at + APPROVED).contains(&after)
                && end >= start
                && end.duration_since(start).as_secs() < APPROVED,
            "signing timed out"
        );
        Receipt {
            id: self.request.id.clone(),
            decision,
            at,
            signature,
        }
        .encode()
    }
}

// Keep long ASCII identifiers visible on narrow devices, including digests.
fn wrap(value: &str) -> String {
    value
        .as_bytes()
        .chunks(20)
        .map(|b| std::str::from_utf8(b).expect("validated ASCII"))
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn page(open: Signal<bool>) -> impl IntoElement {
    let owner = Owner::current();
    let row = signal(None::<Review>);
    let busy = signal(false);
    let epoch = signal(0u64);
    let note = signal(String::new());
    let clear = move || {
        row.set(None);
        epoch.set(epoch.get().wrapping_add(1));
    };
    effect(move || {
        if lifecycle() == Lifecycle::Background {
            untracked(|| {
                clear();
                note.set("已离开前台，请重新粘贴并核对。".into());
            });
        }
    });
    let active = move || open.get() && lifecycle() == Lifecycle::Active;
    let paste = move || {
        if !active() || busy.get() {
            return;
        }
        clear();
        let current = epoch.get();
        note.set(String::new());
        busy.set(true);
        owner.run(|| {
            spawn(async move {
                let value = clipboard_text().await;
                if active() && current == epoch.get() {
                    match Review::load(&value) {
                        Ok(review) => row.set(Some(review)),
                        Err(_) => note.set("无法核对申请，请检查格式、审批公钥和两端时间。".into()),
                    }
                }
                busy.set(false);
            })
        });
    };
    let key = move || {
        if !active() || busy.get() {
            return;
        }
        clear();
        let current = epoch.get();
        let Ok((value, hash)) = fingerprint(true) else {
            note.set("请在已开启生物识别的 iPhone 上创建发布公钥。".into());
            return;
        };
        busy.set(true);
        owner.run(|| {
            spawn(async move {
                let copy = set_clipboard_text(value).await;
                if active() && current == epoch.get() {
                    note.set(if matches!(copy, ClipboardWrite::Failed) {
                        "复制失败".into()
                    } else {
                        format!("发布公钥已复制，向发布端核对指纹\n{}", wrap(&hash))
                    });
                }
                busy.set(false);
            })
        });
    };
    let decision = move |review: Review, action: Decision| {
        let approve = action == Decision::Approve;
        button()
            .p_3()
            .items_center()
            .rounded(px(10.))
            .bg(move || {
                if approve {
                    theme().primary
                } else {
                    theme().secondary
                }
            })
            .disabled(move || busy.get())
            .on_press(move || {
                if busy.get() || !active() || row.get().as_ref() != Some(&review) {
                    return;
                }
                busy.set(true);
                let signed = review.decide(action);
                let same = active() && row.get().as_ref() == Some(&review);
                clear();
                let current = epoch.get();
                if let Ok(value) = signed
                    && same
                {
                    let kind = if approve { "批准" } else { "拒绝" };
                    owner.run(|| {
                        spawn(async move {
                            if active() && current == epoch.get() {
                                let result = set_clipboard_text(value).await;
                                if active() && current == epoch.get() {
                                    note.set(if matches!(result, ClipboardWrite::Failed) {
                                        "决定未复制，请在发布端核实。".into()
                                    } else {
                                        format!(
                                            "已复制{kind}签名。请通过可信渠道交给发布端并核实状态。"
                                        )
                                    });
                                }
                            }
                            busy.set(false);
                        })
                    });
                } else {
                    note.set("未复制签名。请检查申请时间及生物识别结果。".into());
                    busy.set(false);
                }
            })
            .child(
                text(if approve {
                    "签名批准此构件"
                } else {
                    "签名拒绝此提交"
                })
                .text_color(move || {
                    if approve {
                        theme().primary_foreground
                    } else {
                        theme().foreground
                    }
                }),
            )
    };
    view().flex_1().p_safe_area().bg(move ||theme().background).text_color(move ||theme().foreground)
        .child(scroll().flex_1().child(view().gap_3().p_5()
            .child(button().p_2().disabled(move ||busy.get()).on_press(move ||{
                if !busy.get(){clear();open.set(false);}
            }).child(text("返回 DevKey")))
            .child(text("账号服务发布").text_size(px(24.)).font_weight(FontWeight::SEMIBOLD))
            .child(text("离线核对 DevKey-accounts.zip。申请来源未经认证，请独立核对站点、GitHub 运行和摘要。签名不会部署服务。"))
            .child(text(move || note.get()))
            .child(dynamic(move ||{
                let mut body=view().gap_3();
                if let Some(review)=row.get(){
                    let r=&review.request;
                    body=body
                        .child(text(format!("目标域名\n{}\nWorker\n{}",wrap(&r.rule.host),wrap(&r.rule.worker))))
                        .child(text(format!("GitHub\n{}\n{BRANCH}\n{WORKFLOW}\n运行 {} · 第 {} 次",wrap(&r.rule.repository),r.run,r.attempt)))
                        .child(text(format!("提交\n{}\nZIP SHA-256\n{}",wrap(&r.sha),wrap(&r.artifact))))
                        .child(text(format!("申请\n{}\n到期 Unix 秒 {}",wrap(&r.id),r.expires())))
                        .child(text("批准仅一次，签名后最多 5 分钟有效。拒绝会阻止此规则再次申请同一提交。只交回一个决定，发布端以首次有效决定为准。"))
                        .child(decision(review.clone(),Decision::Approve))
                        .child(decision(review,Decision::Reject))
                        .child(button().p_3().disabled(move ||busy.get()).on_press(move ||{if !busy.get(){clear();}}).child(text("取消核对")));
                }else{
                    body=body.child(button().p_3().rounded(px(10.)).bg(move || theme().secondary)
                        .disabled(move ||busy.get()).on_press(paste).child(text("粘贴发布申请")))
                        .child(button().p_3().disabled(move ||busy.get()).on_press(key).child(text("复制专用发布公钥")));
                }
                body
            }))))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use devkey_protocol::deployment::{Rule, public_key};
    use p256::ecdsa::{
        Signature, SigningKey,
        signature::{Signer, Verifier},
    };
    fn key() -> SigningKey {
        SigningKey::from_slice(&[19; 32]).unwrap()
    }
    pub fn release_public(_: bool) -> Result<String> {
        public_key(key().verifying_key().to_encoded_point(false).as_bytes())
    }
    thread_local! {
        static EXPIRE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    pub fn release_sign(input: &[u8]) -> Result<Vec<u8>> {
        assert!(input.starts_with(b"devkey.deployment.v1\nreview-accounts-zip\n"));
        if EXPIRE.replace(false) {
            let clock = nsh_core::time::current();
            assert!(clock.is_manual());
            clock.advance_to(clock.now() + std::time::Duration::from_secs(APPROVED));
        }
        let sig: Signature = key().sign(input);
        Ok(sig.to_der().as_bytes().to_vec())
    }
    fn sample() -> Request {
        Request {
            rule: Rule {
                repository: "owner/project".into(),
                host: "test.example.org".into(),
                worker: "review".into(),
                reviewer: fingerprint(false).unwrap().1,
            },
            id: format!("ca-{}", "ab".repeat(12)),
            sha: "bc".repeat(20),
            run: 912,
            attempt: 2,
            artifact: "cd".repeat(32),
            created: now() - 1,
        }
    }
    #[test]
    fn release_page_signs_only_the_reviewed_artifact_offline() -> Result<()> {
        let mut config = nsh_engine::EngineConfig::new(nsh_engine::Root::of::<crate::App>());
        let net = std::sync::Arc::new(nsh_testing::StubNetwork::new::<nsh_testing::StubRoute>([]));
        config.network = Some(net.clone());
        let mut app = nsh_testing::Headless::start(config).unwrap();
        app.wait_for("离线发布审批").unwrap();
        app.press("离线发布审批").unwrap();
        app.wait_for("粘贴发布申请").unwrap();
        assert!(!app.shows("刷新申请"));
        app.press("复制专用发布公钥").unwrap();
        app.wait_for(&format!(
            "text:发布公钥已复制，向发布端核对指纹\n{}",
            wrap(&fingerprint(false)?.1)
        ))
        .unwrap();
        assert_eq!(
            app.screen().clipboard(),
            Some(release_public(false)?.as_str())
        );
        let req = sample();
        for action in [Decision::Approve, Decision::Reject] {
            let yes = action == Decision::Approve;
            app.set_clipboard(Some(req.encode()?));
            app.press("粘贴发布申请").unwrap();
            app.wait_for("签名批准此构件").unwrap();
            app.wait_for(&format!(
                "text:提交\n{}\nZIP SHA-256\n{}",
                wrap(&req.sha),
                wrap(&req.artifact)
            ))
            .unwrap();
            app.set_clipboard(Some("changed".into()));
            app.press(if yes {
                "签名批准此构件"
            } else {
                "签名拒绝此提交"
            })
            .unwrap();
            let kind = if yes { "批准" } else { "拒绝" };
            app.wait_for(&format!(
                "text:已复制{kind}签名。请通过可信渠道交给发布端并核实状态。"
            ))
            .unwrap();
            let signed = Receipt::parse(app.screen().clipboard().unwrap())?;
            assert_eq!(signed.decision, action);
            assert_eq!(signed.id, req.id);
            let signature = Signature::from_der(&signed.signature)?;
            key()
                .verifying_key()
                .verify(req.message(action, signed.at)?.as_bytes(), &signature)?;
        }
        app.press("返回 DevKey").unwrap();
        app.wait_for("刷新申请").unwrap();
        assert!(net.requests().is_empty());
        Ok(())
    }

    #[test]
    fn release_review_rejects_wrong_key_time_and_ambiguous_paste() -> Result<()> {
        let mut wrong = sample();
        wrong.rule.reviewer = "ab".repeat(32);
        let exact = sample().encode()?;
        for value in [
            wrong.encode()?,
            format!("{exact}\n{exact}"),
            format!("{exact} "),
            exact.replace(":912:", ":0912:"),
            exact.replace("test.example.org", "test.example.org/evil"),
            Request {
                created: now() - 901,
                ..sample()
            }
            .encode()?,
            Request {
                created: now() + 60,
                ..sample()
            }
            .encode()?,
        ] {
            assert!(Review::load(&value).is_err());
        }
        Ok(())
    }

    #[component]
    fn SlowReview() -> impl IntoElement {
        EXPIRE.set(true);
        crate::screen(crate::Book::load())
    }

    #[test]
    fn release_background_and_late_signature_leave_no_decision() -> Result<()> {
        let mut config = nsh_engine::EngineConfig::new(nsh_engine::Root::of::<SlowReview>());
        config.clock = nsh_core::time::Clock::manual(std::time::UNIX_EPOCH);
        let mut app = nsh_testing::Headless::start(config).unwrap();
        app.wait_for("离线发布审批").unwrap();
        app.press("离线发布审批").unwrap();
        app.wait_for("粘贴发布申请").unwrap();
        let value = sample().encode()?;
        app.set_clipboard(Some(value.clone()));
        app.press("粘贴发布申请").unwrap();
        app.wait_for("签名批准此构件").unwrap();
        app.set_environment("leave", |env| env.lifecycle = Lifecycle::Background)
            .unwrap();
        app.set_environment("return", |env| env.lifecycle = Lifecycle::Active)
            .unwrap();
        app.wait_for("已离开前台，请重新粘贴并核对。").unwrap();
        assert!(!app.shows("签名批准此构件"));
        app.press("粘贴发布申请").unwrap();
        app.wait_for("签名拒绝此提交").unwrap();
        app.press("签名拒绝此提交").unwrap();
        app.wait_for("未复制签名。请检查申请时间及生物识别结果。")
            .unwrap();
        assert_eq!(app.screen().clipboard(), Some(value.as_str()));
        assert!(!app.shows("签名批准此构件"));
        Ok(())
    }
}
