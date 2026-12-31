//! Optional site-wide limits on approved declarations, not on provider bills.
//! Never persist request identifiers or add a second ticket history.
use super::Claim;

const DEFINITIONS: [&str; 4] = [
    "CREATE TABLE review_budget (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    min_cents INTEGER NOT NULL CHECK(min_cents BETWEEN 1 AND 100000000),
    max_cents INTEGER NOT NULL CHECK(max_cents BETWEEN min_cents AND 100000000),
    daily_cents INTEGER NOT NULL CHECK(daily_cents BETWEEN max_cents AND 100000000),
    utc_day INTEGER NOT NULL CHECK(utc_day>=0),
    used_cents INTEGER NOT NULL CHECK(used_cents BETWEEN 0 AND 100000000),
    uses INTEGER NOT NULL CHECK(uses BETWEEN 0 AND used_cents),
    redeeming TEXT, deadline INTEGER,
    CHECK((redeeming IS NULL AND deadline IS NULL) OR
          (redeeming IS NOT NULL AND length(redeeming)=43 AND deadline IS NOT NULL))
) STRICT",
    "CREATE TRIGGER review_budget_required BEFORE UPDATE OF state ON review_requests
WHEN NEW.state='spent' AND NOT EXISTS(SELECT 1 FROM review_budget WHERE redeeming=OLD.ticket
    AND OLD.state='approved' AND deadline=OLD.approved_until)
BEGIN
    SELECT RAISE(ABORT,'Required reservation');
END",
    "CREATE TRIGGER review_budget_spend AFTER UPDATE OF used_cents ON review_budget
BEGIN
    UPDATE review_requests SET state='spent'
      WHERE ticket=NEW.redeeming AND state='approved' AND approved_until=NEW.deadline;
    SELECT CASE WHEN changes()<>1 THEN RAISE(ABORT,'Reservation failed') END;
    UPDATE review_budget SET redeeming=NULL,deadline=NULL WHERE singleton=1;
END",
    "CREATE TRIGGER review_budget_keep BEFORE DELETE ON review_budget
BEGIN
    SELECT RAISE(ABORT,'Cannot reset daily limits');
END",
];

pub fn schema(min: &str, max: &str, daily: &str) -> Option<String> {
    let parse = |raw: &str| {
        let n = raw.parse::<u32>().ok()?;
        ((1..=100_000_000).contains(&n) && n.to_string() == raw).then_some(n)
    };
    let (min, max, daily) = (parse(min)?, parse(max)?, parse(daily)?);
    (min <= max && max <= daily).then(|| format!(
        "{};\nINSERT INTO review_budget VALUES(1,{min},{max},{daily},unixepoch()/86400,0,0,NULL,NULL);",
        DEFINITIONS.join(";\n")
    ))
}

const ABSENT: &str = "NOT EXISTS(SELECT 1 FROM sqlite_master WHERE lower(name) IN
    ('review_budget','review_budget_spend','review_budget_required','review_budget_keep'))";
const USED: &str = "(CASE WHEN utc_day=unixepoch()/86400 THEN used_cents ELSE 0 END)";
const USES: &str = "(CASE WHEN utc_day=unixepoch()/86400 THEN uses ELSE 0 END)";

fn guard(dual: bool) -> String {
    let mut definitions = DEFINITIONS.to_vec();
    if dual {
        definitions.push(super::finance::TRIGGER);
    }
    let count = definitions.len();
    let columns = if dual { ">0" } else { "=0" };
    let expected = super::definitions_sql(&definitions);
    format!("singleton=1 AND redeeming IS NULL AND deadline IS NULL AND utc_day<=unixepoch()/86400
        AND (SELECT instr(lower(sql),'finance_session'){columns} FROM sqlite_master WHERE lower(name)='review_requests' AND type='table')
        AND (SELECT COUNT(*)={count} AND COUNT(CASE WHEN replace(sql,char(13)||char(10),char(10)) IN ({expected}) THEN 1 END)={count}
        FROM sqlite_master WHERE (lower(tbl_name)='review_budget' AND type IN ('view','table','trigger'))
        OR (lower(tbl_name)='review_requests' AND type='trigger'))")
}

pub fn status(dual: bool) -> String {
    format!(
        "SELECT unixepoch()/86400 AS utc_day,min_cents,max_cents,daily_cents,
        {USED} AS reserved_cents,{USES} AS reservations,MAX(0,daily_cents-{USED}) AS remaining_cents
        FROM review_budget WHERE {};",
        guard(dual)
    )
}

#[derive(Clone, Copy)]
pub struct Policy(Option<u32>);

impl Policy {
    // Usd has already rejected fractional cents and values over USD 1M.
    pub fn for_claim(required: bool, claim: &Claim) -> Option<Self> {
        if !required {
            return Some(Self(None));
        }
        let spend = claim
            .generation
            .as_ref()?
            .details
            .as_ref()?
            .spend
            .as_ref()?;
        let cents = (f64::from(spend.limit_usd.clone()) * 100.).round() as u32;
        (cents > 0 && spend.services.as_slice() == std::slice::from_ref(&claim.target.provider))
            .then_some(Self(Some(cents)))
    }

    pub fn cents(self) -> Option<u32> {
        self.0
    }

    fn room(cents: u32, dual: bool) -> String {
        format!(
            "{} AND {cents} BETWEEN min_cents AND max_cents AND {USED}+{cents}<=daily_cents",
            guard(dual)
        )
    }

    // Admission is advisory. Two approvals can race for the last reservation.
    pub fn admit(self, dual: bool) -> String {
        match self.0 {
            None => ABSENT.into(),
            Some(cents) => format!(
                "EXISTS(SELECT 1 FROM review_budget WHERE {})",
                Self::room(cents, dual)
            ),
        }
    }

    // The conditional debit, exact ticket transition and erasure of the
    // temporary ticket are one SQLite statement. RETURNING sees the deadline
    // from before the AFTER trigger. Never refund once dispatch is possible.
    pub fn collect(self, dual: bool) -> String {
        const LIVE: &str = "owner=?1 AND device=?2 AND ticket=?3
              AND resource=?4 AND issued=?5 AND state='approved' AND issued<=unixepoch() AND expires>unixepoch()
              AND approved_until>unixepoch() AND EXISTS(SELECT 1 FROM devices d JOIN accounts a ON a.id=d.owner
                JOIN sessions s ON s.owner=d.owner JOIN review_access x ON x.owner=d.owner AND x.device=d.device
                WHERE d.owner=?1 AND d.device=?2 AND d.revoked=0 AND a.disabled=0 AND x.enabled=1
                AND s.session_hash=review_requests.approval_session AND s.revoked=0 AND s.issued<=unixepoch() AND s.expires>unixepoch())";
        let extra = if dual {
            " AND finance=?6 AND EXISTS(SELECT 1 FROM sessions f JOIN accounts a ON a.id=f.owner
                WHERE f.session_hash=review_requests.finance_session AND f.owner=json_extract(review_requests.finance,'$.reviewer')
                AND f.revoked=0 AND a.disabled=0 AND f.issued<=unixepoch() AND f.expires>unixepoch())"
        } else {
            ""
        };
        match self.0 {
            None => format!(
                "UPDATE review_requests SET state='spent' WHERE {LIVE} AND {ABSENT} RETURNING approved_until"
            ),
            Some(cents) => format!(
                "UPDATE review_budget SET utc_day=unixepoch()/86400,
                used_cents={USED}+{cents},uses={USES}+1,redeeming=?3,
                deadline=(SELECT approved_until FROM review_requests WHERE ticket=?3)
                WHERE {} AND EXISTS(SELECT 1 FROM review_requests WHERE {LIVE}{extra})
                RETURNING deadline AS approved_until",
                Self::room(cents, dual)
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_whole_cents_in_order() {
        for invalid in ["", "0", "01", "+2", "-2", "1.0", " 2", "100000001", "2;"] {
            assert!(schema("1", "1", invalid).is_none());
        }
        assert!(schema("2", "1", "3").is_none());
        assert!(schema("1", "3", "2").is_none());
        assert!(schema("1", "1", "100000000").is_some());
        assert_eq!(status(false).matches(';').count(), 1);
    }
}
