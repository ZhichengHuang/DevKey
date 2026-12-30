//! Offline roster operations for one dedicated catalog deployment. Only
//! validated identifiers reach SQL. No account session can change membership.
use super::{INVALID, Profile, Result, grants};

pub const SCHEMA: &str = "CREATE TABLE catalog_team (
    resource TEXT NOT NULL CHECK(length(resource)=43),
    owner TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    scope TEXT NOT NULL CHECK(scope='owner' OR length(scope)=43),
    PRIMARY KEY(resource,owner,scope)
);
CREATE TRIGGER catalog_team_add BEFORE INSERT ON catalog_team
WHEN EXISTS(SELECT 1 FROM catalog_team WHERE resource=NEW.resource AND owner=NEW.owner
            AND (scope='owner' OR NEW.scope='owner' OR scope=NEW.scope))
  OR NOT EXISTS(SELECT 1 FROM accounts WHERE id=NEW.owner AND disabled=0)
  OR (NEW.scope<>'owner' AND NOT EXISTS(SELECT 1 FROM devices WHERE owner=NEW.owner
            AND device=NEW.scope AND revoked=0))
BEGIN
    SELECT RAISE(ABORT,'Unavailable account, device or conflicting role');
END;
CREATE TRIGGER catalog_team_immutable BEFORE UPDATE ON catalog_team
BEGIN
    SELECT RAISE(ABORT,'Remove old scope first');
END;
CREATE TRIGGER catalog_team_remove AFTER DELETE ON catalog_team
BEGIN
    UPDATE catalog_grants SET state=CASE WHEN state='collected' THEN state ELSE 'denied' END,
        approved_until=NULL
    WHERE resource=OLD.resource AND owner=OLD.owner AND (OLD.scope='owner' OR device=OLD.scope);
END;";

pub fn operation(
    profile: &Profile,
    mode: &str,
    resource: &str,
    account: &str,
    role: &[String],
) -> Result<String> {
    if !profile.valid()
        || profile.owner != account
        || profile.target.resource(&profile.site) != resource
    {
        return Err(INVALID);
    }
    let scope = match role {
        [name] if name == "owner" => "owner",
        [name, device] if name == "member" && grants::id(device) => device.as_str(),
        _ => return Err(INVALID),
    };
    let filter = format!("resource='{resource}' AND owner='{account}' AND scope='{scope}'");
    match mode {
        "team-add" => Ok(format!(
            "INSERT INTO catalog_team(resource,owner,scope) VALUES('{resource}','{account}','{scope}') RETURNING resource,owner,scope;"
        )),
        "team-remove" => Ok(format!(
            "DELETE FROM catalog_team WHERE {filter} RETURNING resource,owner,scope;"
        )),
        "team-check" => Ok(format!(
            "SELECT EXISTS(SELECT 1 FROM catalog_team WHERE {filter}) AS assigned;"
        )),
        _ => Err(INVALID),
    }
}
