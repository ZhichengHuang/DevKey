//! Separate offline panel. Never send a decision through a Mac bridge or
//! accept a signing payload from the pasteboard without rebuilding it.
mod list;
use super::{enclave, now};
use anyhow::{Result, ensure};
use devkey_protocol::deployment::{
    APPROVED, BRANCH, Decision, Receipt, Request, Stage, WORKFLOW, digest,
};
use list::List;
use nsh_base::{button, theme};
use nsh_core::{platform::Lifecycle, prelude::*, time::Instant};

#[derive(Clone, PartialEq)]
struct Review {
    request: Request,
    stage: Option<Stage>,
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
        let text = text.strip_suffix('\n').unwrap_or(text);
        let (request, stage) = devkey_protocol::deployment::inbox::item(text)?;
        let seen = now();
        ensure!(
            request.pending_at(seen) && request.rule.reviewer == fingerprint(false)?.1,
            "unavailable"
        );
        Ok(Self {
            request,
            stage,
            seen,
            opened: nsh_core::time::now(),
        })
    }
    fn remaining(&self, at: u64) -> u64 {
        let tick = nsh_core::time::now();
        if at < self.seen || tick < self.opened {
            return 0;
        }
        let elapsed = tick.duration_since(self.opened).as_secs();
        self.request
            .expires()
            .saturating_sub(at.max(self.seen.saturating_add(elapsed)))
    }
    fn live(&self, at: u64) -> bool {
        self.remaining(at) > 0
    }
    fn decide(&self, decision: Decision) -> Result<String> {
        ensure!(
            self.request.rule.reviewer == fingerprint(false)?.1,
            "reviewer changed"
        );
        let at = now();
        ensure!(self.live(at), "stale request");
        let message = match &self.stage {
            Some(stage) => stage.message(&self.request, decision, at)?,
            None => self.request.message(decision, at)?,
        };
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
    let queue = signal(None::<List>);
    let busy = signal(false);
    let confirming = signal(false);
    let epoch = signal(0u64);
    let note = signal(String::new());
    let destination = signal(None::<String>);
    let deselect = move || {
        row.set(None);
        confirming.set(false);
        epoch.set(epoch.get().wrapping_add(1));
    };
    let clear = move || {
        destination.set(None);
        queue.set(None);
        deselect();
    };
    let expired = move || {
        clear();
        note.set("清单已到期或无法核对，请重新取得待审清单。".into());
    };
    effect(move || {
        if lifecycle() == Lifecycle::Background {
            untracked(|| {
                clear();
                note.set("已离开前台，请重新粘贴并核对。".into());
            });
        }
    });
    let remaining = signal(0u64);
    let timer = stored(None::<Spawned<()>>);
    effect(move || {
        if let Some(task) = timer.replace(None) {
            task.cancel();
        }
        let generation = epoch.get();
        let selected = row.get();
        let entries = queue.get();
        if selected.is_none() && entries.is_none() {
            return;
        }
        // While browsing, retire the whole snapshot on the first expiry.
        // An open detail has its own deadline. Going back rechecks the list.
        let left = move || match &selected {
            Some(review) => review.remaining(now()),
            None => entries.as_ref().map_or(0, List::left),
        };
        remaining.set(left());
        timer.replace(Some(owner.run(|| {
            set_interval(std::time::Duration::from_secs(1), move || {
                if generation != epoch.get() {
                    return;
                }
                let seconds = left().min(remaining.get());
                remaining.set(seconds);
                if seconds == 0 {
                    if row.get().is_some() {
                        clear();
                        note.set("发布申请已到期，请在发布端核对状态。".into());
                    } else {
                        expired();
                    }
                }
            })
        })));
    });
    let active = move || open.get() && lifecycle() == Lifecycle::Active;
    let paste =
        move |multiple: bool| {
            if !active() || busy.get() || row.get().is_some() || queue.get().is_some() {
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
                        if multiple {
                            match List::load(&value) {
                                Ok(list) => queue.set(Some(list)),
                                Err(_) => note
                                    .set("无法核对完整清单。请检查格式、期限与专用公钥。".into()),
                            }
                        } else {
                            match Review::load(&value) {
                                Ok(review) => row.set(Some(review)),
                                Err(_) => note
                                    .set("无法核对申请，请检查格式、审批公钥和两端时间。".into()),
                            }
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
        let generation = epoch.get();
        let approve = action == Decision::Approve;
        let stage = review.stage.is_some();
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
                if busy.get()
                    || !active()
                    || epoch.get() != generation
                    || row.get().as_ref() != Some(&review)
                {
                    return;
                }
                busy.set(true);
                if approve && stage && !confirming.get() {
                    busy.set(false);
                    return;
                }
                // Once signed, show where this one receipt belongs. Retain no
                // other requests or copy of the signature in application state.
                let target = queue.with(Option::is_some).then(|| {
                    format!(
                        "交回原发布目录 · {}\n{}",
                        wrap(&review.request.rule.host),
                        wrap(&review.request.id)
                    )
                });
                let signed = review.decide(action);
                let same =
                    active() && generation == epoch.get() && row.get().as_ref() == Some(&review);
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
                                        destination.set(target);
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
                text(if approve && stage {
                    "签名允许上传候选版本"
                } else if approve {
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
            .child(text("离线核对 DevKey-accounts.zip。请独立核对来源、权限、目标和摘要。普通导出只生成副本，候选版本审批会授权上传到 Cloudflare。"))
            .child(text(move || note.get()))
            .child(when(move || destination.with(Option::is_some),
                move || text(move || destination.get().unwrap_or_default())))
            .child(dynamic(move ||{
                let mut body=view().gap_3();
                let generation = epoch.get();
                let current = move || active() && !busy.get() && generation == epoch.get();
                let cancel = move || { if current() {clear();} };
                if let Some(review)=row.get(){
                    let r=&review.request;
                    if let Some(scope)=&review.stage{
                        body=body
                            .child(text("上传 Cloudflare 候选版本").font_weight(FontWeight::SEMIBOLD))
                            .child(text("允许发布机申请单个 Worker 的编辑权限，最长 120 秒。权限可修改该服务及密钥。DevKey 仅上传一次，不切流量，不改域名或迁移数据。"))
                            .child(text(format!("Cloudflare 账号\n{}\n脚本 ID\n{}",wrap(&scope.account),wrap(&scope.script))))
                            .child(text(format!("D1 数据库\n{}\n限流命名空间 {}\n关闭注册，每分钟 30 次。",wrap(&scope.database),scope.namespace)));
                    }else{
                        body=body.child(text("仅导出本地 ZIP"));
                    }
                    body=body
                        .child(text(format!("目标域名\n{}\nWorker\n{}",wrap(&r.rule.host),wrap(&r.rule.worker))))
                        .child(text(format!("GitHub\n{}\n{BRANCH}\n{WORKFLOW}\n运行 {} · 第 {} 次",wrap(&r.rule.repository),r.run,r.attempt)))
                        .child(text(format!("提交\n{}\nZIP SHA-256\n{}",wrap(&r.sha),wrap(&r.artifact))))
                        .child(text(format!("申请\n{}",wrap(&r.id))))
                        .child(text(move || format!("剩余核对时间 {} 分 {} 秒",remaining.get()/60,remaining.get()%60)))
                        .child(text("批准仅一次，签名后最多 5 分钟有效。拒绝会阻止此规则再次申请同一提交。只交回一个决定，发布端以首次有效决定为准。"))
                        ;
                    if review.stage.is_some() && !confirming.get(){
                        let expected=review.clone();
                        body=body.child(button().p_3().disabled(move ||busy.get()).on_press(move ||{
                            if current() && expected.live(now()) && row.get().as_ref()==Some(&expected){confirming.set(true)}
                        }).child(text("已核对账号和脚本，继续")));
                    }else{
                        body=body.child(decision(review.clone(),Decision::Approve));
                    }
                    body=body.child(decision(review,Decision::Reject))
                        .child(button().p_3().disabled(move ||busy.get()).on_press(cancel).child(text("取消核对")));
                    if queue.with(Option::is_some) {
                        body=body.child(button().p_2().disabled(move ||busy.get()).on_press(move || {
                            if !current(){return;}
                            if queue.with(|q|q.as_ref().is_some_and(List::current)) {
                                deselect();
                            } else {
                                expired();
                            }
                        }).child(text("返回待审清单")));
                    }
                }else if let Some(list) = queue.get(){
                    body=body.child(list.panel(remaining,move |review|{
                        if !current() || row.with(Option::is_some){return;}
                        if !queue.with(|q|q.as_ref().is_some_and(List::current)){
                            expired();
                            return;
                        }
                        deselect();
                        row.set(Some(review));
                    })).child(button().p_3().on_press(cancel).child(text("清空待审清单")));
                }else{
                    body=body.child(button().p_3().rounded(px(10.)).bg(move || theme().secondary)
                        .disabled(move ||busy.get()).on_press(move ||paste(false)).child(text("粘贴发布申请")))
                        .child(button().p_3().rounded(px(10.)).bg(move ||theme().secondary)
                            .disabled(move ||busy.get()).on_press(move ||paste(true)).child(text("粘贴待审清单")))
                        .child(button().p_3().disabled(move ||busy.get()).on_press(key).child(text("复制专用发布公钥")));
                }
                body
            }))))
}

#[cfg(test)]
pub(super) mod tests {
    mod queue;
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
        assert!(
            input.starts_with(b"devkey.deployment.v1\nreview-accounts-zip\n")
                || input.starts_with(b"devkey.deployment.v1\nstage-accounts-version\n")
        );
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
    fn staging_uses_distinct_consent_and_binds_every_cloud_resource() -> Result<()> {
        let mut app =
            nsh_testing::Headless::start(nsh_engine::EngineConfig::new(nsh_engine::Root::of::<
                crate::App,
            >()))
            .unwrap();
        app.wait_for("离线发布审批").unwrap();
        app.press("离线发布审批").unwrap();
        app.wait_for("粘贴发布申请").unwrap();
        let req = Request {
            attempt: 1,
            ..sample()
        };
        let stage = Stage {
            account: "ab".repeat(16),
            script: "cd".repeat(16),
            database: "10203040-1020-3040-1020-304050607080".into(),
            namespace: "9921".into(),
        };
        let wire = stage.encode(&req)?;
        assert!(Request::parse(&wire).is_err());
        assert!(Stage::parse(&wire.replace("9921", "09921")).is_err());
        assert!(Stage::parse(&wire.replace(&stage.script, "*")).is_err());
        app.set_clipboard(Some(wire.clone()));
        app.press("粘贴发布申请").unwrap();
        app.wait_for("上传 Cloudflare 候选版本").unwrap();
        app.wait_for(&format!(
            "text:Cloudflare 账号\n{}\n脚本 ID\n{}",
            wrap(&stage.account),
            wrap(&stage.script)
        ))
        .unwrap();
        assert!(!app.shows("签名批准此构件") && !app.shows("签名允许上传候选版本"));
        app.press("已核对账号和脚本，继续").unwrap();
        app.wait_for("签名允许上传候选版本").unwrap();
        assert_eq!(app.screen().clipboard(), Some(wire.as_str()));
        app.press("签名允许上传候选版本").unwrap();
        app.wait_for("text:已复制批准签名。请通过可信渠道交给发布端并核实状态。")
            .unwrap();
        let receipt = Receipt::parse(app.screen().clipboard().unwrap())?;
        let sig = Signature::from_der(&receipt.signature)?;
        let valid = |msg: String| key().verifying_key().verify(msg.as_bytes(), &sig).is_ok();
        assert!(valid(stage.message(&req, Decision::Approve, receipt.at)?));
        assert!(!valid(req.message(Decision::Approve, receipt.at)?));
        for field in 0..4 {
            let mut other = stage.clone();
            match field {
                0 => other.account = "ef".repeat(16),
                1 => other.script = "ee".repeat(16),
                2 => other.database.replace_range(0..1, "9"),
                _ => other.namespace = "9922".into(),
            }
            assert!(!valid(other.message(
                &req,
                Decision::Approve,
                receipt.at
            )?));
        }
        app.set_clipboard(Some(wire));
        app.press("粘贴发布申请").unwrap();
        app.wait_for("已核对账号和脚本，继续").unwrap();
        assert!(!app.shows("签名允许上传候选版本"));
        app.press("签名拒绝此提交").unwrap();
        app.wait_for("text:已复制拒绝签名。请通过可信渠道交给发布端并核实状态。")
            .unwrap();
        let no = Receipt::parse(app.screen().clipboard().unwrap())?;
        assert_eq!(no.decision, Decision::Reject);
        key().verifying_key().verify(
            stage.message(&req, no.decision, no.at)?.as_bytes(),
            &Signature::from_der(&no.signature)?,
        )?;
        Ok(())
    }

    #[test]
    #[ignore = "isolated stage command regression with a disposable key"]
    fn stage_fixture_with_private_cli() -> Result<()> {
        let message = std::env::var("DEVKEY_TEST_STAGE_MESSAGE")?;
        let (stage, request) = Stage::parse(&message)?;
        ensure!(
            request.rule.host == "accounts.example.org"
                && request.rule.repository == "owner/project"
                && stage.account == "ab".repeat(16),
            "not an isolated test request"
        );
        let mut app =
            nsh_testing::Headless::start(nsh_engine::EngineConfig::new(nsh_engine::Root::of::<
                crate::App,
            >()))
            .unwrap();
        app.wait_for("离线发布审批").unwrap();
        app.press("离线发布审批").unwrap();
        app.wait_for("粘贴发布申请").unwrap();
        app.set_clipboard(Some(message));
        app.press("粘贴发布申请").unwrap();
        app.wait_for("已核对账号和脚本，继续").unwrap();
        app.press("已核对账号和脚本，继续").unwrap();
        app.wait_for("签名允许上传候选版本").unwrap();
        app.press("签名允许上传候选版本").unwrap();
        app.wait_for("text:已复制批准签名。请通过可信渠道交给发布端并核实状态。")
            .unwrap();
        println!("TEST_STAGE_RECEIPT={}", app.screen().clipboard().unwrap());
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

    #[test]
    fn release_countdown_removes_expired_controls() -> Result<()> {
        let mut config = nsh_engine::EngineConfig::new(nsh_engine::Root::of::<crate::App>());
        config.clock = nsh_core::time::Clock::manual(std::time::UNIX_EPOCH);
        let mut app = nsh_testing::Headless::start(config).unwrap();
        app.wait_for("离线发布审批").unwrap();
        app.press("离线发布审批").unwrap();
        app.wait_for("粘贴发布申请").unwrap();
        let value = Request {
            created: now() - 880,
            ..sample()
        }
        .encode()?;
        app.set_clipboard(Some(value.clone()));
        app.press("粘贴发布申请").unwrap();
        app.wait_for("签名批准此构件").unwrap();
        app.fast_forward(std::time::Duration::from_secs(21))
            .unwrap();
        app.wait_for("发布申请已到期，请在发布端核对状态。")
            .unwrap();
        assert!(!app.shows("签名批准此构件") && !app.shows("签名拒绝此提交"));
        assert_eq!(app.screen().clipboard(), Some(value.as_str()));
        Ok(())
    }

    #[test]
    #[ignore = "requires the locally built devkey-review, a fresh private directory and an accounts ZIP"]
    fn offline_review_with_cli() -> Result<()> {
        use anyhow::Context;
        use std::{
            env, fs,
            io::Write,
            path::PathBuf,
            process::{Command, Stdio},
        };
        let cli = PathBuf::from(env::var_os("DEVKEY_REVIEW_BIN").context("missing binary")?);
        let artifact = PathBuf::from(env::var_os("DEVKEY_REVIEW_ZIP").context("missing package")?);
        let dir =
            PathBuf::from(env::var_os("DEVKEY_REVIEW_DIR").context("missing private directory")?);
        ensure!(
            cli.is_absolute()
                && artifact.is_absolute()
                && dir.is_absolute()
                && !dir.try_exists()?,
            "new private gate required"
        );
        let call = |target: &std::path::Path,
                    action: &str,
                    args: &[&str],
                    value: &str,
                    ok: bool|
         -> Result<String> {
            let mut proc = Command::new(&cli)
                .arg(action)
                .arg(target)
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?;
            proc.stdin.take().unwrap().write_all(value.as_bytes())?;
            let out = proc.wait_with_output()?;
            ensure!(
                out.status.success() == ok && (ok || out.stdout.is_empty()),
                "unexpected {action} outcome"
            );
            Ok(String::from_utf8(out.stdout)?.trim_end().to_owned())
        };
        let invoke = |action: &str, args: &[&str], value: &str, ok: bool| {
            call(&dir, action, args, value, ok)
        };
        let mut app =
            nsh_testing::Headless::start(nsh_engine::EngineConfig::new(nsh_engine::Root::of::<
                crate::App,
            >()))
            .unwrap();
        app.wait_for("离线发布审批").unwrap();
        app.press("离线发布审批").unwrap();
        app.wait_for("复制专用发布公钥").unwrap();
        app.press("复制专用发布公钥").unwrap();
        app.wait_for(&format!(
            "text:发布公钥已复制，向发布端核对指纹\n{}",
            wrap(&fingerprint(false)?.1)
        ))
        .unwrap();
        let key = app.screen().clipboard().unwrap();
        assert_eq!(
            invoke(
                "init",
                &["owner/project", "review.example.org", "staging"],
                key,
                true
            )?,
            digest(key.as_bytes())
        );
        let zip = artifact.to_str().unwrap();
        let sha = env::var("DEVKEY_REVIEW_SHA")?;
        let other = dir.join("other-site");
        call(
            &other,
            "init",
            &["owner/project", "other.example.org", "staging"],
            key,
            true,
        )?;
        let second = call(&other, "request", &[&sha, "178", "2", zip], "", true)?;
        for approve in [true, false] {
            let request = invoke("request", &[&sha, "178", "2", zip], "", true)?;
            let r = Request::parse(&request)?;
            assert_eq!(r.artifact, digest(&fs::read(&artifact)?));
            if approve {
                let list = call(&other, "inbox", &[dir.to_str().unwrap()], "", true)?;
                assert!(list.ends_with(&format!("{second}\n{request}")));
                app.set_clipboard(Some(list));
                app.press("粘贴待审清单").unwrap();
                app.wait_for("离线待审 · 2 个站点 · 2 条申请").unwrap();
                app.press(&queue::label(&r, false)).unwrap();
            } else {
                app.set_clipboard(Some(request));
                app.press("粘贴发布申请").unwrap();
            }
            app.wait_for("签名批准此构件").unwrap();
            app.press(if approve {
                "签名批准此构件"
            } else {
                "签名拒绝此提交"
            })
            .unwrap();
            let kind = if approve { "批准" } else { "拒绝" };
            app.wait_for(&format!(
                "text:已复制{kind}签名。请通过可信渠道交给发布端并核实状态。"
            ))
            .unwrap();
            let receipt = app.screen().clipboard().unwrap();
            call(&other, "record", &[], receipt, false)?;
            let state: serde_json::Value =
                serde_json::from_str(&invoke("record", &[], receipt, true)?)?;
            assert_eq!(
                state["status"],
                if approve { "approved" } else { "rejected" }
            );
            invoke("record", &[], receipt, false)?;
            let args = [r.id.as_str(), &sha, "178", "2", zip];
            invoke("export", &args, "", approve)?;
            invoke("export", &args, "", false)?;
            let published = dir.join(format!("{}.zip", r.id));
            if approve {
                assert_eq!(fs::read(&artifact)?, fs::read(published)?);
            } else {
                assert!(!published.try_exists()?);
                invoke("request", &[&sha, "179", "1", zip], "", false)?;
            }
        }
        assert!(call(&other, "inbox", &[], "", true)?.ends_with(&second));
        println!(
            "Verified offline iPhone UI and review CLI with test keys, denial, one export and replay refusal."
        );
        Ok(())
    }
}
