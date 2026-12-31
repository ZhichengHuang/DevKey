//! Trusted optional schema shared by the operator CLI and the account Worker.
//! No configuration value or database text is used to construct SQL.
#[derive(Clone, Copy)]
pub enum HistoryTable {
    Catalog,
    Paid,
}

pub const BATCH: u64 = 500;

impl HistoryTable {
    // Read one more row in the operator probe to distinguish a backlog
    // from exactly one full batch. Both paths use the same indexed range.
    pub fn expired(self, age: u64, probe: bool) -> String {
        let name = self.name();
        let limit = BATCH + u64::from(probe);
        format!(
            "SELECT rowid FROM {name} INDEXED BY {name}_age WHERE recorded<=unixepoch()-{age} ORDER BY recorded,rowid LIMIT {limit}"
        )
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Catalog => "decision_catalog",
            Self::Paid => "decision_paid",
        }
    }

    // The CLI permits an entirely absent queue. History reads and scheduled
    // maintenance require every definition, including the account cleanup.
    pub fn guard(self, allow_absent: bool) -> String {
        let source = match self {
            Self::Catalog => include_str!("catalog.sql"),
            Self::Paid => include_str!("paid.sql"),
        };
        let table = self.name();
        let absent = if allow_absent { "COUNT(*)=0 OR " } else { "" };
        // Each top-level CREATE starts at column zero. Keep the semicolons
        // inside trigger bodies out of Wrangler's statement splitter.
        let definitions = source
            .lines()
            .filter(|line| !line.starts_with("--"))
            .collect::<Vec<_>>()
            .join("\n");
        let known = definitions
            .split("\nCREATE ")
            .enumerate()
            .map(|(i, part)| {
                let prefix = if i == 0 { "" } else { "CREATE " };
                let sql = part
                    .trim_end()
                    .strip_suffix(';')
                    .expect("terminated history definition");
                format!(
                    "'{prefix}{}'",
                    sql.replace('\'', "''").replace(';', "'||char(59)||'")
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        format!("(SELECT {absent}(COUNT(*)=4 AND COUNT(CASE WHEN replace(sql,char(13)||char(10),char(10)) IN ({known}) THEN 1 END)=4)
            FROM sqlite_master WHERE lower(name) IN ('{table}','{table}_age','record_{table}','clear_{table}')
            OR (type='trigger' AND lower(tbl_name)='{table}'))")
    }
}
