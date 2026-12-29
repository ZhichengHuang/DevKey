use super::*;
use serde_json::{Value, json};
use std::{cell::Cell, future::pending};

const PIN: &str = "nr1-3429c5ae-8ff6-4dea-aea2-64a2b493fb36";
const OP: &str = "network.https";

fn round() -> Round<'static> {
    Round::new(OP, PIN, true).unwrap()
}
fn answer(until: u64) -> Value {
    json!({"result":{"operation":OP,"roundCheck":PIN,"preview":true,"networkConfirmed":true,"until":until}})
}

#[test]
fn strict_round_checks_bind_mode_pin_operation_and_first_deadline() {
    let mut r = round();
    let ok = answer(160);
    let bytes = serde_json::to_vec(&ok).unwrap();
    assert_eq!(r.verify(&bytes, 100, 60), Err(Stop::Deadline));
    assert_eq!(r.verify(&bytes, 100, 59), Ok(()));
    for (key, value) in [
        ("preview", json!(false)),
        ("operation", json!("network.http")),
        ("roundCheck", json!(format!("nr1-{}", crate::random()))),
        ("networkConfirmed", json!(false)),
        ("until", json!(161)),
        ("until", json!(159)),
        ("extra", json!("private")),
    ] {
        let mut bad = ok.clone();
        bad["result"][key] = value;
        assert_eq!(
            r.verify(&serde_json::to_vec(&bad).unwrap(), 101, 0),
            Err(Stop::Unconfirmed)
        );
    }
    for bad in [
        ok.to_string()
            .replace("\"until\":160", "\"until\":44,\"until\":160"),
        json!([ok["result"]]).to_string(),
        json!({"result":[OP,PIN,true,true,160]}).to_string(),
        json!({"error":"PRIVATE","result":ok["result"]}).to_string(),
    ] {
        assert_eq!(r.verify(bad.as_bytes(), 101, 0), Err(Stop::Unconfirmed));
    }
    assert_eq!(r.verify(&bytes, 160, 0), Err(Stop::Deadline));
    assert!(!valid_round(OP, "nr1-3429c5ae-8ff6-4dea-0ea2-64a2b493fb36"));
}

#[test]
fn clock_loss_or_suspend_invalidates_elapsed_time() {
    let s = |n, wall, sleep| Sample {
        elapsed: Duration::from_secs(n),
        wall,
        suspended: Duration::from_secs(sleep),
    };
    let first = s(103, 100, 8);
    assert_eq!(s(106, 104, 8).since(&first), Ok(Duration::from_secs(3)));
    for late in [
        s(102, 101, 8),
        s(104, 99, 8),
        s(104, 103, 8),
        s(108, 105, 12),
    ] {
        assert_eq!(late.since(&first), Err(Stop::ClockChanged));
    }
}

fn pair() -> (BufReader<UnixStream>, BufReader<UnixStream>) {
    let (a, b) = UnixStream::pair().unwrap();
    (BufReader::new(a), BufReader::new(b))
}

async fn respond(server: &mut BufReader<UnixStream>, message: Value) {
    let mut line = String::new();
    server.read_line(&mut line).await.unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&line).unwrap(),
        json!({
            "kind":"check-network-round","operation":OP,"roundCheck":PIN,"preview":true
        })
    );
    server
        .get_mut()
        .write_all(format!("{message}\n").as_bytes())
        .await
        .unwrap();
}

#[tokio::test]
async fn rejected_initial_sample_never_constructs_action_or_retries() {
    let (peer, mut server) = pair();
    let rejected = monitor(
        peer,
        round(),
        10,
        || -> std::future::Ready<Result<(), ()>> { panic!("started") },
    );
    let (result, _) = tokio::join!(rejected, respond(&mut server, json!({"error":"private"})));
    assert_eq!(result, Err(Failure::Before(Stop::Unconfirmed)));
    assert!(server.fill_buf().await.unwrap().is_empty());
    for seconds in [0, 300] {
        assert_eq!(
            run(
                Mode::Preview(Path::new("/missing")),
                OP,
                PIN,
                seconds,
                || async { Ok::<_, ()>(()) }
            )
            .await,
            Err(Failure::Before(Stop::InvalidInput))
        );
    }
}

#[tokio::test]
async fn incomplete_and_oversized_frames_cannot_start_a_test() {
    for mut bytes in [
        answer(now() + 60).to_string().into_bytes(),
        vec![b' '; MAX_REPLY as usize],
        vec![0xff, b'\n'],
    ] {
        let (peer, mut server) = pair();
        let denied = monitor(
            peer,
            round(),
            5,
            || -> std::future::Ready<Result<(), ()>> { panic!("started") },
        );
        let (result, _) = tokio::join!(denied, async {
            let mut line = String::new();
            server.read_line(&mut line).await.unwrap();
            if bytes.len() == MAX_REPLY as usize {
                bytes.extend_from_slice(b"{}\n");
            }
            server.get_mut().write_all(&bytes).await.unwrap();
            server.get_mut().shutdown().await.unwrap();
        });
        assert!(matches!(result, Err(Failure::Before(_))));
    }
}

#[tokio::test]
async fn revoked_round_drops_pending_future_without_replaying() {
    let started = Cell::new(0);
    let dropped = Cell::new(false);
    struct Guard<'a>(&'a Cell<bool>);
    impl Drop for Guard<'_> {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }
    let (peer, mut server) = pair();
    let task = monitor(peer, round(), 10, || async {
        started.set(started.get() + 1);
        let _guard = Guard(&dropped);
        pending::<Result<(), ()>>().await
    });
    let (result, _) = tokio::join!(task, async {
        respond(&mut server, answer(now() + 60)).await;
        respond(&mut server, json!({"error":"private refusal"})).await;
    });
    assert_eq!(result, Err(Failure::During(Stop::Unconfirmed)));
    assert!(dropped.get());
    assert_eq!(started.get(), 1);
    assert!(server.fill_buf().await.unwrap().is_empty());
}

#[tokio::test]
async fn successful_action_requires_a_distinct_final_readback() {
    for accepted in [false, true] {
        let (peer, mut server) = pair();
        let done = Cell::new(false);
        let task = monitor(peer, round(), 10, || async {
            done.set(true);
            Ok::<_, ()>(55)
        });
        let (result, _) = tokio::join!(task, async {
            let answer = answer(now() + 60);
            respond(&mut server, answer.clone()).await;
            let last = if accepted {
                answer
            } else {
                json!({"error":"lost"})
            };
            respond(&mut server, last).await;
            assert!(done.get());
        });
        assert_eq!(
            result,
            if accepted {
                Ok(55)
            } else {
                Err(Failure::After(Stop::Unconfirmed))
            }
        );
    }
}

#[tokio::test]
async fn dropped_service_and_budget_exhaustion_never_report_success() {
    let (peer, mut server) = pair();
    let (go, wait) = tokio::sync::oneshot::channel();
    let task = monitor(peer, round(), 10, || async {
        go.send(()).unwrap();
        pending::<Result<(), ()>>().await
    });
    let (result, _) = tokio::join!(task, async move {
        respond(&mut server, answer(now() + 60)).await;
        wait.await.unwrap();
        drop(server);
    });
    assert_eq!(result, Err(Failure::During(Stop::Unavailable)));
    let (peer, mut server) = pair();
    let task = monitor(peer, round(), 1, pending::<Result<(), ()>>);
    let (result, _) = tokio::join!(task, respond(&mut server, answer(now() + 60)));
    assert_eq!(result, Err(Failure::During(Stop::Deadline)));
    let (peer, mut server) = pair();
    let task = monitor(peer, round(), 5, || async { Err::<(), _>("test failed") });
    let (result, _) = tokio::join!(task, respond(&mut server, answer(now() + 60)));
    assert_eq!(result, Err(Failure::Action("test failed")));
}

#[tokio::test]
async fn action_cannot_advance_during_an_unconfirmed_readback() {
    let (peer, mut server) = pair();
    let (go, ready) = tokio::sync::oneshot::channel();
    let advanced = Cell::new(false);
    let task = monitor(peer, round(), 10, || async {
        ready.await.unwrap();
        advanced.set(true);
        Ok::<_, ()>(())
    });
    let (result, _) = tokio::join!(task, async {
        respond(&mut server, answer(now() + 60)).await;
        let mut request = String::new();
        server.read_line(&mut request).await.unwrap();
        go.send(()).unwrap();
        tokio::task::yield_now().await;
        server
            .get_mut()
            .write_all(b"{\"error\":\"revoked\"}\n")
            .await
            .unwrap();
    });
    assert_eq!(result, Err(Failure::During(Stop::Unconfirmed)));
    assert!(!advanced.get());
}

#[tokio::test]
async fn monitor_samples_a_long_step_then_checks_again_after_completion() {
    let (peer, mut server) = pair();
    let (go, ready) = tokio::sync::oneshot::channel();
    let step = monitor(peer, round(), 10, || async {
        ready.await.unwrap();
        Ok::<_, ()>(123)
    });
    let (result, _) = tokio::join!(step, async {
        let until = now() + 60;
        respond(&mut server, answer(until)).await;
        respond(&mut server, answer(until)).await;
        go.send(()).unwrap();
        respond(&mut server, answer(until)).await;
    });
    assert_eq!(result, Ok(123));
    assert!(server.fill_buf().await.unwrap().is_empty());
}
