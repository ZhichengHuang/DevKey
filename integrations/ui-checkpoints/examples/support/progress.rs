//! Optional, local evidence for a human after loss of the original pipes.
//! Never read it back into a run. Only emit fixed metadata, never pipe/TTY text.
use super::Plan;
use devkey_ui_checkpoints::{StepPhase, Stop, WatchEnd};
use serde::Serialize;
use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
};

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Phase {
    Initial,
    Before,
    Action,
    After,
}

impl From<StepPhase> for Phase {
    fn from(phase: StepPhase) -> Self {
        match phase {
            StepPhase::Before => Self::Before,
            StepPhase::After => Self::After,
        }
    }
}

pub(super) enum Event {
    Started,
    Pending,
    Paused(StepPhase, Stop),
    Reviewed(StepPhase),
    Confirmed,
    Complete,
    Stopped(Phase, Option<WatchEnd>),
}

pub(super) struct Progress {
    file: Option<File>,
    pair: bool,
    total: u64,
    sequence: u64,
    completed: u64,
}

impl Progress {
    pub(super) fn open(plan: &Plan) -> io::Result<Self> {
        let file = if let Some(path) = &plan.report {
            let parent = path
                .parent()
                .ok_or(io::ErrorKind::InvalidInput)?
                .symlink_metadata()?;
            use std::os::unix::fs::PermissionsExt;
            if !parent.is_dir() || parent.permissions().mode() & 0o077 != 0 {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            Some(
                OpenOptions::new()
                    .create_new(true)
                    .append(true)
                    .mode(0o600)
                    .open(path)?,
            )
        } else {
            None
        };
        let mut report = Self {
            file,
            pair: plan.pair,
            total: plan.count,
            sequence: 0,
            completed: 0,
        };
        report.write(0, Event::Started)?;
        Ok(report)
    }

    pub(super) fn record(&mut self, step: u64, event: Event) -> Result<(), ()> {
        self.write(step, event).map_err(|_| {
            eprintln!("无法保存测试进度，记录可能不完整，请人工核查。");
        })
    }

    fn write(&mut self, step: u64, event: Event) -> io::Result<()> {
        use Event::*;
        let Some(file) = &mut self.file else {
            return Ok(());
        };
        let (name, phase, end) = match event {
            Started => ("started", None, None),
            Pending => ("pending", None, None),
            Paused(at, stop) => ("paused", Some(at.into()), Some(WatchEnd::Observer(stop))),
            Reviewed(at) => ("reviewed", Some(at.into()), None),
            Confirmed => {
                self.completed = step;
                ("confirmed", None, None)
            }
            Complete => ("complete", None, None),
            Stopped(at, end) => ("stopped", Some(at), end),
        };
        self.sequence += 1;
        let mut row = serde_json::json!({
            "sequence":self.sequence, "event":name, "step":step, "completed":self.completed,
            "pair":self.pair, "total":self.total, "phase":phase, "resumeAllowed":false
        });
        match end {
            Some(WatchEnd::Observer(stop)) => {
                row["side"] = serde_json::json!(stop.side);
                row["reason"] = serde_json::json!(stop.reason);
            }
            Some(WatchEnd::Timeout) => row["reason"] = "timeout".into(),
            Some(WatchEnd::Interrupted) => row["reason"] = "interrupted".into(),
            None => {}
        }
        let mut line = serde_json::to_vec(&row)?;
        line.push(b'\n');
        file.write_all(&line)?;
        file.sync_data()
    }
}
