//! Git exposure checks inspired by ShipKey src/commands/status.ts.
//! MIT, Copyright (c) 2026 chekusu, Inc. See LICENSE.
//! Read only file names from three successful NUL-delimited ls-files calls.
//! Never run Git (or load its project-controlled configuration) in DevKey.
use super::*;

const MESSAGE: &str =
    "Expected complete tracked, untracked and ignored Git inventories from the project root";
const MAX_LIST: u64 = 4 * 1024 * 1024;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum State {
    Tracked,
    NotIgnored,
    Ignored,
}

#[derive(Default)]
pub(super) struct Lists(BTreeMap<String, State>);

impl Lists {
    pub(super) fn read() -> Result<Self> {
        let mut bytes = Zeroizing::new(Vec::new());
        std::io::stdin()
            .lock()
            .take(MAX_LIST + 1)
            .read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 <= MAX_LIST, MESSAGE);
        let mut records = bytes
            .strip_suffix(&[0])
            .context(MESSAGE)?
            .split(|v| *v == 0);
        let mut lists = Self::default();
        for state in [State::Tracked, State::NotIgnored, State::Ignored] {
            loop {
                let raw = records.next().context(MESSAGE)?;
                if raw.is_empty() {
                    break;
                }
                let path = std::str::from_utf8(raw).ok().context(MESSAGE)?;
                ensure!(
                    lists.0.len() < 32768
                        && path.len() <= 4096
                        && path
                            .split('/')
                            .all(|s| !matches!(s, "" | "." | ".." | ".git"))
                        && path.rsplit('/').next().is_some_and(allowed_name)
                        && lists.0.insert(path.to_owned(), state).is_none(),
                    MESSAGE
                );
            }
        }
        ensure!(records.next().is_none(), MESSAGE);
        Ok(lists)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    file_index: usize,
    state: State,
    exposed_literal: bool,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Review {
    #[serde(skip)]
    lists: Lists,
    files: Vec<Entry>,
    exposed_files: usize,
    #[serde(rename = "unmatchedPaths")]
    unmatched: usize,
    source_verified: bool,
}

impl Review {
    pub(super) fn read() -> Result<Self> {
        let lists = Lists::read()?;
        Ok(Self {
            unmatched: lists.0.len(),
            lists,
            ..Self::default()
        })
    }

    pub(super) fn record(&mut self, path: &str, file: &Inventory) -> Result<()> {
        let state = self.lists.0.remove(path).context(MESSAGE)?;
        self.unmatched = self.lists.0.len();
        let exposed_literal = !file.template
            && !matches!(state, State::Ignored)
            && file.rows.iter().any(|row| row.kind == Kind::Literal);
        self.exposed_files += usize::from(exposed_literal);
        self.files.push(Entry {
            file_index: file.index,
            state,
            exposed_literal,
        });
        Ok(())
    }

    pub(super) fn complete(&self) -> bool {
        self.unmatched == 0
    }
}
