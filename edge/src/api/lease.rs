use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use std::future::Future;

pub(super) fn clock() -> u64 {
    Date::now().as_millis()
}
pub(super) async fn within<T>(ms: u64, task: impl Future<Output = T>) -> Option<T> {
    if ms == 0 {
        return None;
    }
    match select(
        Box::pin(task),
        Box::pin(Delay::from(Duration::from_millis(ms))),
    )
    .await
    {
        Either::Left((value, _)) => Some(value),
        Either::Right(_) => None,
    }
}
// Only use this to shorten waits, and only after authorize() verified sk1.
fn expiry(token: &str) -> Option<u64> {
    #[derive(serde::Deserialize)]
    struct Exp {
        exp: u64,
    }
    let body = URL_SAFE_NO_PAD.decode(token.split('.').nth(1)?).ok()?;
    serde_json::from_slice::<Exp>(&body)
        .ok()?
        .exp
        .checked_mul(1000)
}

pub(super) struct Lease {
    store: KvStore,
    route: Route,
    token: Zeroizing<String>,
    last_time: u64,
    last_snapshot: u64,
    end: u64,
}
impl Lease {
    pub(super) async fn admit(
        env: &Env,
        route: Route,
        token: &str,
        limit: u64,
    ) -> std::result::Result<Self, u16> {
        let store = env.kv("REVOCATIONS").map_err(|_| 503u16)?;
        let (first, _, admitted) = authorize(&store, &route, token).await?;
        let end = expiry(token).ok_or(403u16)?;
        Ok(Self {
            store,
            route,
            token: Zeroizing::new(token.to_owned()),
            last_time: admitted,
            last_snapshot: first,
            end: end.min(admitted + limit),
        })
    }
    pub(super) fn remaining(&self) -> u64 {
        let t = clock();
        if t < self.last_time {
            0
        } else {
            self.end.saturating_sub(t)
        }
    }
    pub(super) async fn check(&mut self) -> std::result::Result<(), u16> {
        if self.remaining() == 0 {
            return Err(403);
        }
        let (snapshot, _, time) = authorize(&self.store, &self.route, &self.token).await?;
        if snapshot < self.last_snapshot || time < self.last_time {
            return Err(503);
        }
        if time >= self.end {
            return Err(403);
        }
        self.last_time = time;
        self.last_snapshot = snapshot;
        Ok(())
    }
}
