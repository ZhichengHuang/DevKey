//! Only opt-in catalog sites support invitations. No grant, session or
//! paid access is issued here. D1 executes both statements in a transaction.
use super::*;
use crate::grants::enrollment::{Action, Confirmation, Proof};

pub(super) async fn handle(env: &Env, body: &[u8], site: &str, resource: &str) -> Result<Response> {
    let Ok(p) = serde_json::from_slice::<Proof>(body) else {
        return denied();
    };
    if body.first() != Some(&b'{') || !p.valid(site, resource, catalog::timestamp()) {
        return denied();
    }
    let db = env.d1("DB")?;
    let args = [
        p.owner.as_str().into(),
        p.device.as_str().into(),
        p.public_key.as_str().into(),
        (p.issued as f64).into(),
    ];
    let state = match p.action {
        Action::Check => {
            let found = db
                .prepare(
                    "SELECT d.device FROM devices d JOIN accounts a ON a.id=d.owner
                 WHERE d.owner=?1 AND d.device=?2 AND d.public_key=?3 AND d.revoked=0
                 AND a.disabled=0 AND a.public_key<>?3 AND unixepoch() BETWEEN ?4 AND ?4+30",
                )
                .bind(&args)?
                .first::<String>(Some("device"))
                .await?;
            if found.as_ref() != Some(&p.device) {
                return denied();
            }
            "active"
        }
        Action::Join => {
            // A fresh server-only tag binds insertion to this exact redemption.
            // Even replaying a signed request after device removal cannot
            // repeat an old insertion. A failed INSERT rolls the UPDATE back.
            let mut bytes = [0u8; 32];
            if getrandom::getrandom(&mut bytes).is_err() {
                return denied();
            }
            let tag = URL_SAFE_NO_PAD.encode(bytes);
            let mut args = args.to_vec();
            args.extend([
                p.invite.as_str().into(),
                resource.into(),
                tag.as_str().into(),
            ]);
            let take = db
                .prepare(
                    "UPDATE catalog_invites SET state='used',device=?2,redemption=?7
                 WHERE owner=?1 AND invite=?5 AND resource=?6 AND state='pending'
                 AND issued<=unixepoch() AND expires>unixepoch() AND expires=issued+600
                 AND unixepoch() BETWEEN ?4 AND ?4+30
                 AND EXISTS(SELECT 1 FROM accounts WHERE id=?1 AND disabled=0 AND public_key<>?3)
                 AND NOT EXISTS(SELECT 1 FROM devices WHERE owner=?1 AND device=?2)",
                )
                .bind(&args)?;
            let add = db
                .prepare(
                    "INSERT INTO devices(owner,device,public_key)
                 SELECT owner,device,?3 FROM catalog_invites
                 WHERE invite=?1 AND redemption=?2 AND state='used' RETURNING device",
                )
                .bind(&[
                    p.invite.as_str().into(),
                    tag.as_str().into(),
                    p.public_key.as_str().into(),
                ])?;
            #[derive(Deserialize)]
            struct Added {
                device: String,
            }
            let rows = db.batch(vec![take, add]).await?;
            let Some(result) = rows.get(1) else {
                return denied();
            };
            let rows = result.results::<Added>()?;
            if rows.len() != 1 || rows[0].device != p.device {
                return denied();
            }
            "joined"
        }
    };
    Response::from_json(&Confirmation {
        device: p.device,
        nonce: p.nonce,
        state: state.into(),
    })
}
