//! Owner-initiated exact lookup. No queue, link fallback, member signature
//! or access to the member's grant receipt.
use super::*;
use devkey_cloud::grants::finance;
use devkey_cloud::grants::team::cosign::{Lookup, Offer, Vote};

fn request(session: &Session, paid: bool, path: &str, body: Vec<u8>) -> HttpRequest {
    let scope = if paid { "streams" } else { "grants" };
    HttpRequest::post(format!("{}/v1/{scope}/{path}", session.origin), body).header(
        "Authorization",
        format!("Bearer {}", session.secret.as_str()),
    )
}

fn check(s: &Session, offer: &Offer) -> Result<()> {
    let hash = session_hash(&s.origin, &s.secret).context("session")?;
    let label = session_id(&s.origin, &hash).context("session")?;
    ensure!(
        s.expires > now() && offer.valid(&s.origin, &s.id, &label, now()),
        "wrong reviewer"
    );
    Ok(())
}

pub(super) async fn lookup(s: &Session, ticket: &str, pin: &str) -> Result<Review> {
    let query = Lookup {
        cosign_ticket: ticket.to_owned(),
    };
    let (status, body) = send(request(s, false, "next", serde_json::to_vec(&query)?)).await?;
    ensure!(status == 200, "unavailable");
    let shape: serde_json::Value = serde_json::from_str(&body)?;
    ensure!(
        shape["claim"]["target"].is_object() && shape["claim"].get("generation").is_none(),
        "wrong scope"
    );
    let offer: Offer = serde_json::from_str(&body)?;
    check(s, &offer)?;
    ensure!(offer.claim.ticket == ticket, "wrong ticket");
    let review = Review {
        claim: offer.claim.clone(),
        cosign: Some(offer),
        finance: None,
        handoff: None,
        reviewer: None,
        expected_client: Some(pin.to_owned()),
        link: None,
        seen: now(),
        opened: nsh_core::time::now(),
    };
    ensure!(review.client_matches(&s.origin), "wrong client");
    Ok(review)
}

fn sign(s: &Session, r: Review, endorse: bool) -> Result<Vote> {
    ensure!(
        r.finance.is_none() && r.handoff.is_none() && r.reviewer.is_none(),
        "wrong review"
    );
    let offer = r.cosign.as_ref().context("not a cosign review")?;
    check(s, offer)?;
    ensure!(
        offer.claim == r.claim
            && r.expected_client.is_some()
            && r.client_matches(&s.origin)
            && r.link.is_none()
            && r.remaining(now()) > 0,
        "invalid cosign review"
    );
    let mut vote = Vote {
        offer: offer.clone(),
        endorse,
        signature: String::new(),
    };
    enclave::account_cosign(&s.origin, &mut vote)?;
    check(s, &vote.offer)?;
    ensure!(r.remaining(now()) > 0, "expired");
    Ok(vote)
}

fn check_finance(s: &Session, f: &finance::Offer) -> Result<()> {
    let hash = session_hash(&s.origin, &s.secret).context("session")?;
    let label = session_id(&s.origin, &hash).context("session")?;
    ensure!(
        s.expires > now() && f.valid(&s.origin, &s.id, &label, now()),
        "wrong finance session"
    );
    Ok(())
}

pub(super) async fn finance_lookup(
    s: &Session,
    ticket: &str,
    pin: &str,
    handoff: Option<&FinanceLink>,
) -> Result<Review> {
    ensure!(
        handoff.is_none_or(|l| l.ticket() == ticket && l.for_client(&s.origin, &s.id, pin, now())),
        "wrong finance locator"
    );
    let lookup = finance::Lookup {
        finance_ticket: ticket.into(),
    };
    let (status, body) = send(request(s, true, "next", serde_json::to_vec(&lookup)?)).await?;
    ensure!(status == 200, "finance unavailable");
    let shape: serde_json::Value = serde_json::from_str(&body)?;
    let c = &shape["summary"]["claim"];
    ensure!(
        c["target"].is_object() && c.get("generation").is_none(),
        "wrong scope"
    );
    let offer: finance::Offer = serde_json::from_str(&body)?;
    check_finance(s, &offer)?;
    ensure!(
        offer.summary.claim.ticket == ticket
            && handoff.is_none_or(|l| l.matches(&s.origin, &offer, now())),
        "wrong ticket"
    );
    let r = Review {
        claim: offer.summary.claim.clone(),
        finance: Some(offer),
        handoff: handoff.cloned(),
        reviewer: None,
        cosign: None,
        expected_client: Some(pin.into()),
        link: None,
        seen: now(),
        opened: nsh_core::time::now(),
    };
    ensure!(r.client_matches(&s.origin), "wrong client");
    Ok(r)
}

fn signed_body(s: &Session, r: Review, endorse: bool) -> Result<Vec<u8>> {
    let Some(offer) = r.finance.as_ref() else {
        return Ok(serde_json::to_vec(&sign(s, r, endorse)?)?);
    };
    check_finance(s, offer)?;
    ensure!(
        r.claim == offer.summary.claim
            && r.handoff
                .as_ref()
                .is_none_or(|l| l.matches(&s.origin, offer, now()))
            && r.reviewer.is_none()
            && r.cosign.is_none()
            && r.expected_client.is_some()
            && r.client_matches(&s.origin)
            && r.link.is_none()
            && r.remaining(now()) > 0,
        "invalid fee approval"
    );
    let mut vote = finance::Vote {
        offer: offer.clone(),
        endorse,
        signature: String::new(),
    };
    enclave::account_finance(&s.origin, &mut vote)?;
    check_finance(s, &vote.offer)?;
    ensure!(r.remaining(now()) > 0, "expired");
    Ok(serde_json::to_vec(&vote)?)
}

impl Panel {
    pub(super) fn cosign(self, s: Rc<Session>, r: Review, endorse: bool, epoch: u64) {
        let current = move || self.epoch.get() == epoch && lifecycle() == Lifecycle::Active;
        let paid = r.finance.is_some();
        let ticket = r.claim.ticket.clone();
        let Ok(body) = signed_body(&s, r, endorse) else {
            self.info.set("未签名或已过期，请重新核对成员申请。".into());
            return;
        };
        let active = || {
            current()
                && self
                    .current
                    .with(|v| v.as_ref().is_some_and(|session| Rc::ptr_eq(session, &s)))
        };
        if !active() {
            return;
        }
        self.busy.set(true);
        self.info.set("正在提交所有者决定…".into());
        self.launch(async move {
            let result = async {
                ensure!(
                    current()
                        && s.expires > now()
                        && self
                            .current
                            .with(|v| v.as_ref().is_some_and(|session| Rc::ptr_eq(session, &s))),
                    "closed"
                );
                let (status, body) = send(request(&s, paid, "decide", body)).await?;
                ensure!(
                    status == 200 && body.trim_start().starts_with('{'),
                    "unconfirmed"
                );
                let receipt: Receipt = serde_json::from_str(&body)?;
                ensure!(
                    receipt.ticket == ticket
                        && receipt.state
                            == if !endorse {
                                "denied"
                            } else if paid {
                                "released"
                            } else {
                                "endorsed"
                            },
                    "wrong receipt"
                );
                Ok::<_, anyhow::Error>(())
            }
            .await;
            self.busy.set(false);
            if current() {
                self.info.set(
                    match (result.is_ok(), endorse) {
                        (true, true) if paid => {
                            "已批准本次费用。请成员核对领取结果，未延长领取期限。"
                        }
                        (true, false) if paid => "已拒绝本次计费生成。",
                        (true, true) => "已联签，仍需成员本人批准。退出本次会话会使联签失效。",
                        (true, false) => "已拒绝成员的模型列表申请。",
                        _ => "未确认联签结果。请与成员核实，不会自动重试。",
                    }
                    .into(),
                );
            }
        });
    }
}
