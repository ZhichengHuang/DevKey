//! Optional JWT bearer exchange for an already enrolled test client.
//! D1 keeps only one-way identifiers. A token is not a phone decision.
use super::*;
use crate::grants::{self, workload};
use zeroize::Zeroizing;

pub(super) const METADATA: &str = "/.well-known/oauth-authorization-server";
pub(super) const RESOURCE: &str = "/.well-known/oauth-protected-resource/v1/grants/request";

pub(super) fn metadata(req: &Request, site: &str, path: &str) -> Result<Response> {
    if req.method() != Method::Get
        || req.url()?.as_str() != format!("{site}{path}")
        || req.headers().has("authorization")?
        || req.headers().has("cookie")?
    {
        return Response::error("Not found", 404);
    }
    if path == RESOURCE {
        return Response::from_json(&serde_json::json!({
            "resource":format!("{site}/v1/grants/request"),
            "authorization_servers":[site],"bearer_methods_supported":["header"]
        }));
    }
    Response::from_json(&serde_json::json!({
        "issuer":site,"token_endpoint":format!("{site}/oauth/token"),
        "grant_types_supported":[workload::JWT_BEARER],
        "authorization_grant_profiles_supported":["urn:ietf:params:oauth:grant-profile:wag"],
        "token_endpoint_auth_methods_supported":["none"],"response_types_supported":[]
    }))
}
fn error(code: &str) -> Result<Response> {
    Ok(Response::from_json(&serde_json::json!({"error":code}))?.with_status(400))
}

pub(super) async fn issue(
    db: &D1Database,
    site: &str,
    target: &grants::Target,
    policy: &str,
    body: &[u8],
) -> Result<Response> {
    let mut assertion = None;
    let mut resource = false;
    let mut grant = false;
    if !body.is_ascii() || body.split(|b| *b == b'&').count() != 3 {
        return error("invalid_request");
    }
    for (key, value) in worker::url::form_urlencoded::parse(body) {
        match key.as_ref() {
            "grant_type" if !grant => {
                if value != workload::JWT_BEARER {
                    return error("unsupported_grant_type");
                }
                grant = true;
            }
            "resource" if !resource => {
                if value != format!("{site}/v1/grants/request") {
                    return error("invalid_target");
                }
                resource = true;
            }
            "assertion" if assertion.is_none() => {
                assertion = Some(Zeroizing::new(value.into_owned()))
            }
            _ => return error("invalid_request"),
        }
    }
    let Some(raw) = assertion else {
        return error("invalid_request");
    };
    if !grant || !resource || raw.is_empty() {
        return error("invalid_request");
    }
    let mut bytes = Zeroizing::new([0_u8; 32]);
    getrandom::getrandom(bytes.as_mut())
        .map_err(|_| Error::RustError("Randomness unavailable".into()))?;
    let token = Zeroizing::new(format!("dkw1.{}", URL_SAFE_NO_PAD.encode(bytes.as_slice())));
    let Some(hash) = workload::access_id(&token) else {
        return error("invalid_grant");
    };
    let Some(record) = workload::exchange(site, policy, target, &raw, &hash, catalog::timestamp())
    else {
        return error("invalid_grant");
    };
    let stamp = &record.stamp;
    db.prepare("DELETE FROM catalog_workloads WHERE retain_until<=unixepoch()")
        .run()
        .await?;
    let added = db
        .prepare(
            "INSERT INTO catalog_workloads(replay,binding,retain_until)
        SELECT ?1,?2,?3 FROM devices d JOIN accounts a ON a.id=d.owner
        WHERE d.owner=?4 AND d.device=?5 AND d.revoked=0 AND a.disabled=0 AND unixepoch()<?3
        AND a.public_key<>d.public_key AND a.public_key<>?6 AND d.public_key<>?6
        ON CONFLICT DO NOTHING RETURNING replay",
        )
        .bind(&[
            stamp.replay.as_str().into(),
            stamp.binding.as_str().into(),
            (stamp.expires as f64).into(),
            record.owner.as_str().into(),
            record.device.as_str().into(),
            stamp.signer.as_str().into(),
        ])?
        .first::<String>(Some("replay"))
        .await?;
    let ttl = stamp.expires.saturating_sub(catalog::timestamp());
    if added.as_ref() != Some(&stamp.replay) || !(1..=300).contains(&ttl) {
        return error("invalid_grant");
    }
    let response = Response::from_json(
        &serde_json::json!({"access_token":token.as_str(),"expires_in":ttl,
        "token_type":"Bearer","issued_token_type":workload::ACCESS_TYPE}),
    )?;
    response.headers().set("Pragma", "no-cache")?;
    Ok(response)
}

// Spend before grant insertion. A dropped response must not permit retry
// with a different ticket. Only this one conditional update can win.
pub(super) async fn consume(
    db: &D1Database,
    site: &str,
    policy: &str,
    p: &grants::Request,
    hash: &str,
) -> Result<bool> {
    let Some(pending) = workload::use_access(site, p, policy, hash, catalog::timestamp()) else {
        return Ok(false);
    };
    let c = &p.claim;
    let binding = workload::access_binding(site, c, policy);
    let saved=db.prepare("UPDATE catalog_workloads SET binding=?1,retain_until=MAX(retain_until,?3+180)
        WHERE binding=?2 AND retain_until>unixepoch() AND unixepoch() BETWEEN ?3 AND ?3+30
        AND EXISTS(SELECT 1 FROM devices d JOIN accounts a ON a.id=d.owner
            WHERE d.owner=?4 AND d.device=?5 AND d.public_key=?6 AND d.revoked=0 AND a.disabled=0 AND a.public_key<>d.public_key)
        RETURNING binding")
        .bind(&[binding.as_str().into(),pending.as_str().into(),(c.issued as f64).into(),c.owner.as_str().into(),
            c.device.as_str().into(),p.public_key.as_str().into()])?.first::<String>(Some("binding")).await?;
    Ok(saved == Some(binding))
}
