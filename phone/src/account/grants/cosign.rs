//! Owner-initiated exact lookup. No queue, link fallback, member signature
//! or access to the member's grant receipt.
use super::*;
use devkey_cloud::grants::team::cosign::{Lookup, Offer, Vote};

fn request(session: &Session, path: &str, body: Vec<u8>) -> HttpRequest {
    HttpRequest::post(format!("{}/v1/grants/{path}", session.origin), body).header(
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
    let (status, body) = send(request(s, "next", serde_json::to_vec(&query)?)).await?;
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
        expected_client: Some(pin.to_owned()),
        link: None,
        seen: now(),
        opened: nsh_core::time::now(),
    };
    ensure!(review.client_matches(&s.origin), "wrong client");
    Ok(review)
}

fn sign(s: &Session, r: Review, endorse: bool) -> Result<Vote> {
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

impl Panel {
    pub(super) fn cosign(self, s: Rc<Session>, r: Review, endorse: bool, epoch: u64) {
        let current = move || self.epoch.get() == epoch && lifecycle() == Lifecycle::Active;
        let Ok(vote) = sign(&s, r, endorse) else {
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
                let (status, body) =
                    send(request(&s, "decide", serde_json::to_vec(&vote)?)).await?;
                ensure!(
                    status == 200 && body.trim_start().starts_with('{'),
                    "unconfirmed"
                );
                let receipt: Receipt = serde_json::from_str(&body)?;
                ensure!(
                    receipt.ticket == vote.offer.claim.ticket
                        && receipt.state == if endorse { "endorsed" } else { "denied" },
                    "wrong receipt"
                );
                Ok::<_, anyhow::Error>(())
            }
            .await;
            self.busy.set(false);
            if current() {
                self.info.set(
                    match (result.is_ok(), endorse) {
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
