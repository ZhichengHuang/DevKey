//! Compare only adjacent samples from a single verified sharing window.
//! Dropping the foreground observation discards the entire history.
use super::*;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum FileKind {
    Default,
    Selected,
}

#[derive(Clone, Copy)]
pub(super) struct FileSample {
    kind: FileKind,
    locked: bool,
    episode: Option<uuid::Uuid>,
}

impl FileSample {
    // A file from a different sharing mode, or a legacy point reading,
    // cannot establish the requested build observation.
    pub(super) fn covers(self, kind: FileKind) -> bool {
        self.kind == kind && self.episode.is_some()
    }

    pub(super) fn label(self) -> &'static str {
        match (self.kind, self.locked) {
            (FileKind::Selected, true) => "所选钥匙串已锁定。请本人核对打包命令使用的文件。",
            (FileKind::Selected, false) => "所选钥匙串已解锁。尚未验证签名私钥。",
            (FileKind::Default, true) => "默认文件钥匙串已锁定。请本人核对打包账户和钥匙串。",
            (FileKind::Default, false) => "默认文件钥匙串已解锁。尚未验证签名私钥。",
        }
    }
}

impl Inbox {
    // Require a current, unambiguous sample, including the sharing window
    // and file episode. A legacy point reading cannot enable notifications.
    pub(crate) fn unlocked_file_trigger(&self) -> Option<devkey_protocol::alerts::Trigger> {
        use devkey_protocol::alerts::Trigger;
        let sample = self.file_sample()?;
        sample.episode?;
        if sample.locked {
            return None;
        }
        Some(match sample.kind {
            FileKind::Default => Trigger::DefaultFile,
            FileKind::Selected => Trigger::SelectedFile,
        })
    }

    pub(super) fn file_sample(&self) -> Option<FileSample> {
        self.lock_hint?.label()?;
        let screen = Continuity::parse(&self.lock_continuity)?;
        let (kind, value) = match (self.file_lock.is_null(), self.selected_file_lock.is_null()) {
            (false, true) => (FileKind::Default, self.file_lock.as_str()?),
            (true, false) => (FileKind::Selected, self.selected_file_lock.as_str()?),
            _ => return None,
        };
        let locked = match value {
            "L" => true,
            "U" => false,
            _ => return None,
        };
        let episode = if self.file_episode.is_null() {
            None // Existing Macs provide only a point sample.
        } else {
            let id = tag(&self.file_episode)?;
            if id == screen.window || id == screen.episode {
                return None;
            }
            Some(id)
        };
        Some(FileSample {
            kind,
            locked,
            episode,
        })
    }
}

#[derive(Default, Clone)]
pub(super) struct FileHistory {
    seen: bool,
    interrupted: bool,
}

impl FileHistory {
    // Called after incorporating this round. An inconsistent transition
    // must never be reported as a clear interval.
    pub(super) fn build_lock(&self) -> Option<bool> {
        (!self.interrupted).then_some(self.seen)
    }

    pub(super) fn note(&mut self, previous: Option<&Sample>, file: Option<FileSample>) -> String {
        let mut event = None;
        if let Some(before) = previous {
            match (before.file, file) {
                (Some(a), Some(b)) if a.kind == b.kind => match (a.episode, b.episode) {
                    (Some(x), Some(y)) => {
                        if x == y && !a.locked && b.locked {
                            self.interrupted = true;
                        } else if x != y {
                            self.seen = true;
                            if !b.locked {
                                event = Some("两次读取间钥匙串曾锁定，请核对打包结果。");
                            } else if a.locked {
                                event = Some("两次读取间钥匙串再次锁定。");
                            }
                        }
                    }
                    (None, None) => (), // Legacy point samples.
                    _ => self.interrupted = true,
                },
                (None, None) => (),
                // A legacy point sample may disappear. Never use it as evidence
                // of a lock between reads or as a baseline for a tagged sample.
                (Some(a), None) | (None, Some(a)) if a.episode.is_none() => (),
                _ => self.interrupted = true,
            }
        }
        if self.interrupted {
            return "\n钥匙串状态无法连续核实，请重新观察。".into();
        }
        let Some(current) = file else {
            return String::new();
        };
        self.seen |= current.locked && current.episode.is_some();
        let mut line = format!("\n{}", current.label());
        if let Some(note) = event {
            line.push('\n');
            line.push_str(note);
        } else if self.seen && !current.locked {
            line.push_str("\n本轮观察中钥匙串曾锁定，请核对打包结果。");
        }
        line
    }
}
