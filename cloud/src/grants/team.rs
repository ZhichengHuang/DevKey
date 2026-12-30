//! Optional D1 roster. The issuer and the offline operator must agree on
//! the exact removal semantics before either of them changes authority.

pub mod cosign;

const DEFINITIONS: [&str; 4] = [
    "CREATE TABLE catalog_team (
    resource TEXT NOT NULL CHECK(length(resource)=43),
    owner TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    scope TEXT NOT NULL CHECK(scope='owner' OR length(scope)=43),
    PRIMARY KEY(resource,owner,scope)
)",
    "CREATE TRIGGER catalog_team_add BEFORE INSERT ON catalog_team
WHEN EXISTS(SELECT 1 FROM catalog_team WHERE resource=NEW.resource AND owner=NEW.owner
            AND (scope='owner' OR NEW.scope='owner' OR scope=NEW.scope))
  OR NOT EXISTS(SELECT 1 FROM accounts WHERE id=NEW.owner AND disabled=0)
  OR (NEW.scope<>'owner' AND NOT EXISTS(SELECT 1 FROM devices WHERE owner=NEW.owner
            AND device=NEW.scope AND revoked=0))
BEGIN
    SELECT RAISE(ABORT,'Unavailable account, device or conflicting role');
END",
    "CREATE TRIGGER catalog_team_immutable BEFORE UPDATE ON catalog_team
BEGIN
    SELECT RAISE(ABORT,'Remove old scope first');
END",
    "CREATE TRIGGER catalog_team_remove AFTER DELETE ON catalog_team
BEGIN
    UPDATE catalog_grants SET state=CASE WHEN state='collected' THEN state ELSE 'denied' END,
        approved_until=NULL
    WHERE resource=OLD.resource AND owner=OLD.owner AND (OLD.scope='owner' OR device=OLD.scope);
END",
];

pub fn schema() -> String {
    format!("{};", DEFINITIONS.join(";\n"))
}

/// One uncorrelated expression inside each conditional write. Include only
/// trusted DDL, never request data. Keep literal semicolons out of the
/// generated statement so Wrangler's SQL splitter sees a single query.
fn definitions_sql(definitions: &[&str]) -> String {
    definitions
        .iter()
        .map(|sql| {
            format!(
                "'{}'",
                sql.replace('\'', "''").replace(';', "'||char(59)||'")
            )
        })
        .collect::<Vec<_>>()
        .join(",")
}

pub fn schema_guard() -> String {
    let expected = definitions_sql(&DEFINITIONS);
    format!("(SELECT COUNT(*)=4 AND COUNT(CASE WHEN replace(sql,char(13)||char(10),char(10)) IN ({expected}) THEN 1 END)=4
        FROM sqlite_master WHERE (lower(tbl_name)='catalog_team' AND type IN ('view','table','trigger'))
        OR (lower(tbl_name)='catalog_grants' AND type='trigger'))")
}
