//! Operator-issued single-use codes for new catalog clients. Only the
//! public verification key goes to D1. The CLI never prints an invite seed.
use super::*;
use grants::enrollment::{Action, Confirmation, Proof, WINDOW, binding};
use std::io::IsTerminal;

pub(crate) const SCHEMA: &str = "CREATE TABLE catalog_invites (
    invite TEXT PRIMARY KEY NOT NULL CHECK(length(invite)=43),
    owner TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    resource TEXT NOT NULL CHECK(length(resource)=43),
    issued INTEGER NOT NULL,
    expires INTEGER NOT NULL CHECK(expires=issued+600),
    state TEXT NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','used','cancelled')),
    device TEXT,
    redemption TEXT,
    CHECK((state='used' AND device IS NOT NULL AND length(device)=43 AND redemption IS NOT NULL AND length(redemption)=43)
      OR (state<>'used' AND device IS NULL AND redemption IS NULL))
);";

const UNKNOWN: &str = "Enrollment not confirmed. Check device-status and the administrator's check.sql before taking any further action.";
const CODE: &str =
    "Use a private invite.code for this exact account and route via redirected stdin.";

pub(crate) fn issue(dir: &Path, p: &Profile) -> Result<String> {
    if !p.valid() {
        return Err(INVALID);
    }
    let issued = now()?;
    let expires = issued.checked_add(WINDOW).ok_or(INVALID)?;
    let seed = random()?;
    let invite = B64.encode(
        grants::key(&seed)
            .ok_or(INVALID)?
            .verifying_key()
            .as_bytes(),
    );
    let owner = &p.owner;
    let resource = p.target.resource(&p.site);
    let scope = binding(owner, &resource, &invite);
    let code = Zeroizing::new(format!("dk1.{scope}.{}\n", seed.as_str()));
    // Only canonical fixed-size Base64URL identifiers and integer timestamps
    // enter SQL. A delayed or replayed activation never renews the deadline.
    let where_row = format!(
        "invite='{invite}' AND owner='{owner}' AND resource='{resource}' AND issued={issued} AND expires={expires}"
    );
    let activate = format!(
        "INSERT INTO catalog_invites(invite,owner,resource,issued,expires) SELECT '{invite}',id,'{resource}',{issued},{expires} FROM accounts WHERE id='{owner}' AND disabled=0 AND unixepoch()>={issued} AND unixepoch()<{expires} RETURNING invite,owner,resource,expires;"
    );
    let check = format!(
        "SELECT invite,owner,resource,expires,device,(SELECT revoked FROM devices d WHERE d.owner=catalog_invites.owner AND d.device=catalog_invites.device) AS revoked,CASE WHEN state='pending' AND expires<=unixepoch() THEN 'expired' ELSE state END AS state FROM catalog_invites WHERE {where_row};"
    );
    let cancel = format!(
        "UPDATE catalog_invites SET state='cancelled' WHERE {where_row} AND state='pending' AND expires>unixepoch() RETURNING invite,state;"
    );
    let revoke = format!(
        "UPDATE devices SET revoked=1 WHERE owner='{owner}' AND revoked=0 AND device=(SELECT device FROM catalog_invites WHERE {where_row} AND state='used') RETURNING device;"
    );
    directory(dir, true)?;
    save(&dir.join("invite.code"), code.as_bytes())?;
    for (name, sql) in [
        ("check.sql", check),
        ("cancel.sql", cancel),
        ("revoke.sql", revoke),
        ("activate.sql", activate),
    ] {
        save(&dir.join(name), sql.as_bytes())?;
    }
    Ok(serde_json::json!({"invite":invite,"owner":owner,"site":p.site,"resource":resource,"expires":expires,"activated":false}).to_string())
}

fn prepare(p: &Profile, key: &SigningKey, code: Option<&[u8]>) -> Result<Proof> {
    if !p.valid() {
        return Err(INVALID);
    }
    let e = Enrollment::new(p, key)?;
    let mut proof = Proof {
        action: if code.is_some() {
            Action::Join
        } else {
            Action::Check
        },
        owner: e.owner,
        device: e.device,
        public_key: e.public_key,
        resource: p.target.resource(&p.site),
        issued: now()?,
        nonce: random()?.as_str().into(),
        invite: String::new(),
        authorization: String::new(),
        signature: String::new(),
    };
    if let Some(bytes) = code {
        let raw = std::str::from_utf8(bytes).map_err(|_| CODE)?;
        let raw = raw.strip_suffix('\n').unwrap_or(raw);
        let (scope, seed) = raw
            .strip_prefix("dk1.")
            .and_then(|s| s.split_once('.'))
            .ok_or(CODE)?;
        if !grants::id(seed) {
            return Err(CODE);
        }
        let signer = grants::key(seed).ok_or(CODE)?;
        proof.invite = B64.encode(signer.verifying_key().as_bytes());
        if scope != binding(&proof.owner, &proof.resource, &proof.invite) {
            return Err(CODE);
        }
        proof.authorization = B64.encode(signer.sign(proof.message().as_bytes()).to_bytes());
    }
    let sig: Signature = key.sign(proof.message().as_bytes());
    proof.signature = STANDARD.encode(sig.to_der().as_bytes());
    if !proof.valid(&p.site, &proof.resource, now()?) {
        return Err(INVALID);
    }
    Ok(proof)
}

fn confirm(proof: &Proof, bytes: &[u8]) -> Result<String> {
    let ack: Confirmation = decode(bytes).map_err(|_| UNKNOWN)?;
    let state = match proof.action {
        Action::Join => "joined",
        Action::Check => "active",
    };
    if ack.nonce != proof.nonce || ack.device != proof.device || ack.state != state {
        return Err(UNKNOWN);
    }
    Ok(serde_json::json!({"device":ack.device,"state":ack.state,"resource":proof.resource,"owner":proof.owner}).to_string())
}

pub(crate) fn run(
    p: &Profile,
    key: &SigningKey,
    transport: Transport,
    join: bool,
) -> Result<String> {
    let input = if join {
        if io::stdin().is_terminal() {
            return Err(CODE);
        }
        Some(bounded(io::stdin().lock())?)
    } else {
        None
    };
    let proof = prepare(p, key, input.as_ref().map(|v| v.as_slice()))?;
    drop(input);
    let payload = serde_json::to_vec(&proof).map_err(|_| INVALID)?;
    let result = transport
        .call(
            &format!("{}/v1/grants/enroll", p.site),
            Some(&payload),
            None,
        )
        .map_err(|_| UNKNOWN)?;
    confirm(&proof, &result)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn profile() -> Profile {
        Profile {
            site: "https://accounts.example.org".into(),
            owner: B64.encode([15; 32]),
            target: Target {
                gateway: "catalog.example.org".into(),
                environment: "demo".into(),
                provider: "openai".into(),
                issuer: B64.encode(
                    grants::key(&B64.encode([31; 32]))
                        .unwrap()
                        .verifying_key()
                        .as_bytes(),
                ),
            },
        }
    }
    fn code(p: &Profile) -> String {
        let seed = B64.encode([27; 32]);
        let invite = B64.encode(grants::key(&seed).unwrap().verifying_key().as_bytes());
        let scope = binding(&p.owner, &p.target.resource(&p.site), &invite);
        format!("dk1.{scope}.{seed}\n")
    }

    #[test]
    fn invite_seed_stays_local_and_proofs_bind_both_keys() {
        let p = profile();
        let key = SigningKey::random(&mut OsRng);
        let secret = code(&p);
        let proof = prepare(&p, &key, Some(secret.as_bytes())).unwrap();
        let wire = serde_json::to_string(&proof).unwrap();
        assert!(!wire.contains(&B64.encode([27; 32])) && !wire.contains("dk1."));
        let ok = |v: &Proof| v.valid(&p.site, &proof.resource, proof.issued);
        assert!(ok(&proof));
        assert!(!proof.valid(&p.site, &proof.resource, proof.issued + 31));
        assert!(!proof.valid(&p.site, &proof.resource, proof.issued - 1));
        let mut swapped = proof.clone();
        swapped.nonce = B64.encode([12; 32]);
        let sig: Signature = key.sign(swapped.message().as_bytes());
        swapped.signature = STANDARD.encode(sig.to_der().as_bytes());
        assert!(!ok(&swapped));
        let mut mixed = proof.clone();
        mixed.action = Action::Check;
        assert!(!ok(&mixed));
        mixed = proof.clone();
        mixed.signature.clear();
        assert!(!ok(&mixed));
        let mut wrong = profile();
        wrong.owner = B64.encode([21; 32]);
        assert!(prepare(&wrong, &key, Some(secret.as_bytes())).is_err());
        wrong = profile();
        wrong.target.environment = "changed".into();
        assert!(prepare(&wrong, &key, Some(secret.as_bytes())).is_err());
        for bad in [
            "".to_owned(),
            format!("{secret}\n"),
            secret.replace("dk1.", "dk2."),
            secret.replace(&B64.encode([27; 32]), &B64.encode([14; 32])),
        ] {
            assert!(prepare(&p, &key, Some(bad.as_bytes())).is_err());
        }
    }

    #[test]
    fn enrollment_confirmation_matches_the_exact_operation_device_and_nonce() {
        let p = profile();
        let key = SigningKey::random(&mut OsRng);
        let s = code(&p);
        for (input, state, wrong) in [
            (Some(s.as_bytes()), "joined", "active"),
            (None, "active", "joined"),
        ] {
            let proof = prepare(&p, &key, input).unwrap();
            let ack = |device: &str, nonce: &str, state: &str| {
                serde_json::to_vec(&Confirmation {
                    device: device.into(),
                    nonce: nonce.into(),
                    state: state.into(),
                })
                .unwrap()
            };
            let result = confirm(&proof, &ack(&proof.device, &proof.nonce, state)).unwrap();
            assert!(!result.contains(&proof.nonce));
            assert!(confirm(&proof, &ack(&proof.device, &proof.nonce, wrong)).is_err());
            assert!(confirm(&proof, &ack(&proof.device, &p.owner, state)).is_err());
            assert!(confirm(&proof, &ack(&p.owner, &proof.nonce, state)).is_err());
            assert!(confirm(&proof, br#"{"state":"joined","unexpected":true}"#).is_err());
        }
    }
}
