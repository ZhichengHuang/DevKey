//! Live control for a single private reviewed gateway. No request can
//! initialize the policy or switch its authority. Use primary D1 reads.
use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};

pub(super) fn live(env: &Env) -> std::result::Result<bool, u16> {
    let mode = js_sys::Reflect::get(env, &"REVIEW_REVOCATION".into()).map_err(|_| 503u16)?;
    if mode.is_undefined() {
        return Ok(false);
    }
    if mode.as_string().as_deref() != Some("d1-live")
        || js_sys::Reflect::has(env, &"REVOCATIONS".into()).map_err(|_| 503u16)?
    {
        return Err(503);
    }
    Ok(true)
}

#[derive(serde::Deserialize)]
struct Signed {
    gid: String,
    aud: String,
    p: [String; 1],
    iat: u64,
    exp: u64,
}

pub(super) struct Control {
    db: D1Database,
    ticket: String,
    issued: u64,
    expires: u64,
    issuer: String,
    model: String,
    version: String,
}

// Reuse the exact same predicate for reads and the atomic spend. A pause
// invalidates in-flight leases, even if the operator later resumes.
const ACTIVE: &str = " FROM review_control WHERE id=1 AND enabled=1
 AND audience=?3 AND environment=?4 AND issuer=?5 AND model=?6
 AND (?7='' OR version=?7) AND resume_after=0 AND since>0
 AND since<=?8 AND ?8<=unixepoch() AND ?2>unixepoch() AND ?2<=?8+60
 AND NOT EXISTS (SELECT 1 FROM review_blocks WHERE ticket=?1)";

impl Control {
    pub(super) async fn open(
        env: &Env,
        route: &Route,
        model: &str,
        token: &str,
        now: u64,
    ) -> std::result::Result<Self, u16> {
        // First authenticate the immutable ticket, scope and deadline.
        // No lease exists until the separate live check below succeeds.
        let mut verified = None;
        let pool = route
            .gateway
            .authorize_live(
                token,
                &route.environment,
                route.provider.name(),
                now,
                |gid| {
                    let raw = B64.decode(token.split('.').nth(1)?).ok()?;
                    let s: Signed = serde_json::from_slice(&raw).ok()?;
                    let (ticket, digest) = gid.strip_prefix("rg-")?.split_once('.')?;
                    if s.gid != gid
                        || s.p[0] != route.provider.name()
                        || s.aud != route.path
                        || [ticket, digest]
                            .iter()
                            .any(|v| v.len() != 43 || B64.decode(v).is_err())
                    {
                        return Some(false);
                    }
                    verified = Some((ticket.to_string(), s.iat, s.exp));
                    Some(true)
                },
            )
            .map_err(|_| 403u16)?;
        if pool != route.expected {
            return Err(403);
        }
        let (ticket, issued, expires) = verified.ok_or(403u16)?;
        let mut control = Self {
            db: env.d1("REVIEW_SPENT").map_err(|_| 503u16)?,
            issuer: env
                .var("REVIEW_ISSUER_ED25519")
                .map_err(|_| 503u16)?
                .to_string(),
            model: model.into(),
            ticket,
            issued,
            expires,
            version: String::new(),
        };
        control.version = control.query(route, false).await?;
        Ok(control)
    }

    pub(super) async fn query(
        &self,
        route: &Route,
        spend: bool,
    ) -> std::result::Result<String, u16> {
        let (sql, field) = if spend {
            (
                format!(
                    "INSERT INTO review_spent(ticket,expires) SELECT ?1,?2{ACTIVE}
             ON CONFLICT(ticket) DO NOTHING RETURNING ticket"
                ),
                "ticket",
            )
        } else {
            (format!("SELECT version{ACTIVE}"), "version")
        };
        let value = self
            .db
            .prepare(&sql)
            .bind(&[
                self.ticket.as_str().into(),
                (self.expires as f64).into(),
                route.path.as_str().into(),
                route.environment.as_str().into(),
                self.issuer.as_str().into(),
                self.model.as_str().into(),
                self.version.as_str().into(),
                (self.issued as f64).into(),
            ])
            .map_err(|_| 503u16)?
            .first::<String>(Some(field))
            .await
            .map_err(|_| 503u16)?
            .ok_or(403u16)?;
        if spend && value != self.ticket
            || !spend
                && (value.len() != 32
                    || !value.bytes().all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f')))
        {
            return Err(503);
        }
        Ok(value)
    }
}
