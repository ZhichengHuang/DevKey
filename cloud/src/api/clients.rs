//! The same authenticated transport as invitations, with an independent
//! allowlist. No invitation, login, grant or Mac authority is issued here.
use super::*;
use crate::grants::{
    self,
    clients::{Client, Kind, PAGE, Reply, Request as Query, Scope, TextAccess},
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
    scope: Scope,
) -> Result<Response> {
    let setting = match scope {
        Scope::Registration => "GRANT_CLIENT_MANAGERS",
        Scope::PaidText => "REVIEW_CLIENT_MANAGERS",
    };
    let Ok(list) = env.var(setting) else {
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
        Query::Revoke(c) | Query::DisableText(c)
            if matches!(
                (&query, scope),
                (Query::Revoke(_), Scope::Registration) | (Query::DisableText(_), Scope::PaidText)
            ) && c.owner == a.owner
                && c.session_id == session
                && c.resource == resource
                && c.valid(site, &a.public_key, catalog::timestamp(), scope) =>
        {
            let changed = match scope {
                Scope::Registration => Kind::Revoked,
                Scope::PaidText => Kind::TextDisabled,
            };
            (changed, &c.device, &c.nonce)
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
    // Ordinary accounts need no optional schema. Read the paid flag in the
    // same snapshot as its registration, without opening any request bodies.
    let access = match scope {
        Scope::Registration => "NULL",
        Scope::PaidText => {
            "coalesce((SELECT enabled FROM review_access x WHERE x.owner=d.owner AND x.device=d.device),-1)"
        }
    };
    // An expired session cannot turn into a successful empty list.
    let sql = format!(
        "SELECT (SELECT json_group_array(json_array(device,public_key,revoked,access)) FROM
        (SELECT device,public_key,revoked,{access} AS access FROM devices d WHERE owner=?2 AND {filter}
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
    let Ok(rows) = serde_json::from_str::<Vec<(String, String, u8, Option<i8>)>>(&raw) else {
        return denied();
    };
    if rows.len() > PAGE + 1
        || (!browse && rows.len() != 1)
        || (rows.is_empty() && !selector.is_empty())
    {
        return denied();
    }
    let mut clients = Vec::new();
    for (device, key, revoked, flag) in rows {
        if grants::device(site, &key).as_ref() != Some(&device)
            || key == a.public_key
            || revoked > 1
        {
            return denied();
        }
        let mut client = Client {
            device,
            revoked: revoked == 1,
            text_access: match (scope, flag) {
                (Scope::Registration, None) => None,
                (Scope::PaidText, Some(-1)) => Some(TextAccess::NotGranted),
                (Scope::PaidText, Some(0)) => Some(TextAccess::Disabled),
                (Scope::PaidText, Some(1)) => Some(TextAccess::Enabled),
                _ => return denied(),
            },
        };
        if let Query::Revoke(c) | Query::DisableText(c) = &query {
            if client.revoked || client.device != c.device {
                return denied();
            }
            params.extend([key.as_str().into(), (c.issued as f64).into()]);
            let sql = match scope {
                Scope::Registration => format!(
                    "UPDATE devices SET revoked=1 WHERE owner=?2 AND device=?4 AND public_key=?5
                    AND revoked=0 AND unixepoch() BETWEEN ?6 AND ?6+30 AND {LIVE} RETURNING device"
                ),
                Scope::PaidText if client.text_access == Some(TextAccess::Enabled) => format!(
                    "UPDATE review_access SET enabled=0 WHERE owner=?2 AND device=?4 AND enabled=1
                    AND EXISTS(SELECT 1 FROM devices WHERE owner=?2 AND device=?4 AND public_key=?5 AND revoked=0)
                    AND NOT EXISTS(SELECT 1 FROM sqlite_master WHERE type='trigger' AND lower(tbl_name)='review_access')
                    AND unixepoch() BETWEEN ?6 AND ?6+30 AND {LIVE} RETURNING device"
                ),
                _ => return denied(),
            };
            let updated = db
                .prepare(&sql)
                .bind(&params)?
                .first::<String>(Some("device"))
                .await?;
            if updated.as_ref() != Some(&c.device) {
                return denied();
            }
            match scope {
                Scope::Registration => client.revoked = true,
                Scope::PaidText => client.text_access = Some(TextAccess::Disabled),
            }
        }
        clients.push(client);
    }
    let more = clients.len() > PAGE;
    clients.truncate(PAGE);
    let reply = Reply {
        scope,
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
    if !reply.matches(&query, &a.owner, &session, scope) {
        return denied();
    }
    Response::from_json(&reply)
}
