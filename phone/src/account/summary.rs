//! Read only queue sizes for the session that was active at the tap.
//! A stored reader cannot prolong a login or redirect its credentials.
use super::*;
use devkey_cloud::{
    grants::summary::{CountRequest, Entry, ListRequest, Position, Queue, Snapshot, Window},
    sessions::session_id,
};
use std::rc::Weak;

#[derive(Clone)]
pub(crate) struct Reader(Weak<Session>);

impl PartialEq for Reader {
    fn eq(&self, other: &Self) -> bool {
        self.0.ptr_eq(&other.0)
    }
}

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

    async fn request(&self, queue: Queue, body: Vec<u8>) -> Result<(String, String, String)> {
        let session = self.0.upgrade().context("session ended")?;
        ensure!(now() < session.expires);
        let path = match queue {
            Queue::Catalog => "grants",
            Queue::Paid => "streams",
        };
        let hash = session_hash(&session.origin, &session.secret).context("session")?;
        let label = session_id(&session.origin, &hash).context("session")?;
        let request = HttpRequest::post(format!("{}/v1/{path}/next", session.origin), body).header(
            "Authorization",
            format!("Bearer {}", session.secret.as_str()),
        );
        let (status, body) = send(request).await?;
        ensure!(status == 200 && now() < session.expires && body.starts_with('{'));
        Ok((session.id.clone(), label, body))
    }
    pub(crate) async fn read(&self, queue: Queue) -> Result<u32> {
        let query = CountRequest {
            count_nonce: nonce()?,
        };
        let (owner, label, body) = self.request(queue, serde_json::to_vec(&query)?).await?;
        let snapshot: Snapshot = serde_json::from_str(&body)?;
        ensure!(snapshot.matches(&owner, &label, queue, &query));
        Ok(snapshot.waiting)
    }
    pub(crate) async fn list(&self, queue: Queue, position: Position) -> Result<Window> {
        let query = ListRequest {
            list_nonce: nonce()?,
            position,
        };
        let (owner, label, body) = self.request(queue, serde_json::to_vec(&query)?).await?;
        let window: Window = serde_json::from_str(&body)?;
        let shape: serde_json::Value = serde_json::from_str(&body)?;
        ensure!(
            shape["position"].is_object()
                && shape["page"].is_object()
                && shape["page"]["entries"]
                    .as_array()
                    .is_some_and(|entries| entries.iter().all(serde_json::Value::is_object))
        );
        ensure!(window.matches(&query, &owner, &label, queue, now()));
        Ok(window)
    }
    pub(super) async fn history(
        &self,
        queue: Queue,
        before: u64,
    ) -> Result<devkey_cloud::grants::history::Page> {
        use devkey_cloud::grants::history::{Page, Query};
        let q = Query {
            history_nonce: nonce()?,
            before,
        };
        let (owner, label, body) = self.request(queue, serde_json::to_vec(&q)?).await?;
        let page = Page::parse(body.as_bytes()).context("invalid history")?;
        ensure!(page.matches(&q, queue, &owner, &label, now()));
        Ok(page)
    }
    pub(super) async fn unclaimed(
        &self,
        queue: Queue,
        position: Position,
    ) -> Result<devkey_cloud::grants::unclaimed::Page> {
        use devkey_cloud::grants::unclaimed::{Page, Query};
        let query = Query {
            unclaimed_nonce: nonce()?,
            position,
        };
        let (owner, label, body) = self.request(queue, serde_json::to_vec(&query)?).await?;
        let shape: serde_json::Value = serde_json::from_str(&body)?;
        ensure!(
            match queue {
                Queue::Catalog => shape["target"].is_object() && shape.get("queue").is_none(),
                Queue::Paid => shape.get("target").is_none() && shape["queue"] == "paid",
            } && shape["position"].is_object()
                && shape["entries"]
                    .as_array()
                    .is_some_and(|entries| entries.iter().all(serde_json::Value::is_object))
        );
        let page: Page = serde_json::from_str(&body)?;
        ensure!(page.matches(&query, queue, &self.site()?, &owner, &label, now()));
        Ok(page)
    }
    pub(crate) fn open(&self, panel: Panel, queue: Queue, entry: Entry) {
        if self.current(panel)
            && entry.current(now())
            && let Some(session) = self.0.upgrade()
        {
            panel.fetch_review(session, queue == Queue::Paid, grants::Source::Row(entry));
        }
    }
}
fn nonce() -> Result<String> {
    let mut bytes = [0; 32];
    getrandom::getrandom(&mut bytes).map_err(|_| anyhow::anyhow!("no device entropy"))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}
