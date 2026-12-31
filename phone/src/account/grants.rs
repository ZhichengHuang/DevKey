//! Catalog approvals stay separate from Mac permissions and login proofs.
mod cosign;
mod declarations;
mod handoff;
mod link;
pub(super) use devkey_cloud::grants::finance::link::Link as FinanceLink;
mod saved;
mod unclaimed;
use super::*;
pub(super) use declarations::Declarations;
use devkey_cloud::grants::link::LookupLink;
use devkey_cloud::{
    grants::{Claim, Decision, REVIEW, Receipt, ReviewStatus, client_fingerprint},
    sessions::session_id,
};
use nsh_core::{platform::Lifecycle, time::Instant};
pub(super) use saved::Saved;
pub(super) use unclaimed::Unclaimed;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Catalog,
    Paid,
    Pinned,
    Cosign,
    Finance,
    Link,
    PaidLink,
}
impl Kind {
    pub(super) fn is_link(self) -> bool {
        matches!(self, Self::Link | Self::PaidLink)
    }
}

// A single query source, so a link can never silently become a lookup
// for the first request, another ticket, or another kind of approval.
pub(super) enum Source {
    Next,
    Ticket(String),
    Pinned(String, String),
    Cosign(String, String),
    Finance(String, String, Option<FinanceLink>),
    Row(devkey_cloud::grants::summary::Entry),
    Link(LookupLink),
}

#[derive(Clone, PartialEq)]
pub(super) struct Lookup {
    pub(super) kind: Kind,
    ticket: String,
    // Some("") is a required but unfilled fingerprint. Never downgrade to
    // an ordinary lookup because a value is missing or incorrectly pasted.
    pub(super) fingerprint: Option<String>,
}

#[derive(Clone, PartialEq)]
pub(super) struct Review {
    finance: Option<devkey_cloud::grants::finance::Offer>,
    handoff: Option<FinanceLink>,
    reviewer: Option<String>,
    cosign: Option<devkey_cloud::grants::team::cosign::Offer>,
    claim: Claim,
    expected_client: Option<String>,
    link: Option<LookupLink>,
    seen: u64,
    opened: Instant,
}
// Only keep the fields needed for a short-lived receipt, never the prompt.
#[derive(Clone, PartialEq)]
pub(super) struct Tracked {
    query: ReviewStatus,
    session: String,
    owner: String,
    seen: u64,
    opened: Instant,
    acknowledged: bool,
    paid: bool,
    code: Option<String>,
}
impl Tracked {
    pub(super) fn label(&self) -> String {
        let title = if self.paid {
            "计费申请 "
        } else {
            "模型列表授权 cg-"
        };
        format!(
            "{title}{}\n{}\n客户端 {}\n{}仅领取前可撤回。",
            self.query.ticket,
            self.code
                .as_ref()
                .map(|code| format!("核对码 {code}"))
                .unwrap_or_else(|| "未保留正文和核对码，请比对完整编号。".into()),
            self.query.device,
            if self.acknowledged {
                ""
            } else {
                "提交回复未确认，以最新查询为准。"
            }
        )
    }
}

impl Review {
    fn load(session: &Session, body: &str, at: u64, paid: bool) -> Result<Self> {
        let shape: serde_json::Value = serde_json::from_str(body)?;
        let (claim, reviewer, shape) = if paid && shape.get("finance_reviewer").is_some() {
            let m: devkey_cloud::grants::finance::Member = serde_json::from_str(body)?;
            ensure!(
                shape.is_object()
                    && devkey_cloud::grants::id(&m.finance_reviewer)
                    && m.finance_reviewer != session.id
                    && devkey_cloud::grants::budget::Policy::for_claim(true, &m.claim).is_some(),
                "invalid finance consent"
            );
            (m.claim, Some(m.finance_reviewer), &shape["claim"])
        } else {
            (serde_json::from_str::<Claim>(body)?, None, &shape)
        };
        ensure!(shape["target"].is_object(), "invalid request");
        ensure!(
            if paid {
                devkey_cloud::grants::Generation::named_input(&shape["generation"])
            } else {
                shape.get("generation").is_none()
            },
            "wrong approval scope"
        );

        ensure!(
            claim.owner == session.id && session.expires > at && claim.valid(&session.origin, at),
            "unavailable"
        );
        Ok(Self {
            claim,
            expected_client: None,
            cosign: None,
            finance: None,
            handoff: None,
            reviewer,
            link: None,
            seen: at,
            opened: nsh_core::time::now(),
        })
    }
    fn client_matches(&self, origin: &str) -> bool {
        self.expected_client.as_ref().is_none_or(|expected| {
            let c = &self.claim;
            c.generation.is_none()
                && client_fingerprint(&c.target.resource(origin), &c.owner, &c.device).as_ref()
                    == Some(expected)
        })
    }

    fn remaining(&self, at: u64) -> u64 {
        let current = nsh_core::time::now();
        if current < self.opened || at < self.seen {
            return 0;
        }
        self.finance
            .as_ref()
            .map_or(self.claim.issued + REVIEW, |f| f.until)
            .min(self.handoff.as_ref().map_or(u64::MAX, FinanceLink::until))
            .saturating_sub(
                at.max(
                    self.seen
                        .saturating_add(current.duration_since(self.opened).as_secs()),
                ),
            )
    }
    fn decision(&self, s: &Session, approve: bool) -> Result<Decision> {
        let at = now();
        ensure!(
            s.expires > at
                && self.remaining(at) > 0
                && self.claim.valid(&s.origin, at)
                && self.cosign.is_none()
                && self.finance.is_none()
                && self.handoff.is_none()
                && self.claim.owner == s.id
                && self.client_matches(&s.origin)
                && self
                    .link
                    .as_ref()
                    .is_none_or(|l| l.matches(&s.origin, &self.claim, at)),
            "review expired"
        );
        let hash = session_hash(&s.origin, &s.secret).context("session")?;
        let mut d = Decision {
            finance_reviewer: self.reviewer.clone(),
            claim: self.claim.clone(),
            approve,
            session_id: session_id(&s.origin, &hash).context("session")?,
            signature: String::new(),
        };
        enclave::account_grant_decision(&s.origin, &mut d)?;
        ensure!(
            self.remaining(now()) > 0 && s.expires > now(),
            "decision expired"
        );
        Ok(d)
    }
}
// No URL, host, account, secret or shortened check code in a lookup.
// Paid requests use the original 43 characters, including any "cg-" that
// happens to occur at the beginning of a random base64url ticket.
fn lookup_ticket(input: &str, paid: bool) -> Option<&str> {
    let value = input.trim();
    let ticket = if paid {
        value
    } else {
        value.strip_prefix("cg-")?
    };
    devkey_cloud::grants::id(ticket).then_some(ticket)
}

impl Session {
    fn grant_request(
        &self,
        paid: bool,
        decision: Option<&Decision>,
        ticket: Option<&str>,
    ) -> Result<HttpRequest> {
        ensure!(now() < self.expires, "expired");
        let kind = if paid { "streams" } else { "grants" };
        ensure!(
            decision.is_none_or(|d| d.claim.generation.is_some() == paid),
            "mixed scope"
        );
        let (path, body) = match (decision, ticket) {
            (Some(d), None) => ("decide", serde_json::to_vec(d)?),
            (None, None) => ("next", b"{}".to_vec()),
            (None, Some(id)) if devkey_cloud::grants::id(id) => (
                "next",
                serde_json::to_vec(&serde_json::json!({"ticket":id}))?,
            ),
            _ => anyhow::bail!("invalid lookup"),
        };
        Ok(
            HttpRequest::post(format!("{}/v1/{kind}/{path}", self.origin), body)
                .header("Authorization", format!("Bearer {}", self.secret.as_str())),
        )
    }
}
impl Panel {
    pub(super) fn lookup_field(
        self,
        epoch: u64,
        fingerprint: bool,
        kind: Kind,
    ) -> impl IntoElement {
        input()
            .value(move || {
                self.lookup.with(|v| {
                    v.as_ref()
                        .and_then(|v| {
                            if fingerprint {
                                v.fingerprint.clone()
                            } else {
                                Some(v.ticket.clone())
                            }
                        })
                        .unwrap_or_default()
                })
            })
            .placeholder(if fingerprint {
                "客户端指纹 dc1-…"
            } else if kind == Kind::PaidLink {
                "计费生成查找链接"
            } else if kind == Kind::Link {
                "模型列表查找链接"
            } else if kind == Kind::Finance {
                "费用复核链接或 43 位编号"
            } else if matches!(kind, Kind::Pinned | Kind::Cosign) {
                "模型列表授权编号 cg-…"
            } else {
                "授权编号或计费申请编号"
            })
            .on_change(move |value: &str| {
                if self.busy.get() || self.epoch.get() != epoch {
                    return;
                }
                self.lookup.update(|state| {
                    if let Some(form) = state
                        && form.kind == kind
                    {
                        if fingerprint {
                            form.fingerprint = Some(value.to_owned());
                        } else {
                            form.ticket = if (kind.is_link() && value.len() > 180)
                                || (kind == Kind::Finance
                                    && value.len() > devkey_cloud::grants::finance::link::MAX_LEN)
                            {
                                String::new()
                            } else {
                                value.to_owned()
                            };
                        }
                    }
                });
            })
            .p_3()
            .border_1()
            .border_color(move || theme().input)
            .text_color(move || theme().foreground)
            .rounded(px(10.))
    }

    pub(super) fn fetch_review(self, s: Rc<Session>, paid: bool, source: Source) {
        if self.busy.get() || lifecycle() != Lifecycle::Active || s.expires <= now() {
            return;
        }
        self.inventory.set(None);
        self.close_review();
        self.confirm.set(None);
        let epoch = self.epoch.get();
        self.info.set(
            if paid {
                "正在查询计费生成申请…"
            } else {
                "正在查询本站模型申请…"
            }
            .into(),
        );
        self.busy.set(true);
        self.launch(async move {
            let current = || {
                self.epoch.get() == epoch
                    && lifecycle() == Lifecycle::Active
                    && self
                        .current
                        .with(|v| v.as_ref().is_some_and(|current| Rc::ptr_eq(current, &s)))
            };
            let next = async {
                ensure!(current(), "account view closed");
                let wanted = match &source {
                    Source::Finance(ticket, pin, link) => {
                        ensure!(paid, "wrong scope");
                        return cosign::finance_lookup(&s, ticket, pin, link.as_ref()).await;
                    }
                    Source::Cosign(ticket, pin) => {
                        ensure!(!paid, "wrong scope");
                        return cosign::lookup(&s, ticket, pin).await;
                    }
                    Source::Next => None,
                    Source::Ticket(id) | Source::Pinned(id, _) => Some(id.as_str()),
                    Source::Row(row) => Some(row.ticket.as_str()),
                    Source::Link(link) => {
                        ensure!(
                            paid == link.paid() && link.for_account(&s.origin, &s.id, now()),
                            "wrong lookup scope"
                        );
                        Some(link.ticket())
                    }
                };
                let (status, body) = send(s.grant_request(paid, None, wanted)?).await?;
                ensure!(status == 200, "no pending catalog read");
                let mut review = Review::load(&s, &body, now(), paid)?;
                ensure!(
                    wanted.is_none_or(|id| id == review.claim.ticket),
                    "wrong ticket"
                );
                match &source {
                    Source::Row(row) => ensure!(row.matches(&review.claim), "changed entry"),
                    Source::Pinned(_, pin) => {
                        review.expected_client = Some(pin.clone());
                        ensure!(review.client_matches(&s.origin), "wrong client");
                    }
                    Source::Link(link) => {
                        ensure!(
                            link.matches(&s.origin, &review.claim, now()),
                            "wrong lookup reply"
                        );
                        review.link = Some(link.clone());
                    }
                    Source::Cosign(..) | Source::Finance(..) => anyhow::bail!("unexpected cosign"),
                    Source::Next | Source::Ticket(_) => {}
                }
                Ok::<_, anyhow::Error>(review)
            }
            .await;
            self.busy.set(false);
            if !current() {
                return;
            }
            match next {
                Ok(r) => {
                    self.info.set(if r.finance.is_some() {
                        format!("{}\n请与成员独立核对申请编号、申报金额和目标。", s.origin)
                    } else {
                        format!("{}\n请与发起端核对完整核对码和目标。", s.origin)
                    });
                    self.grant.set(Some(r));
                }
                Err(_) if paid && matches!(source, Source::Link(_)) => self
                    .info
                    .set("无法核实链接对应的计费申请。请在原客户端核对状态，勿重复提交。".into()),
                Err(_) if matches!(source, Source::Link(_)) => self.info.set(
                    "无法核实链接对应的模型列表申请。请在原客户端核对状态，勿重复提交。".into(),
                ),
                Err(_) if matches!(source, Source::Row(_)) => self
                    .info
                    .set("无法核实所选申请，可能已变化或失效。请重新查看待审申请。".into()),
                Err(_) if matches!(source, Source::Finance(..)) => self
                    .info
                    .set("无法核实费用，请核对成员已确认、所有者身份、编号和指纹。".into()),
                Err(_) if matches!(source, Source::Cosign(..)) => self.info.set(
                    "无法联签，请核对本站所有者身份、双人模式、成员申请编号和客户端指纹。".into(),
                ),
                Err(_) if matches!(source, Source::Pinned(..)) => self.info.set(
                    "未能同时核实申请和客户端。请核对原编号、指纹、站点、设备和有效期。".into(),
                ),
                Err(_) if matches!(source, Source::Ticket(_)) => self.info.set(
                    "未找到匹配的待批申请。请核对本站、账号、类型、编号、有效期和服务版本。".into(),
                ),
                Err(_) => self.info.set(
                    if paid {
                        "没有计费申请，请核对本站登录和计费权限。"
                    } else {
                        "没有可查看的申请，请检查登录、站点和客户端登记。"
                    }
                    .into(),
                ),
            }
        });
    }

    pub(in crate::account) fn review_grant(self, s: Rc<Session>, action: Action) {
        if self.busy.get() || lifecycle() != Lifecycle::Active || s.expires <= now() {
            return;
        }
        match action {
            Action::Lookup(_, epoch) | Action::CloseLookup(epoch) | Action::Decide(_, epoch)
                if epoch != self.epoch.get() =>
            {
                return;
            }
            Action::OpenLookup(_) | Action::CloseLookup(_) => {
                self.inventory.set(None);
                self.close_review();
                self.confirm.set(None);
                if let Action::OpenLookup(kind) = action {
                    self.lookup.set(Some(Lookup {
                        ticket: String::new(),
                        kind,
                        fingerprint: matches!(kind, Kind::Pinned | Kind::Cosign | Kind::Finance)
                            .then(String::new),
                    }));
                    if kind == Kind::PaidLink {
                        self.info.set("核对计费生成查找链接".into());
                    } else if kind == Kind::Link {
                        self.info.set("核对模型列表查找链接".into());
                    } else {
                        self.info.set(format!("{}\n账号 {}", s.origin, s.id));
                    }
                }
                return;
            }
            _ => {}
        }
        self.inventory.set(None);
        if matches!(
            action,
            Action::NextGrant | Action::NextStream | Action::Lookup(..)
        ) {
            let paid = matches!(
                action,
                Action::NextStream | Action::Lookup(Kind::Paid | Kind::Finance, _)
            );
            let source = if let Action::Lookup(kind, _) = action {
                let Some(input) = self.lookup.get() else {
                    return;
                };
                if input.kind.is_link() || kind.is_link() {
                    if input.kind == kind {
                        self.find_link(s, &input);
                    }
                    return;
                }
                if matches!(kind, Kind::Pinned | Kind::Cosign | Kind::Finance)
                    != input.fingerprint.is_some()
                    || ((kind == Kind::Finance || input.kind == Kind::Finance)
                        && input.kind != kind)
                    || ((kind == Kind::Cosign || input.kind == Kind::Cosign) && input.kind != kind)
                {
                    return;
                }
                let handoff = (kind == Kind::Finance)
                    .then(|| FinanceLink::parse(&input.ticket))
                    .flatten();
                let Some(ticket) = handoff
                    .as_ref()
                    .map(FinanceLink::ticket)
                    .or_else(|| lookup_ticket(&input.ticket, paid))
                else {
                    self.info.set(
                        if kind == Kind::Finance {
                            "请填写完整费用复核链接或 43 位申请编号。"
                        } else if paid {
                            "请填写计费申请的完整 43 位编号。"
                        } else {
                            "请填写以 cg- 开头的完整授权编号。"
                        }
                        .into(),
                    );
                    return;
                };
                let pin = input.fingerprint.as_deref().map(str::trim);
                if pin.is_some_and(|value| {
                    !value
                        .strip_prefix("dc1-")
                        .is_some_and(devkey_cloud::grants::id)
                }) {
                    self.info.set("请填写以 dc1- 开头的完整客户端指纹。".into());
                    return;
                }
                match pin {
                    Some(pin) if kind == Kind::Finance => {
                        if handoff
                            .as_ref()
                            .is_some_and(|link| !link.for_client(&s.origin, &s.id, pin, now()))
                        {
                            self.info.set(
                                "复核链接与本站、账号或指纹不符，或已到期。未发起查询。".into(),
                            );
                            return;
                        }
                        Source::Finance(ticket.to_owned(), pin.to_owned(), handoff)
                    }
                    Some(pin) if kind == Kind::Cosign => {
                        Source::Cosign(ticket.to_owned(), pin.to_owned())
                    }
                    Some(pin) => Source::Pinned(ticket.to_owned(), pin.to_owned()),
                    None => Source::Ticket(ticket.to_owned()),
                }
            } else {
                if self.lookup.with(Option::is_some) {
                    return;
                }
                Source::Next
            };
            self.fetch_review(s, paid, source);
            return;
        }
        let Action::Decide(approve, _) = action else {
            return;
        };
        let Some(r) = self.grant.get() else { return };
        if r.remaining(now()) == 0 {
            self.close_review();
            self.info.set("申请已过期，请重新查询。".into());
            return;
        }
        if self.confirm.get() != Some(action) {
            self.confirm.set(Some(action));
            return;
        }
        let keep_declaration = approve && self.declarations.selected();
        self.close_review();
        let epoch = self.epoch.get();
        if r.cosign.is_some() || r.finance.is_some() {
            self.cosign(s, r, approve, epoch);
            return;
        }
        let Ok(d) = r.decision(&s, approve) else {
            self.info.set("未签名或已过期，请重新核对申请。".into());
            return;
        };
        if self.epoch.get() != epoch || lifecycle() != Lifecycle::Active {
            return;
        }
        self.busy.set(true);
        self.info.set("正在提交本站签名…".into());
        let handoff = FinanceLink::new(&s.origin, &d, now(), s.expires);
        self.launch(async move {
            let accepted = async {
                let (status, body) =
                    send(s.grant_request(d.claim.generation.is_some(), Some(&d), None)?).await?;
                ensure!(
                    status == 200 && body.trim_start().starts_with('{'),
                    "unknown result"
                );
                let ack: Receipt = serde_json::from_str(&body)?;
                ensure!(
                    ack.ticket == r.claim.ticket
                        && ack.state == if approve { "approved" } else { "denied" },
                    "unexpected receipt"
                );
                Ok::<_, anyhow::Error>(())
            }
            .await;
            self.busy.set(false);
            if self.epoch.get() == epoch {
                // Even if the response is lost, let the approving session
                // check this exact ticket. Never retain the original prompt.
                if approve
                    && lifecycle() == Lifecycle::Active
                    && s.expires > now()
                    && r.remaining(now()) > 0
                    && self
                        .current
                        .with(|v| v.as_ref().is_some_and(|current| Rc::ptr_eq(current, &s)))
                {
                    let entry = Tracked {
                        session: d.session_id.clone(),
                        owner: d.claim.owner.clone(),
                        seen: r.seen,
                        opened: r.opened,
                        acknowledged: accepted.is_ok(),
                        paid: d.claim.generation.is_some(),
                        code: Some(d.claim.code(&s.origin)),
                        query: ReviewStatus {
                            ticket: d.claim.ticket.clone(),
                            device: d.claim.device.clone(),
                            issued: d.claim.issued,
                            withdraw: false,
                        },
                    };
                    if keep_declaration {
                        self.declarations.remember(&entry, &d);
                    }
                    self.last_review.set(Some(entry));
                    if accepted.is_ok() {
                        self.handoff.set(handoff);
                        self.expire_handoff();
                    }
                }
                let note = match (accepted.is_ok(), approve) {
                    (true, true) if d.finance_reviewer.is_some() => {
                        "已确认并共享费用摘要。仍需指定所有者复核，领取前可撤回。"
                    }
                    (true, true) if d.claim.generation.is_some() => {
                        "已批准一次计费生成，请在发起端核对结果。"
                    }
                    (true, false) if d.claim.generation.is_some() => "已拒绝计费生成。",
                    (true, true) => "已批准模型列表读取，领取和使用结果请在发起端核对。",
                    (true, false) => "已拒绝此模型申请。",
                    (false, _) => "未确认决定。请在发起端核查，不会自动重试。",
                };
                self.info.set(note.into());
            }
        });
    }
    pub(super) fn approval_status(self, s: Rc<Session>, action: Action) {
        let Some(tracked) = self.last_review.get() else {
            return;
        };
        if self.busy.get() || lifecycle() != Lifecycle::Active || !tracked.valid_for(&s) {
            return;
        }
        self.declarations.hide();
        let mut q = tracked.query.clone();
        let paid = tracked.paid;
        if matches!(action, Action::WithdrawApproval(_)) && self.confirm.get() != Some(action) {
            self.confirm.set(Some(action));
            self.info.set(
                if paid {
                    "只撤回本页这笔批准。已领取的申请仍可能计费。"
                } else {
                    "仅撤回本次模型列表授权。已领取的令牌仍可能有效。"
                }
                .into(),
            );
            return;
        }
        q.withdraw = matches!(action, Action::WithdrawApproval(_));
        self.confirm.set(None);
        self.busy.set(true);
        let epoch = self.epoch.get();
        let kind = if paid { "streams" } else { "grants" };
        self.info.set("正在核对领取状态…".into());
        self.launch(async move {
            let result = async {
                let req = HttpRequest::post(
                    format!("{}/v1/{kind}/status", s.origin),
                    serde_json::to_vec(&q)?,
                )
                .header("Authorization", format!("Bearer {}", s.secret.as_str()));
                let (status, body) = send(req).await?;
                ensure!(
                    status == 200 && body.trim_start().starts_with('{'),
                    "missing receipt"
                );
                let ack: Receipt = serde_json::from_str(&body)?;
                ensure!(
                    ack.ticket == q.ticket && tracked.valid_for(&s),
                    "unexpected receipt"
                );
                Ok::<_, anyhow::Error>(ack.state)
            }
            .await;
            self.busy.set(false);
            if self.epoch.get() != epoch || lifecycle() != Lifecycle::Active {
                return;
            }
            if !self
                .current
                .with(|v| v.as_ref().is_some_and(|current| Rc::ptr_eq(current, &s)))
                || !self.last_review.with(|v| v.as_ref() == Some(&tracked))
            {
                return;
            }
            if !matches!(result.as_deref(), Ok("awaiting_owner")) {
                self.handoff.set(None);
            }
            let (terminal, note) = match result.as_deref() {
                Ok("withdrawn") if q.withdraw => (true, "已撤回本次批准，客户端无法再领取。"),
                Ok("awaiting_owner") if paid && !q.withdraw => {
                    (false, "成员已确认，正在等所有者复核。未领取前仍可撤回。")
                }
                Ok("released") if paid && !q.withdraw => {
                    (false, "所有者已批准，客户端尚未领取。领取前仍可撤回。")
                }
                Ok("approved") if !q.withdraw => (false, "查询时尚未领取，状态可能随时变化。"),
                Ok("collected") if !paid => (
                    true,
                    "模型列表授权已被领取，无法撤回。令牌从批准起最多有效 60 秒。",
                ),
                Ok("spent") if paid => (true, "批准已被领取，无法撤回。请核对服务商账单。"),
                Ok("inactive") => (true, "批准已失效，无法再领取。"),
                Ok("denied") => (true, "这笔申请已被拒绝或撤回。"),
                _ => (false, "未确认申请状态，请重新查询。"),
            };
            if terminal {
                self.saved.update(|saved| saved.remove(&tracked));
                self.close_review();
            }
            self.info.set(note.into());
        });
    }
    pub(crate) fn dismiss_grant(self) {
        self.readiness.set(None);
        self.cancel_site();
        if !self.saved.with(Saved::empty) {
            self.saved.set(Saved::default());
            self.info.set("已清除暂存回执，未改变云端批准状态。".into());
        }
        self.close_review();
    }

    fn close_review(self) {
        self.close_inbox();
        self.handoff.set(None);
        if self.clients.with(Option::is_some) {
            self.clients.set(None);
            self.confirm.set(None);
            self.info.set("已关闭设备管理，请重新查询。".into());
        }
        self.declarations.close(self.saved);
        if self.unclaimed.with(Option::is_some) {
            self.unclaimed.set(None);
            self.info.set("已关闭未领取授权列表。".into());
        }
        self.epoch.update(|n| *n = n.wrapping_add(1));
        if self.lookup.with(Option::is_some) {
            self.lookup.set(None);
            self.info.set("已关闭申请查找。".into());
        }
        if self.invitation.with(Option::is_some) {
            self.invitation.set(None);
            self.confirm.set(None);
            self.info
                .set("已关闭本机邀请页面。登记码和环境授权仍需单独取消。".into());
        }
        if self.last_review.with(Option::is_some) {
            self.last_review.set(None);
            self.confirm.set(None);
            self.info.set("已关闭本机回执，未改变云端批准状态。".into());
        }
        if self.grant.with(Option::is_some) {
            self.grant.set(None);
            self.confirm.set(None);
            self.info.set("已关闭模型申请，请重新查询。".into());
        }
    }
    pub(super) fn grant_card(self) -> impl IntoElement {
        let seconds = signal(0u64);
        let update = move || {
            if let Some(r) = self.grant.get() {
                let remaining = r.remaining(now());
                seconds.set(remaining);
                if remaining == 0 {
                    self.close_review();
                    self.info.set("申请已过期，请重新查询。".into());
                }
            }
        };
        update();
        set_interval(Duration::from_secs(1), update);
        let paid = move || {
            self.grant
                .with(|r| r.as_ref().is_some_and(|r| r.claim.generation.is_some()))
        };
        let epoch = self.epoch.get();
        let cosign = move || {
            self.grant
                .with(|r| r.as_ref().is_some_and(|r| r.cosign.is_some()))
        };
        let finance = move || {
            self.grant
                .with(|r| r.as_ref().is_some_and(|r| r.finance.is_some()))
        };
        let member = move || {
            self.grant
                .with(|r| r.as_ref().is_some_and(|r| r.reviewer.is_some()))
        };
        let choose = move |approve: bool| {
            let action = Action::Decide(approve, epoch);
            button()
                .p_3()
                .items_center()
                .rounded(px(10.))
                .bg(move || theme().background)
                .disabled(move || {
                    self.busy.get() || seconds.get() == 0 || lifecycle() != Lifecycle::Active
                })
                .on_press(move || self.perform(action))
                .child(text(move || {
                    match (approve, self.confirm.get() == Some(action)) {
                        (true, false) if finance() => "已核对费用，允许计费一次",
                        (true, true) if finance() => "确认所有者计费签名",
                        (true, false) if member() => "同意共享摘要并申请计费",
                        (true, true) if member() => "确认签名并交所有者复核",
                        (true, false) if cosign() => "已核对成员，联签读取",
                        (true, true) if cosign() => "确认所有者联签",
                        (true, false) if paid() => "已核对，批准一次计费生成",
                        (true, true) if paid() => "确认签名并允许计费",
                        (true, false) => "已核对，批准读取",
                        (true, true) => "确认签名批准",
                        (false, false) => "拒绝申请",
                        (false, true) => "确认签名拒绝",
                    }
                }))
        };
        view().gap_2().p_3().rounded(px(12.)).bg(move||theme().secondary)
            .child(when(move||self.grant.with(|r|r.as_ref().is_some_and(|r|r.handoff.is_some())),move||text("费用复核链接与申请匹配 · 请独立核对成员和金额")))
            .child(when(move || self.grant.with(|r| r.as_ref().is_some_and(|r| r.link.is_some())),
                move || text("申请与链接一致 · 请另行核对来源和核对码")))
            .child(when(move || self.grant.with(|r| r.as_ref().is_some_and(|r| r.expected_client.is_some())),
                move || text("客户端指纹匹配 · 仍需核对本次申请与目标")))
            .child(text(move||{
                let Some(r)=self.grant.get() else{return String::new()};
                let Some(s)=self.current.get() else{return String::new()};
                let c=&r.claim;
                if let Some(g)=&c.generation{
                    let region = if c.target.provider == "ark" { "\n火山方舟 · 北京区域" } else { "" };
                    return format!("计费生成 · 仅一次{region}\n申请 {}\n核对码 {}\n{}\n环境 {}\n模型 {}\n输出上限 {} token\n账号 {}\n客户端 {}\n签发公钥 {}\n申请还剩 {} 秒",c.ticket,c.code(&s.origin),c.audience(),c.target.environment,g.model,g.max_tokens,c.owner,c.device,c.target.issuer,seconds.get())
                }
                if let Some(f)=&r.finance {
                    let a=&f.summary;
                    return format!("所有者复核 · 仅一次计费生成\n成员账号 {}\n客户端 {}\n申请 {}\n{}\n环境 {}\n模型 {}\n输出上限 {} token\n申报最高费用 USD {}.{:02}\n签发公钥 {}\n还剩 {} 秒",c.owner,c.device,c.ticket,a.audience().unwrap_or_default(),c.target.environment,a.model,a.max_tokens,a.cents/100,a.cents%100,c.target.issuer,seconds.get())
                }
                if r.cosign.is_some(){
                    return format!("所有者联签 · 仅限成员查看模型列表\n成员账号 {}\n客户端 {}\n授权编号 cg-{}\n核对码 {}\n{}\n环境 {}\n签发公钥 {}\n还剩 {} 秒",c.owner,c.device,c.ticket,c.code(&s.origin),c.target.audience(),c.target.environment,c.target.issuer,seconds.get())
                }
                let scope = if c.target.provider == "fish" {
                    "Fish Audio 公开语音模型编号"
                } else {
                    "模型列表"
                };
                format!("{scope} · 测试池\n授权编号 cg-{}\n核对码 {}\n{}\n环境 {}\n账号 {}\n客户端 {}\n签发公钥 {}\n申请还剩 {} 秒",c.ticket,c.code(&s.origin),c.target.audience(),c.target.environment,c.owner,c.device,c.target.issuer,seconds.get())
            }))
            .child(text(move||self.grant.with(|r|r.as_ref().and_then(|r|r.claim.generation.as_ref()?.details.as_ref()).map(|d|d.display()).unwrap_or_default())))
            .child(text(move||self.grant.with(|r|r.as_ref().and_then(|r|r.claim.generation.as_ref()).map(|g|format!("待发送的用户文本（仅供核对）\n{}",g.text)).unwrap_or_default())))
            .child(text(move||if finance(){"成员已确认。仅核对费用摘要，未查看正文。实际账单可能更高。签名后可立即扣额并提交，退出会话只能阻止尚未领取的申请。"}else if member(){"签名后将账号、设备、编号、服务目标、模型、输出上限和申报最高费用共享给下方所有者，最长 60 秒内可领取。不共享正文、标题或预计费用。"}else if cosign(){"联签后还需成员本人批准，最长可重复读取 60 秒，可能产生用量。退出本次会话可停止后续访问。"}else if paid(){"批准后 60 秒内可提交一次，服务商可能计费。输出上限不等于费用上限。请核对全文与目标。"}else{"仅签发一次。领取后可重复读取，批准起最长 60 秒，可能产生用量。无生成或 Mac 管理权限。"}))
            .child(text(move||self.grant.with(|r|r.as_ref().and_then(|r|r.reviewer.as_ref()).map(|id|format!("指定所有者账号 {id}")).unwrap_or_default())))
            .child(self.declaration_choice(epoch))
            .child(choose(false)).child(choose(true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::B64;
    use devkey_cloud::grants::Target;
    use nsh_core::platform::{HttpBody, HttpCache};
    use nsh_testing::{Headless, StubNetwork, StubResponse};
    use std::sync::Arc;
    const SITE: &str = "https://accounts.example.org";
    fn session() -> Session {
        Session {
            origin: SITE.into(),
            id: enclave::enrollment_id(SITE).unwrap(),
            secret: Zeroizing::new(URL_SAFE_NO_PAD.encode(
                if std::env::var_os("DEVKEY_TEST_FINANCE_OWNER").is_some() {
                    [3; 32]
                } else {
                    [2; 32]
                },
            )),
            expires: now() + 600,
        }
    }
    fn claim() -> Claim {
        let signing = devkey_cloud::grants::key(&URL_SAFE_NO_PAD.encode([20; 32])).unwrap();
        Claim {
            owner: session().id,
            device: URL_SAFE_NO_PAD.encode([4; 32]),
            ticket: URL_SAFE_NO_PAD.encode([7; 32]),
            issued: now() - 2,
            generation: None,
            target: Target {
                provider: "openai".into(),
                gateway: "catalog.example.org".into(),
                environment: "demo".into(),
                issuer: URL_SAFE_NO_PAD.encode(signing.verifying_key().as_bytes()),
            },
        }
    }
    #[component]
    fn GrantScreen() -> impl IntoElement {
        let panel = Panel::new();
        panel.current.set(Some(Rc::new(session())));
        crate::scan::Scan::listen(
            signal(crate::Book::default()),
            signal(String::new()),
            || false,
            || false,
            move |link| panel.receive_link(link),
        );
        panel.view()
    }
    fn start(c: &Claim, ack: &str, ticket: &str) -> (Headless, Arc<StubNetwork>) {
        start_reply(c, ack, ticket, "withdrawn", ticket)
    }
    fn start_reply(
        c: &Claim,
        ack: &str,
        ticket: &str,
        state: &str,
        reply_ticket: &str,
    ) -> (Headless, Arc<StubNetwork>) {
        let (mut app, network) = ready(c, ack, ticket, state, reply_ticket);
        app.press(if c.generation.is_some() {
            "查看计费生成申请"
        } else {
            "查看云端模型申请"
        })
        .unwrap();
        (app, network)
    }
    fn ready(
        c: &Claim,
        ack: &str,
        ticket: &str,
        state: &str,
        reply_ticket: &str,
    ) -> (Headless, Arc<StubNetwork>) {
        open_account(routes(c, ack, ticket, state, reply_ticket))
    }
    fn routes(
        c: &Claim,
        ack: &str,
        ticket: &str,
        state: &str,
        reply_ticket: &str,
    ) -> Vec<(String, StubResponse)> {
        let mut pending = StubResponse::default();
        pending.status = 200;
        pending.body = serde_json::to_vec(c).unwrap();
        let mut result = StubResponse::default();
        result.status = 200;
        result.body = serde_json::to_vec(&Receipt {
            ticket: ticket.into(),
            state: ack.into(),
        })
        .unwrap();
        let kind = if c.generation.is_some() {
            "streams"
        } else {
            "grants"
        };
        let mut reply = StubResponse::default();
        reply.status = 200;
        reply.body = serde_json::to_vec(&Receipt {
            ticket: reply_ticket.into(),
            state: state.into(),
        })
        .unwrap();
        vec![
            (format!("POST {SITE}/v1/{kind}/next"), pending),
            (format!("POST {SITE}/v1/{kind}/decide"), result),
            (format!("POST {SITE}/v1/{kind}/status"), reply),
        ]
    }
    fn open_account(routes: Vec<(String, StubResponse)>) -> (Headless, Arc<StubNetwork>) {
        let mut cfg = nsh_engine::EngineConfig::new(
            nsh_engine::Root::of::<GrantScreen>().url_schemes([devkey_protocol::pairing::SCHEME]),
        );
        cfg.clock = nsh_core::time::Clock::manual(std::time::UNIX_EPOCH);
        let network = Arc::new(StubNetwork::new(routes).with_clock(cfg.clock.clone()));
        cfg.network = Some(network.clone());
        let mut app = Headless::start(cfg).unwrap();
        app.first_render().unwrap();
        app.pause_clock().unwrap();
        (app, network)
    }
    #[test]
    fn signed_in_account_ignores_site_links() {
        let (mut app, network) = open_account(vec![]);
        app.wait_for("刷新会话").unwrap();
        app.send_url_scheme("devkey-pair://accounts/v1/other.example.org");
        app.run_for(Duration::from_millis(60)).unwrap();
        assert!(app.shows("刷新会话") && !app.shows("仅填入账号域名"));
        assert!(network.requests().is_empty());
        app.press("退出登录").unwrap();
        app.wait_for("粘贴账号站点链接").unwrap();
        assert!(network.requests().iter().all(|r| r.url.starts_with(SITE)));
    }

    fn find(app: &mut Headless, paid: bool, ticket: &str) {
        app.press("按编号查找申请").unwrap();
        let input = if paid {
            ticket.to_owned()
        } else {
            format!("cg-{ticket}")
        };
        app.type_text("text:授权编号或计费申请编号", &input)
            .unwrap();
        app.press(if paid {
            "查找计费生成申请"
        } else {
            "查找模型列表授权"
        })
        .unwrap();
    }
    #[test]
    fn exact_lookup_rejects_swapped_claims_without_fallback_or_signing() {
        let mut c = claim();
        let other = URL_SAFE_NO_PAD.encode([33; 32]);
        for paid in [false, true] {
            if paid {
                c.generation = Some(devkey_cloud::grants::Generation {
                    details: None,
                    model: "demo-model".into(),
                    text: "private test content".into(),
                    max_tokens: 32,
                });
            }
            let (mut app, net) = ready(&c, "approved", &c.ticket, "withdrawn", &c.ticket);
            find(&mut app, paid, &other);
            app.wait_for("未找到匹配的待批申请。请核对本站、账号、类型、编号、有效期和服务版本。")
                .unwrap();
            let screen = app.screen().texts().join("");
            for hidden in [
                &c.ticket,
                &c.device,
                "private test content",
                "已核对，批准",
                "拒绝申请",
            ] {
                assert!(!screen.contains(hidden));
            }
            let req = net.requests();
            assert_eq!(req.len(), 1);
            let HttpBody::Bytes(bytes) = &req[0].body else {
                panic!()
            };
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(bytes).unwrap(),
                serde_json::json!({"ticket":other})
            );
            assert!(!req[0].url.contains(&other));
        }
    }
    #[test]
    fn lookup_is_explicit_scope_bound_and_cleared_on_background() {
        let c = claim();
        let id = format!("cg-{}", c.ticket);
        assert_eq!(lookup_ticket(&id, false), Some(c.ticket.as_str()));
        assert_eq!(lookup_ticket(&c.ticket, true), Some(c.ticket.as_str()));
        assert_eq!(lookup_ticket(&id, true), None);
        assert_eq!(lookup_ticket(&c.ticket, false), None);
        for invalid in [
            "",
            &c.code(SITE),
            &format!("{SITE}/{id}"),
            &format!("{id}x"),
            &format!("{id}?"),
        ] {
            assert_eq!(lookup_ticket(invalid, false), None);
            assert_eq!(lookup_ticket(invalid, true), None);
        }
        let (mut app, net) = ready(&c, "approved", &c.ticket, "withdrawn", &c.ticket);
        app.press("按编号查找申请").unwrap();
        app.type_text("text:授权编号或计费申请编号", &id).unwrap();
        app.press("查找计费生成申请").unwrap();
        app.wait_for("请填写计费申请的完整 43 位编号。").unwrap();
        app.set_environment("leave", |e| e.lifecycle = Lifecycle::Background)
            .unwrap();
        app.set_environment("return", |e| e.lifecycle = Lifecycle::Active)
            .unwrap();
        app.wait_for("按编号查找申请").unwrap();
        app.press("按编号查找申请").unwrap();
        app.press("查找模型列表授权").unwrap();
        app.wait_for("请填写以 cg- 开头的完整授权编号。").unwrap();
        app.press("取消查找").unwrap();
        app.wait_for("查看云端模型申请").unwrap();
        assert!(net.requests().is_empty());
    }
    mod cosign;
    mod finance;
    mod locator;
    mod pinned;
    mod recent;
    mod unclaimed;

    #[test]
    fn fish_catalog_review_binds_public_ids_to_the_singular_route() {
        let mut c = claim();
        c.target.provider = "fish".into();
        assert_eq!(c.audience(), "https://catalog.example.org/fish/model");
        for approve in [false, true] {
            let decision = review_and_sign(c.clone(), approve);
            assert_eq!(decision.claim.generation, None);
            assert_eq!(decision.approve, approve);
        }
    }

    fn review_and_sign(c: Claim, approve: bool) -> Decision {
        review_with_pin(c, approve, None)
    }

    fn review_with_pin(c: Claim, approve: bool, expected: Option<&str>) -> Decision {
        review_source(c, approve, expected, None)
    }

    fn review_source(
        c: Claim,
        approve: bool,
        expected: Option<&str>,
        url: Option<&str>,
    ) -> Decision {
        let (mut app, net) = ready(
            &c,
            if approve { "approved" } else { "denied" },
            &c.ticket,
            "withdrawn",
            &c.ticket,
        );
        if let Some(url) = url {
            app.send_url_scheme(url);
            let lookup = if c.generation.is_some() {
                "核对链接并查找计费申请"
            } else {
                "核对链接并查找"
            };
            app.wait_for(lookup).unwrap();
            assert!(net.requests().is_empty());
            app.press(lookup).unwrap();
            app.wait_for("申请与链接一致 · 请另行核对来源和核对码")
                .unwrap();
        } else if let Some(expected) = expected {
            pinned::fill_pinned(&mut app, &c.ticket, expected);
            app.press("核对指纹并查找").unwrap();
        } else {
            find(&mut app, c.generation.is_some(), &c.ticket);
        }
        let paid = c.generation.is_some();
        let first = if paid {
            "已核对，批准一次计费生成"
        } else {
            "已核对，批准读取"
        };
        let confirm = if paid {
            "确认签名并允许计费"
        } else {
            "确认签名批准"
        };
        app.wait_for(first).unwrap();
        assert_eq!(
            app.shows("客户端指纹匹配 · 仍需核对本次申请与目标"),
            expected.is_some()
        );
        let displayed = app.screen().texts().join("\n");
        if c.target.provider == "fish" {
            assert!(displayed.contains("Fish Audio 公开语音模型编号 · 测试池"));
            assert!(displayed.contains("无生成或 Mac 管理权限"));
            assert!(!app.shows("已核对，批准一次计费生成"));
        }
        for field in [
            c.code(SITE),
            c.ticket.clone(),
            c.device.clone(),
            c.owner.clone(),
            c.audience(),
            c.target.issuer.clone(),
        ] {
            assert!(displayed.contains(&field));
        }
        if let Some(g) = &c.generation {
            assert!(
                displayed.contains(&g.text)
                    && displayed.contains(&g.model)
                    && displayed.contains(&format!("{} token", g.max_tokens))
            );
            if let Some(details) = &g.details {
                assert!(displayed.contains(&details.display()));
            }
            if c.target.provider == "ark" {
                assert!(displayed.contains("火山方舟 · 北京区域"));
            }
            assert!(!app.shows("已核对，批准读取"));
        }
        app.press(first).unwrap();
        app.wait_for(confirm).unwrap();
        if !approve {
            app.press("拒绝申请").unwrap();
            app.wait_for("确认签名拒绝").unwrap();
        }
        assert_eq!(net.requests().len(), 1);
        app.press(if approve {
            confirm
        } else {
            "确认签名拒绝"
        })
        .unwrap();
        app.wait_for(if paid && approve {
            "已批准一次计费生成，请在发起端核对结果。"
        } else if paid {
            "已拒绝计费生成。"
        } else if approve {
            "已批准模型列表读取，领取和使用结果请在发起端核对。"
        } else {
            "已拒绝此模型申请。"
        })
        .unwrap();
        let req = net.requests();
        assert_eq!(req.len(), 2);
        assert_eq!(app.shows("查询领取状态"), approve);
        assert!(
            req.iter()
                .all(|r| !r.follow_redirects && r.cache == HttpCache::NoStore)
        );
        let HttpBody::Bytes(body) = &req[0].body else {
            panic!()
        };
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(body).unwrap(),
            serde_json::json!({"ticket":c.ticket})
        );
        let HttpBody::Bytes(bytes) = &req[1].body else {
            panic!("missing decision")
        };
        let d: Decision = serde_json::from_slice(bytes).unwrap();
        assert_eq!(d.claim, c);
        assert_eq!(d.approve, approve);
        let key = p256::ecdsa::SigningKey::from_slice(&[8; 32]).unwrap();
        let public = B64.encode(key.verifying_key().to_encoded_point(false).as_bytes());
        let label = session_id(SITE, &session_hash(SITE, &session().secret).unwrap()).unwrap();
        assert!(d.valid(SITE, &public, &label, now()));
        d
    }

    // Only the non-iOS unit test backend signs with this public fixture.
    // The test runner passes the actual local D1 inbox and checks the
    // resulting decision with the issuer Worker after the stub UI closes.
    #[cfg(not(target_os = "ios"))]
    #[test]
    #[ignore = "requires the isolated grant client and Worker harness"]
    fn catalog_worker_decision() {
        let c: Claim =
            serde_json::from_str(&std::env::var("DEVKEY_TEST_CATALOG_INBOX").unwrap()).unwrap();
        assert_eq!(c.owner, session().id);
        assert_eq!(c.target.gateway, "catalog.example.org");
        assert_eq!(c.target.environment, "demo");
        let approve = match std::env::var("DEVKEY_TEST_CATALOG_DECISION")
            .unwrap()
            .as_str()
        {
            "approve" => true,
            "deny" => false,
            _ => panic!("unknown test case"),
        };
        let d = if c.generation.is_none() {
            let expected = std::env::var("DEVKEY_TEST_CATALOG_PIN").unwrap();
            if let Ok(url) = std::env::var("DEVKEY_TEST_CATALOG_LINK") {
                assert_eq!(
                    expected,
                    client_fingerprint(&c.target.resource(SITE), &c.owner, &c.device).unwrap()
                );
                review_source(c, approve, None, Some(&url))
            } else {
                review_with_pin(c, approve, Some(&expected))
            }
        } else if let Ok(url) = std::env::var("DEVKEY_TEST_GENERATION_LINK") {
            review_source(c, approve, None, Some(&url))
        } else {
            review_and_sign(c, approve)
        };
        println!(
            "TEST_CATALOG_DECISION={}",
            serde_json::to_string(&d).unwrap()
        );
    }

    #[test]
    fn catalog_review_signs_exact_site_session_and_confirmation() {
        for approve in [false, true] {
            let mut d = review_and_sign(claim(), approve);
            let key = p256::ecdsa::SigningKey::from_slice(&[8; 32]).unwrap();
            let public = B64.encode(key.verifying_key().to_encoded_point(false).as_bytes());
            let label = session_id(SITE, &session_hash(SITE, &session().secret).unwrap()).unwrap();
            d.approve = !approve;
            assert!(!d.valid(SITE, &public, &label, now()));
        }
    }
    #[test]
    fn catalog_review_drops_wrong_owner_background_expiry_and_swapped_ack() {
        let mut wrong = claim();
        wrong.owner = URL_SAFE_NO_PAD.encode([13; 32]);
        let (mut app, net) = start(&wrong, "approved", &wrong.ticket);
        app.wait_for("没有可查看的申请，请检查登录、站点和客户端登记。")
            .unwrap();
        assert!(!app.shows("已核对，批准读取"));
        assert_eq!(net.requests().len(), 1);
        for action in ["background", "expiry", "swapped"] {
            let c = claim();
            let (mut app, net) = start(&c, "approved", &URL_SAFE_NO_PAD.encode([6; 32]));
            app.wait_for("已核对，批准读取").unwrap();
            app.press("已核对，批准读取").unwrap();
            app.wait_for("确认签名批准").unwrap();
            match action {
                "background" => {
                    app.set_environment("leave", |env| env.lifecycle = Lifecycle::Background)
                        .unwrap();
                    app.set_environment("return", |env| env.lifecycle = Lifecycle::Active)
                        .unwrap();
                    app.wait_for("已关闭模型申请，请重新查询。").unwrap();
                }
                "expiry" => {
                    app.fast_forward(Duration::from_secs(REVIEW + 1)).unwrap();
                    app.wait_for("申请已过期，请重新查询。").unwrap();
                }
                _ => {
                    app.press("确认签名批准").unwrap();
                    app.wait_for("未确认决定。请在发起端核查，不会自动重试。")
                        .unwrap();
                }
            }
            assert!(!app.shows("确认签名批准"));
            assert_eq!(
                net.requests().len(),
                if action == "swapped" { 2 } else { 1 }
            );
        }
    }

    #[test]
    fn uncertain_catalog_decision_checks_only_the_original_ticket_without_resigning() {
        let c = claim();
        let bad = URL_SAFE_NO_PAD.encode([31; 32]);
        let (mut app, net) = start_reply(&c, "approved", &bad, "approved", &c.ticket);
        for label in ["已核对，批准读取", "确认签名批准"] {
            app.wait_for(label).unwrap();
            app.press(label).unwrap();
        }
        app.wait_for("未确认决定。请在发起端核查，不会自动重试。")
            .unwrap();
        app.press("撤回本次批准").unwrap();
        app.wait_for("确认撤回这笔批准").unwrap();
        app.press("查询领取状态").unwrap();
        app.wait_for("查询时尚未领取，状态可能随时变化。").unwrap();
        assert!(!app.shows("确认撤回这笔批准"));
        app.press("撤回本次批准").unwrap();
        app.wait_for("确认撤回这笔批准").unwrap();
        let req = net.requests();
        assert_eq!(req.len(), 3);
        assert!(!req[2].follow_redirects && req[2].cache == HttpCache::NoStore);
        let HttpBody::Bytes(body) = &req[2].body else {
            panic!()
        };
        let q: ReviewStatus = serde_json::from_slice(body).unwrap();
        assert_eq!(q.ticket, c.ticket);
        assert!(!q.withdraw);
    }

    fn interact(c: &Claim, state: &str, expected: &str) -> Option<ReviewStatus> {
        let bad = URL_SAFE_NO_PAD.encode([31; 32]);
        let (mut app, net) = start_reply(
            c,
            "approved",
            &c.ticket,
            state,
            if state == "swapped" { &bad } else { &c.ticket },
        );
        for label in if c.generation.is_some() {
            ["已核对，批准一次计费生成", "确认签名并允许计费"]
        } else {
            ["已核对，批准读取", "确认签名批准"]
        } {
            app.wait_for(label).unwrap();
            app.press(label).unwrap();
        }
        app.wait_for("查询领取状态").unwrap();
        let screen = app.screen().texts().join("");
        assert!(screen.contains(&c.code(SITE)));
        if let Some(g) = &c.generation {
            assert!(!screen.contains(&g.text));
        } else {
            assert!(screen.contains(&format!("cg-{}", c.ticket)));
        }
        if state == "approved" {
            app.press("查询领取状态").unwrap()
        } else {
            app.press("撤回本次批准").unwrap();
            app.wait_for("确认撤回这笔批准").unwrap();
            assert_eq!(net.requests().len(), 2);
            if state == "background" {
                app.set_environment("leave", |e| e.lifecycle = Lifecycle::Background)
                    .unwrap();
                app.set_environment("return", |e| e.lifecycle = Lifecycle::Active)
                    .unwrap();
                app.wait_for(expected).unwrap();
                assert!(!app.shows("确认撤回这笔批准"));
                assert_eq!(net.requests().len(), 2);
                return None;
            }
            app.press("确认撤回这笔批准").unwrap();
        }
        app.wait_for(expected).unwrap();
        let req = net.requests();
        assert_eq!(req.len(), 3);
        let HttpBody::Bytes(body) = &req[2].body else {
            panic!()
        };
        let q: ReviewStatus = serde_json::from_slice(body).unwrap();
        assert_eq!(q.ticket, c.ticket);
        assert_eq!(q.device, c.device);
        assert_eq!(q.issued, c.issued);
        assert_eq!(q.withdraw, state != "approved");
        assert_eq!(
            app.shows("查询领取状态"),
            matches!(state, "approved" | "swapped")
                || (state == "spent" && c.generation.is_none())
                || (state == "collected" && c.generation.is_some())
        );
        Some(q)
    }
    #[test]
    fn catalog_receipt_is_bound_to_the_visible_request_and_scope() {
        let c = claim();
        for (state, note) in [
            ("approved", "查询时尚未领取，状态可能随时变化。"),
            ("withdrawn", "已撤回本次批准，客户端无法再领取。"),
            (
                "collected",
                "模型列表授权已被领取，无法撤回。令牌从批准起最多有效 60 秒。",
            ),
            ("inactive", "批准已失效，无法再领取。"),
            ("denied", "这笔申请已被拒绝或撤回。"),
            ("spent", "未确认申请状态，请重新查询。"),
            ("swapped", "未确认申请状态，请重新查询。"),
            ("background", "已关闭本机回执，未改变云端批准状态。"),
        ] {
            interact(&c, state, note);
        }
    }
    #[test]
    fn paid_status_clears_prompt_and_never_confirms_a_spent_or_swapped_ticket() {
        let mut c = claim();
        c.generation = Some(devkey_cloud::grants::Generation {
            details: None,
            model: "demo-model".into(),
            text: "只回复 OK".into(),
            max_tokens: 32,
        });
        for (state, note) in [
            ("approved", "查询时尚未领取，状态可能随时变化。"),
            ("collected", "未确认申请状态，请重新查询。"),
            ("spent", "批准已被领取，无法撤回。请核对服务商账单。"),
            ("withdrawn", "已撤回本次批准，客户端无法再领取。"),
            ("background", "已关闭本机回执，未改变云端批准状态。"),
            ("swapped", "未确认申请状态，请重新查询。"),
        ] {
            interact(&c, state, note);
        }
    }
    #[cfg(not(target_os = "ios"))]
    #[test]
    #[ignore = "requires approval Worker fixture"]
    fn withdrawal_with_worker() {
        let c: Claim =
            serde_json::from_str(&std::env::var("DEVKEY_TEST_CATALOG_INBOX").unwrap()).unwrap();
        let q = interact(&c, "withdrawn", "已撤回本次批准，客户端无法再领取。").unwrap();
        println!("TEST_WITHDRAW={}", serde_json::to_string(&q).unwrap());
    }
    #[test]
    fn ark_paid_review_binds_beijing_route_and_requires_paid_inbox() {
        let mut c = claim();
        c.target.provider = "ark".into();
        assert_eq!(
            c.audience(),
            "https://catalog.example.org/ark/api/v3/models"
        );
        c.generation = Some(devkey_cloud::grants::Generation {
            details: None,
            model: "ep-202601-test".into(),
            text: "只回复 OK".into(),
            max_tokens: 32,
        });
        assert_eq!(
            c.audience(),
            "https://catalog.example.org/ark/api/v3/chat/completions"
        );
        assert!(
            Review::load(
                &session(),
                &serde_json::to_string(&c).unwrap(),
                now(),
                false
            )
            .is_err()
        );
        for approve in [true, false] {
            review_and_sign(c.clone(), approve);
        }
    }

    #[test]
    fn paid_review_signs_the_displayed_declaration() {
        let mut c = claim();
        c.generation = Some(serde_json::from_value(serde_json::json!({
            "model":"demo-model","text":"请回复 OK","max_tokens":32,
            "details":{"title":"验收支付流程","spend":{"limitUsd":1.50,"estimateUsd":0.11,"services":["openai"]}}
        })).unwrap());
        for approve in [true, false] {
            let d = review_and_sign(c.clone(), approve);
            assert_eq!(d.claim, c);
        }
        let mut invalid = serde_json::to_value(&c).unwrap();
        for details in [
            serde_json::Value::Null,
            serde_json::json!(["task", null]),
            serde_json::json!({"spend":[1,0,[]]}),
            serde_json::json!({"title":"task","spend":null}),
        ] {
            invalid["generation"]["details"] = details;
            assert!(Review::load(&session(), &invalid.to_string(), now(), true).is_err());
        }
    }

    #[test]
    fn paid_review_requires_matching_inbox_and_visible_terms() {
        let mut c = claim();
        let s = session();
        assert!(Review::load(&s, &serde_json::to_string(&c).unwrap(), now(), true).is_err());
        c.generation = Some(devkey_cloud::grants::Generation {
            details: None,
            model: "demo-model".into(),
            text: "只回复 OK".into(),
            max_tokens: 32,
        });
        assert!(Review::load(&s, &serde_json::to_string(&c).unwrap(), now(), false).is_err());
        for approve in [true, false] {
            let d = review_and_sign(c.clone(), approve);
            assert!(s.grant_request(false, Some(&d), None).is_err());
        }
    }
}
