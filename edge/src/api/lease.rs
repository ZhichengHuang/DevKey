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

enum Source {
    Snapshot(KvStore),
    Live(control::Control),
}
pub(super) struct Lease {
    source: Source,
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
            source: Source::Snapshot(store),
            route,
            token: Zeroizing::new(token.to_owned()),
            last_time: admitted,
            last_snapshot: first,
            end: end.min(admitted + limit),
        })
    }
    pub(super) async fn reviewed(
        env: &Env,
        route: Route,
        token: &str,
        model: &str,
    ) -> std::result::Result<Self, u16> {
        if !control::live(env)? {
            return Self::admit(env, route, token, 30000).await;
        }
        let start = clock();
        let live = control::Control::open(env, &route, model, token, start).await?;
        let end = expiry(token).ok_or(403u16)?.min(start + 30000);
        let now = clock();
        if now < start || now >= end {
            return Err(403);
        }
        Ok(Self {
            source: Source::Live(live),
            route,
            token: Zeroizing::new(token.into()),
            last_time: now,
            last_snapshot: 0,
            end,
        })
    }
    pub(super) async fn spend(&self, env: &Env, body: &str) -> std::result::Result<(), u16> {
        let (ticket, expires) = self
            .route
            .reviewed_ticket(&self.token, body)
            .ok_or(403u16)?;
        if let Source::Live(live) = &self.source {
            return live.query(&self.route, true).await.map(|_| ());
        }
        let spent=env.d1("REVIEW_SPENT").map_err(|_|503u16)?.prepare(
          "INSERT INTO review_spent(ticket,expires) SELECT ?1,?2 WHERE ?2>unixepoch() AND ?2<=unixepoch()+60 ON CONFLICT(ticket) DO NOTHING RETURNING ticket"
        ).bind(&[ticket.as_str().into(),(expires as f64).into()]).map_err(|_|503u16)?.first::<String>(Some("ticket")).await.map_err(|_|503u16)?;
        if spent.as_ref() != Some(&ticket) {
            return Err(403);
        }
        Ok(())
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
        let (snapshot, time) = match &self.source {
            Source::Snapshot(store) => {
                let (s, _, time) = authorize(store, &self.route, &self.token).await?;
                (s, time)
            }
            Source::Live(live) => {
                live.query(&self.route, false).await?;
                (0, clock())
            }
        };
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
