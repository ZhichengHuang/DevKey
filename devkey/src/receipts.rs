//! Short-lived, in-memory decision confirmations. They never contain the
//! signed request, its reason, provider tokens or the caller's execution log.
use super::{Grant, Handler, Manager, Phone};
use anyhow::{Context, Result};
use devkey_protocol::receipt::{self, Confirmation};
use std::{collections::VecDeque, time::Instant};

const CAPACITY: usize = 64;
const TTL: u64 = 600;

struct Decision {
    digest: String,
    id: String,
    action: String,
    pause_saved: Option<bool>,
    terminal: Option<&'static str>,
    created: u64,
    start: Instant,
}

#[derive(Default)]
pub(super) struct Recent(VecDeque<Decision>);

impl Recent {
    pub fn expire(&mut self, at: u64) {
        self.0.retain(|item| {
            at >= item.created && at - item.created < TTL && item.start.elapsed().as_secs() < TTL
        });
    }

    pub fn remember(&mut self, p: &Phone, at: u64, pause_saved: Option<bool>) {
        if self.0.len() == CAPACITY {
            self.0.pop_front();
        }
        self.0.push_back(Decision {
            digest: receipt::digest(p),
            id: p.id.clone(),
            action: p.action.clone(),
            pause_saved,
            terminal: None,
            created: at,
            start: Instant::now(),
        });
    }

    pub fn finish(&mut self, g: &Grant) {
        for item in &mut self.0 {
            if item.id == g.scope.id && item.terminal.is_none() {
                item.terminal = Some(match g.state {
                    "active" | "applied" | "waiting" => "finished",
                    other => other,
                });
            }
        }
    }
}

impl<H: Handler> Manager<H> {
    // Called only after verifying the domain-separated read and consuming
    // its nonce. A missing result gives no evidence about delivery.
    pub(super) fn confirmation(&self, digest: &str) -> Result<Confirmation> {
        let item = self
            .recent
            .0
            .iter()
            .find(|item| item.digest == digest)
            .context("no confirmation")?;
        let state = item
            .terminal
            .or_else(|| self.grants.get(&item.id).map(|g| g.state))
            .context("no confirmation")?;
        Ok(Confirmation {
            mac: self.config.mac.clone(),
            id: item.id.clone(),
            digest: item.digest.clone(),
            action: item.action.clone(),
            state: state.into(),
            stopped: self.stopped,
            recovery_required: self.recovery_required(),
            pause_saved: item.pause_saved,
        })
    }
}
