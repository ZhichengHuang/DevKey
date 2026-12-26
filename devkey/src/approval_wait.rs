//! A single bounded, read-only MCP call in place of repeated agent turns.
//! No lock is held while waiting for the phone or the watchdog.
use anyhow::{Context, Result, ensure};
use devkey::{Handler, Manager, now};
use serde_json::Value;
use std::time::Duration;
use tokio::{
    sync::Mutex,
    time::{Instant, sleep_until, timeout_at},
};

const STEP: Duration = Duration::from_millis(500);
pub const DEFAULT_SECONDS: u64 = 15;
pub const TICKET_DEFAULT_SECONDS: u64 = 25;
pub const MAX_SECONDS: u64 = 50;

fn options(args: &Value) -> Result<(Value, Duration)> {
    parse(args, "id", DEFAULT_SECONDS)
}

fn parse(args: &Value, key: &str, default: u64) -> Result<(Value, Duration)> {
    let mut status = args.clone();
    let fields = status.as_object_mut().context("expected object")?;
    let seconds = match fields.remove("seconds") {
        Some(n) => n
            .as_u64()
            .filter(|n| *n <= MAX_SECONDS)
            .context("invalid wait duration")?,
        None => default,
    };
    ensure!(
        fields.len() == 1 && fields.get(key).is_some_and(Value::is_string),
        "invalid arguments"
    );
    Ok((status, Duration::from_secs(seconds)))
}

pub async fn wait<H: Handler>(
    authority: &Mutex<Manager<H>>,
    session: &str,
    args: &Value,
) -> Result<Value> {
    let (status, window) = options(args)?;
    observe(authority, session, &status, window, STEP).await
}

pub async fn wait_ticket<H: Handler>(
    authority: &Mutex<Manager<H>>,
    session: &str,
    args: &Value,
) -> Result<Value> {
    let (status, window) = parse(args, "ticket", TICKET_DEFAULT_SECONDS)?;
    observe(authority, session, &status, window, STEP).await
}

async fn observe<H: Handler>(
    authority: &Mutex<Manager<H>>,
    session: &str,
    args: &Value,
    window: Duration,
    step: Duration,
) -> Result<Value> {
    poll(authority, window, step, |manager| {
        if let Some(ticket) = args["ticket"].as_str() {
            manager.ticket_status(session, ticket, now())
        } else {
            manager.local(session, "mac_status", args.clone(), now())
        }
    })
    .await
}

pub async fn wait_grant<H: Handler>(
    authority: &Mutex<Manager<H>>,
    session: &str,
    resource: &Value,
    args: &Value,
) -> Result<Value> {
    let (status, window) = parse(args, "ticket", TICKET_DEFAULT_SECONDS)?;
    poll(authority, window, STEP, |manager| {
        manager.grant_profile_tool(session, resource, "wait_for_approval", &status, now())
    })
    .await
}

async fn poll<H: Handler>(
    authority: &Mutex<Manager<H>>,
    window: Duration,
    step: Duration,
    read: impl Fn(&mut Manager<H>) -> Result<Value>,
) -> Result<Value> {
    let deadline = Instant::now() + window;
    loop {
        // Reuse the authority's exact argument, session and state checks,
        // including clock rollback, sleep, expiry and emergency stop.
        let grant = {
            let busy = "authority busy, check the same request";
            let mut manager = if Instant::now() >= deadline {
                authority.try_lock().context(busy)?
            } else {
                timeout_at(deadline, authority.lock()).await.context(busy)?
            };
            read(&mut manager)?
        };
        if !matches!(grant["state"].as_str(), Some("waiting" | "pending"))
            || Instant::now() >= deadline
        {
            return Ok(grant);
        }
        // Include a final read at the boundary, without extending the wait.
        sleep_until(deadline.min(Instant::now() + step)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use devkey::{Config, random};
    use p256::ecdsa::SigningKey;
    use serde_json::json;

    struct Preview;
    impl Handler for Preview {
        fn record(&mut self, _: u64, _: &str, _: &str) -> Result<()> {
            Ok(())
        }
        fn restart(&mut self) -> Result<()> {
            panic!("wait must not execute")
        }
    }
    fn pending() -> (Mutex<Manager<Preview>>, Value) {
        let key = |n| {
            STANDARD.encode(
                SigningKey::from_slice(&[n; 32])
                    .unwrap()
                    .verifying_key()
                    .to_encoded_point(false)
                    .as_bytes(),
            )
        };
        let mut manager = Manager::new(
            Config {
                mac: random(),
                uid: 501,
                project: "Test".into(),
                service: "preview".into(),
                reader: key(1),
                approver: key(2),
            },
            Preview,
            false,
        )
        .unwrap();
        let request = manager
            .local("caller", "mac_request", json!({"reason":"build"}), now())
            .unwrap();
        (Mutex::new(manager), request)
    }

    #[tokio::test]
    async fn ticket_wait_is_bounded_session_scoped_and_cancellable() {
        let (m, req) = pending();
        let reply = m
            .lock()
            .await
            .local(
                "caller",
                "request_capability",
                json!({"capability":"service.restart","why":"build"}),
                now(),
            )
            .unwrap();
        let ticket = &reply["ticket"];
        let poll = json!({"ticket":ticket,"seconds":0});
        assert_eq!(
            parse(&json!({"ticket":ticket}), "ticket", TICKET_DEFAULT_SECONDS)
                .unwrap()
                .1,
            Duration::from_secs(25)
        );
        assert_eq!(wait_ticket(&m, "caller", &poll).await.unwrap(), reply);
        assert!(wait_ticket(&m, "other", &poll).await.is_err());
        assert!(wait(&m, "caller", &poll).await.is_err());
        for bad in [
            json!({"ticket":ticket,"seconds":51}),
            json!({"ticket":ticket,"seconds":-1}),
            json!({"ticket":ticket,"seconds":"0"}),
            json!({"ticket":ticket,"session":"caller"}),
            json!({"id":req["scope"]["id"]}),
        ] {
            assert!(wait_ticket(&m, "caller", &bad).await.is_err());
        }
        let query = json!({"ticket":ticket,"seconds":50});
        assert!(
            tokio::time::timeout(Duration::from_millis(20), wait_ticket(&m, "caller", &query))
                .await
                .is_err()
        );
        assert_eq!(m.try_lock().unwrap().snapshot()["grants"], json!([req]));
        m.lock().await.finish("caller");
        assert!(wait_ticket(&m, "caller", &poll).await.is_err());
    }

    #[tokio::test]
    async fn optional_seconds_are_bounded_and_zero_queries_once() {
        let (m, req) = pending();
        let id = &req["scope"]["id"];
        let args = json!({"id":id});
        assert_eq!(
            options(&args).unwrap(),
            (args.clone(), Duration::from_secs(15))
        );
        assert_eq!(
            options(&json!({"id":id,"seconds":50})).unwrap(),
            (args, Duration::from_secs(50))
        );
        for bad in [
            json!(51),
            json!(-1),
            json!("2"),
            json!(0.5),
            json!(null),
            json!(true),
        ] {
            assert!(options(&json!({"id":id,"seconds":bad})).is_err());
        }
        assert!(options(&json!({"seconds":5})).is_err());
        assert!(options(&json!({"id":id,"seconds":5,"extra":true})).is_err());
        let poll = json!({"id":id,"seconds":0});
        assert_eq!(wait(&m, "caller", &poll).await.unwrap(), req);
        assert!(wait(&m, "other", &poll).await.is_err());
        let guard = m.lock().await;
        assert!(wait(&m, "caller", &poll).await.is_err());
        assert_eq!(guard.snapshot()["grants"], json!([req]));
    }

    #[tokio::test]
    async fn window_ends_without_renewal_or_cross_session_reads() {
        let (m, request) = pending();
        let args = json!({"id":request["scope"]["id"]});
        assert!(wait(&m, "other", &args).await.is_err());
        assert!(wait(&m, "caller", &json!({})).await.is_err());
        let slice = Duration::from_millis(30);
        let start = Instant::now();
        let reply = observe(&m, "caller", &args, slice, Duration::from_millis(5))
            .await
            .unwrap();
        assert!(start.elapsed() >= slice);
        assert_eq!(reply, request);
        assert_eq!(m.lock().await.snapshot()["grants"], json!([request]));
    }

    #[tokio::test]
    async fn waits_release_authority_and_fail_closed_on_stop_or_finish() {
        for stop in [true, false] {
            let (m, request) = pending();
            let args = json!({"id":request["scope"]["id"]});
            let mut pending = std::pin::pin!(observe(
                &m,
                "caller",
                &args,
                Duration::from_millis(25),
                STEP
            ));
            // First poll must have read the waiting grant and released the lock.
            tokio::select! {
                biased;
                _=&mut pending=>panic!("returned before any decision"),
                _=std::future::ready(())=>{}
            }
            {
                let mut guard = m.try_lock().unwrap();
                if stop {
                    guard.stop()
                } else {
                    guard.finish("caller")
                }
            }
            assert!(pending.await.is_err());
        }
    }

    #[tokio::test]
    async fn busy_authority_and_cancelled_wait_never_reissue() {
        let (m, request) = pending();
        let args = json!({"id":request["scope"]["id"]});
        let held = m.lock().await;
        assert!(
            observe(&m, "caller", &args, Duration::from_millis(10), STEP)
                .await
                .is_err()
        );
        drop(held);
        assert!(
            tokio::time::timeout(Duration::from_millis(20), wait(&m, "caller", &args))
                .await
                .is_err()
        );
        let mut guard = m.try_lock().unwrap();
        assert_eq!(
            guard.local("caller", "mac_status", args, now()).unwrap(),
            request
        );
        assert_eq!(guard.snapshot()["grants"], json!([request]));
    }
}
