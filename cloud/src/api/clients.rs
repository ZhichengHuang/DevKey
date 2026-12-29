//! The same authenticated transport as invitations, with an independent
//! allowlist. No invitation, login, grant or Mac authority is issued here.
use super::*;
use crate::grants::{
    self,
    clients::{Client, Kind, PAGE, Reply, Request as Query},
    invitations::allowed,
};

const LIVE: &str = "EXISTS(SELECT 1 FROM sessions s JOIN accounts a ON a.id=s.owner
    WHERE s.session_hash=?1 AND s.owner=?2 AND a.public_key=?3 AND a.disabled=0
    AND s.revoked=0 AND s.issued<=unixepoch() AND s.expires>unixepoch())";

pub(super) async fn handle(
    env: &Env,
    site: &str,
    hash: &str,
    resource: &str,
    query: Query,
) -> Result<Response> {
    let Ok(list) = env.var("GRANT_CLIENT_MANAGERS") else {
        return denied();
    };
    let Some(session) = sessions::session_id(site, hash) else {
        return denied();
    };
    let db = env.d1("DB")?;
    let Some(a)=db.prepare("SELECT a.id AS owner,a.public_key FROM sessions s JOIN accounts a ON a.id=s.owner
        WHERE s.session_hash=?1 AND s.revoked=0 AND s.issued<=unixepoch() AND s.expires>unixepoch() AND a.disabled=0")
        .bind(&[hash.into()])?.first::<invitations::Account>(None).await? else {return denied()};
    if !allowed(&list.to_string(), &a.owner)
        || enrollment_id(site, &a.public_key).as_ref() != Some(&a.owner)
    {
        return denied();
    }
    let (kind, selector, nonce) = match &query {
        Query::List { after, nonce } if after.is_empty() || grants::id(after) => {
            (Kind::List, after, nonce)
        }
        Query::Inspect { device, nonce } if grants::id(device) => (Kind::Inspect, device, nonce),
        Query::Revoke(c)
            if c.owner == a.owner
                && c.session_id == session
                && c.resource == resource
                && c.valid(site, &a.public_key, catalog::timestamp()) =>
        {
            (Kind::Revoked, &c.device, &c.nonce)
        }
        _ => return denied(),
    };
    if !grants::id(nonce) {
        return denied();
    }
    let browse = kind == Kind::List;
    let filter = if browse {
        "device COLLATE BINARY > ?4 AND (?4='' OR EXISTS(SELECT 1 FROM devices WHERE owner=?2 AND device=?4))"
    } else {
        "device=?4"
    };
    // An expired session cannot turn into a successful empty list.
    let sql = format!(
        "SELECT (SELECT json_group_array(json_array(device,public_key,revoked)) FROM
        (SELECT device,public_key,revoked FROM devices WHERE owner=?2 AND {filter}
         ORDER BY device COLLATE BINARY LIMIT {})) AS entries WHERE {LIVE}",
        PAGE + 1
    );
    let mut params = vec![
        hash.into(),
        a.owner.as_str().into(),
        a.public_key.as_str().into(),
        selector.as_str().into(),
    ];
    let Some(raw) = db
        .prepare(&sql)
        .bind(&params)?
        .first::<String>(Some("entries"))
        .await?
    else {
        return denied();
    };
    let Ok(rows) = serde_json::from_str::<Vec<(String, String, u8)>>(&raw) else {
        return denied();
    };
    if rows.len() > PAGE + 1
        || (!browse && rows.len() != 1)
        || (rows.is_empty() && !selector.is_empty())
    {
        return denied();
    }
    let mut clients = Vec::new();
    for (device, key, revoked) in rows {
        if grants::device(site, &key).as_ref() != Some(&device)
            || key == a.public_key
            || revoked > 1
        {
            return denied();
        }
        let mut client = Client {
            device,
            revoked: revoked == 1,
        };
        if let Query::Revoke(c) = &query {
            if client.revoked || client.device != c.device {
                return denied();
            }
            params.extend([key.as_str().into(), (c.issued as f64).into()]);
            let sql = format!(
                "UPDATE devices SET revoked=1 WHERE owner=?2 AND device=?4 AND public_key=?5
                AND revoked=0 AND unixepoch() BETWEEN ?6 AND ?6+30 AND {LIVE} RETURNING device"
            );
            let updated = db
                .prepare(&sql)
                .bind(&params)?
                .first::<String>(Some("device"))
                .await?;
            if updated.as_ref() != Some(&c.device) {
                return denied();
            }
            client.revoked = true;
        }
        clients.push(client);
    }
    let more = clients.len() > PAGE;
    clients.truncate(PAGE);
    let reply = Reply {
        owner: a.owner.clone(),
        session_id: session.clone(),
        resource: resource.into(),
        nonce: nonce.clone(),
        kind,
        after: if browse {
            selector.clone()
        } else {
            String::new()
        },
        clients,
        more,
    };
    if !reply.matches(&query, &a.owner, &session) {
        return denied();
    }
    Response::from_json(&reply)
}
