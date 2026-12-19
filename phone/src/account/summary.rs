//! Read only queue sizes for the session that was active at the tap.
//! A stored reader cannot prolong a login or redirect its credentials.
use super::*;
use devkey_cloud::{
    grants::summary::{CountRequest, Queue, Snapshot},
    sessions::session_id,
};
use std::rc::Weak;

pub(crate) struct Reader(Weak<Session>);

impl Panel {
    pub(crate) fn queue_reader(self) -> Option<Reader> {
        let session = self.current.get()?;
        (!self.busy.get() && now() < session.expires).then(|| Reader(Rc::downgrade(&session)))
    }
}

impl Reader {
    pub(crate) fn current(&self, panel: Panel) -> bool {
        panel.queue_reader().is_some_and(|r| self.0.ptr_eq(&r.0))
    }

    pub(crate) fn remaining(&self) -> Duration {
        let Some(s) = self.0.upgrade() else {
            return Duration::ZERO;
        };
        Duration::from_secs(s.expires.saturating_sub(now()))
    }

    pub(crate) fn site(&self) -> Result<String> {
        Ok(self.0.upgrade().context("session ended")?.origin.clone())
    }

    pub(crate) async fn read(&self, queue: Queue) -> Result<u32> {
        let session = self.0.upgrade().context("session ended")?;
        ensure!(now() < session.expires);
        let path = match queue {
            Queue::Catalog => "grants",
            Queue::Paid => "streams",
        };
        let mut bytes = [0; 32];
        getrandom::getrandom(&mut bytes).map_err(|_| anyhow::anyhow!("no device entropy"))?;
        let query = CountRequest {
            count_nonce: URL_SAFE_NO_PAD.encode(bytes),
        };
        let hash = session_hash(&session.origin, &session.secret).context("session")?;
        let label = session_id(&session.origin, &hash).context("session")?;
        let request = HttpRequest::post(
            format!("{}/v1/{path}/next", session.origin),
            serde_json::to_vec(&query)?,
        )
        .header(
            "Authorization",
            format!("Bearer {}", session.secret.as_str()),
        );
        let (status, body) = send(request).await?;
        ensure!(status == 200 && now() < session.expires && body.starts_with('{'));
        let snapshot: Snapshot = serde_json::from_str(&body)?;
        ensure!(snapshot.matches(&session.id, &label, queue, &query));
        Ok(snapshot.waiting)
    }
}
