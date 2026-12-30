use super::*;
use serde_json::{Value, json};
use std::{cell::Cell, future::pending, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const FIRST: &str = "firstCheck";
const OK: &str = "sampled";

fn screen(tag: &str) -> Value {
    let mut value = json!({"screen":"noLockSignal","interval":tag,
        "lockObserved":false,"uiTested":false,"resumeAllowed":false});
    match tag {
        "locked" | "unknown" => value["screen"] = json!(tag),
        "firstLocked" | "sampledLocked" | "gapLocked" => {
            value["screen"] = json!("locked");
            value["interval"] = json!(match tag {
                "firstLocked" => FIRST,
                "sampledLocked" => OK,
                _ => "interrupted",
            });
        }
        "firstStale" | "past" => {
            value["interval"] = json!(if tag == "firstStale" { FIRST } else { OK });
            value["lockObserved"] = json!(true);
        }
        "transient" => value["lockObserved"] = json!(true),
        "unsafe" => value["resumeAllowed"] = json!(true),
        "legacy" => {
            value.as_object_mut().unwrap().remove("interval");
        }
        _ => {}
    }
    value
}

async fn answer(pipe: &mut (impl tokio::io::AsyncWrite + Unpin), id: u64, result: Value) {
    let msg = json!({"jsonrpc":"2.0","id":id,"result":result});
    pipe.write_all(format!("{msg}\n").as_bytes()).await.unwrap();
}

fn host(tags: &[&'static str]) -> Observer {
    delayed(tags, 0)
}

fn delayed(tags: &[&'static str], handshake_ms: u64) -> Observer {
    let (obs, pipe) = observer::pipe();
    let tags = tags.to_vec();
    tokio::spawn(async move {
        let (mut input, mut output) = tokio::io::split(pipe);
        let mut lines = BufReader::new(&mut input).lines();
        let mut id = 0;
        let mut tags = tags.into_iter();
        while let Some(line) = lines.next_line().await.unwrap() {
            let msg: Value = serde_json::from_str(&line).unwrap();
            if msg["method"] == "notifications/initialized" {
                continue;
            }
            id += 1;
            assert_eq!(msg["id"], id);
            let pipe = &mut output;
            if id == 1 {
                assert_eq!(msg["method"], "initialize");
                if handshake_ms != 0 {
                    tokio::time::sleep(Duration::from_millis(handshake_ms)).await;
                }
                answer(
                    pipe,
                    id,
                    json!({"serverInfo":{"name":"devkey-desktop"},
                    "capabilities":{"tools":{}},"protocolVersion":"2025-06-18"}),
                )
                .await;
                continue;
            }
            assert_eq!(msg["method"], "tools/call");
            assert_eq!(
                msg["params"],
                json!({"name":"get_screen_status","arguments":{}})
            );
            let Some(tag) = tags.next() else {
                break;
            };
            match tag {
                "stall" => pending::<()>().await,
                "end" => break,
                "partial" => {
                    pipe.write_all(b"{").await.unwrap();
                    break;
                }
                "oversize" => {
                    pipe.write_all(&[b' '; 4100]).await.unwrap();
                    break;
                }
                "private" => {
                    pipe.write_all(b"PRIVATE_CANARY\n").await.unwrap();
                    break;
                }
                _ => {}
            }
            let tag = if tag == "slowFirst" {
                tokio::time::sleep(Duration::from_millis(1750)).await;
                FIRST
            } else if tag == "delayedSample" {
                tokio::time::sleep(Duration::from_millis(750)).await;
                OK
            } else if tag == "slowSample" {
                tokio::time::sleep(Duration::from_millis(400)).await;
                OK
            } else {
                tag
            };
            let snap = screen(tag);
            let text = if tag == "conflict" {
                screen("locked")
            } else {
                snap.clone()
            };
            answer(
                pipe,
                if tag == "wrongId" { id - 1 } else { id },
                json!({"isError":tag=="error","content":[{"type":"text","text":text.to_string()}],
                "structuredContent":snap}),
            )
            .await;
        }
    });
    obs
}

async fn no_op() -> Result<(), ()> {
    Ok(())
}

#[tokio::test]
async fn both_observers_are_checked_before_and_after_each_action() {
    let tags = [FIRST, OK, OK, OK, OK];
    let mut run = Run::start(host(&tags), Some(host(&tags))).await.unwrap();
    assert_eq!(run.step(|| async { Ok::<_, ()>(42) }).await, Ok(42));
    run.step(no_op).await.unwrap();
    assert_eq!(run.completed(), 2);
    assert!(matches!(run.step(no_op).await, Err(StepError::Before(_))));
    assert_eq!(run.completed(), 2);
}

#[tokio::test]
async fn lock_between_steps_stops_before_creating_the_future() {
    for (tag, reason) in [
        ("locked", Reason::Locked),
        ("transient", Reason::PreviouslyLocked),
        ("unknown", Reason::Unknown),
        ("end", Reason::Disconnected),
        ("expired", Reason::CoverageLost),
        ("interrupted", Reason::CoverageLost),
        (FIRST, Reason::CoverageLost),
    ] {
        let mut run = Run::start(
            host(&[FIRST, OK, OK, OK]),
            Some(host(&[FIRST, OK, OK, tag])),
        )
        .await
        .unwrap();
        run.step(no_op).await.unwrap();
        let never = || -> std::future::Ready<Result<(), ()>> { panic!("action should not start") };
        assert_eq!(
            run.step(never).await,
            Err(StepError::Before(Stop {
                side: Side::Second,
                reason
            }))
        );
        assert_eq!(run.step(never).await, Err(StepError::Ended));
        assert_eq!(run.completed(), 1);
    }
}

#[tokio::test]
async fn post_check_does_not_confirm_or_replay_the_last_action() {
    let mut run = Run::start(host(&[FIRST, OK, "locked"]), None)
        .await
        .unwrap();
    let n = Cell::new(0);
    let action = || {
        n.set(n.get() + 1);
        no_op()
    };
    assert_eq!(
        run.step(action).await,
        Err(StepError::After(Stop {
            side: Side::Local,
            reason: Reason::Locked
        }))
    );
    assert_eq!(run.step(action).await, Err(StepError::Ended));
    assert_eq!(n.get(), 1);
    assert_eq!(run.completed(), 0);
}

#[tokio::test]
async fn reject_malformed_stale_and_contradictory_observations() {
    for tag in [
        "wrongId", "unsafe", "legacy", "oversize", "conflict", "partial", "private",
    ] {
        let stop = Run::start(host(&[tag]), None).await.err().unwrap();
        assert_eq!(stop.reason, Reason::InvalidReply, "{tag}");
        assert!(!format!("{stop:?}").contains("PRIVATE_CANARY"));
    }
    for (tag, reason) in [
        (OK, Reason::CoverageLost),
        ("locked", Reason::Locked),
        ("error", Reason::Unavailable),
        ("end", Reason::Disconnected),
    ] {
        assert_eq!(
            Run::start(host(&[tag]), None).await.err().unwrap().reason,
            reason
        );
    }
}

#[tokio::test(start_paused = true)]
async fn timeout_stops_the_pair_and_a_lock_does_not_wait_for_a_stalled_peer() {
    let mut run = Run::start(host(&[FIRST, "stall"]), Some(host(&[FIRST, "locked"])))
        .await
        .unwrap();
    assert_eq!(
        run.step(no_op).await,
        Err(StepError::Before(Stop {
            side: Side::Second,
            reason: Reason::Locked
        }))
    );
    let mut run = Run::start(host(&[FIRST, "stall"]), None).await.unwrap();
    assert_eq!(
        run.step(no_op).await,
        Err(StepError::Before(Stop {
            side: Side::Local,
            reason: Reason::Timeout
        }))
    );
    assert_eq!(run.step(no_op).await, Err(StepError::Ended));
    assert_eq!(
        Run::start(host(&["stall"]), None)
            .await
            .err()
            .unwrap()
            .reason,
        Reason::Timeout
    );
}

#[tokio::test(start_paused = true)]
async fn action_failures_and_cancellation_permanently_end_the_run() {
    let mut run = Run::start(host(&[FIRST, OK]), None).await.unwrap();
    assert_eq!(
        run.step(|| async { Err::<(), _>(12) }).await,
        Err(StepError::Action(12))
    );
    assert_eq!(run.step(no_op).await, Err(StepError::Ended));
    for tags in [&[FIRST, "stall"][..], &[FIRST, OK], &[FIRST, OK, "stall"]] {
        let mut run = Run::start(host(tags), None).await.unwrap();
        let step = run.step(|| async {
            if tags == [FIRST, OK] {
                pending::<()>().await;
            }
            Ok::<(), ()>(())
        });
        assert!(
            tokio::time::timeout(Duration::from_millis(50), step)
                .await
                .is_err()
        );
        assert_eq!(run.step(no_op).await, Err(StepError::Ended));
        assert_eq!(run.completed(), 0);
    }
}

#[tokio::test]
#[ignore = "requires the separately built lock observer"]
async fn two_local_helpers_use_only_the_screen_watch_protocol() {
    let path = std::path::PathBuf::from(std::env::var_os("DEVKEY_CHECK_OBSERVER").unwrap());
    assert!(Observer::local(std::path::Path::new("relative")).is_err());
    let helper = || Observer::local(&path).unwrap();
    let result = Run::start(helper(), Some(helper())).await;
    #[cfg(not(target_os = "macos"))]
    assert!(matches!(
        result,
        Err(Stop {
            reason: Reason::Unavailable,
            ..
        })
    ));
    match result {
        Ok(mut run) => {
            match run.step(no_op).await {
                Ok(()) => assert_eq!(run.completed(), 1),
                Err(StepError::Before(stop) | StepError::After(stop)) => check_console(stop),
                _ => panic!("unexpected callback result"),
            }
            println!(
                "Two local helper processes, verified boundaries {}",
                run.completed()
            );
        }
        Err(stop) => check_console(stop),
    }
}
fn check_console(stop: Stop) {
    assert!(
        matches!(
            stop.reason,
            Reason::Locked
                | Reason::PreviouslyLocked
                | Reason::Unknown
                | Reason::CoverageLost
                | Reason::Unavailable
        ),
        "{stop:?}"
    );
    println!(
        "Two local helper processes stopped at {:?} {:?}",
        stop.side, stop.reason
    );
}

#[tokio::test(start_paused = true)]
async fn wait_tracks_both_macs_and_resets_after_a_transient_lock() {
    use Signal::*;
    // Local clears first. Second remains locked. Then local locks and
    // clears entirely between requests, so the first clear streak is void.
    let local = host(&[
        "firstLocked",
        "past",
        OK,
        OK,
        OK,
        OK,
        "past",
        OK,
        OK,
        OK,
        OK,
        OK,
    ]);
    let second = host(&[
        "firstLocked",
        "sampledLocked",
        "sampledLocked",
        "past",
        OK,
        OK,
        OK,
        OK,
        OK,
        OK,
        OK,
        OK,
    ]);
    let mut events = Vec::new();
    let start = tokio::time::Instant::now();
    let result = wait_for_review(local, Some(second), |s| {
        events.push((s.local, s.second.unwrap()))
    })
    .await;
    assert_eq!(result, Ok(()));
    assert_eq!(start.elapsed(), Duration::from_millis(5500));
    assert_eq!(
        events,
        [
            (Locked, Locked),
            (PreviouslyLocked, Locked),
            (NoLockSignal, Locked),
            (NoLockSignal, PreviouslyLocked),
            (NoLockSignal, NoLockSignal),
            (PreviouslyLocked, NoLockSignal),
            (NoLockSignal, NoLockSignal),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn wait_handles_one_locked_peer_and_requires_a_real_initial_lock() {
    let idle = || host(&[FIRST, OK, OK, OK, OK, OK, OK]);
    let busy = || host(&["firstLocked", "past", OK, OK, OK, OK, OK]);
    for (local, second, two) in [
        (busy(), None, false),
        (idle(), Some(busy()), true),
        (busy(), Some(idle()), true),
    ] {
        let mut n = 0;
        wait_for_review(local, second, |s| {
            assert_eq!(s.second.is_some(), two);
            n += 1;
        })
        .await
        .unwrap();
        assert_eq!(n, 3);
    }
    assert_eq!(
        wait_for_review(idle(), Some(idle()), |_| panic!("no initial lock")).await,
        Err(WaitError::NoInitialLock)
    );
    for (tag, reason) in [
        ("unknown", Reason::Unknown),
        ("firstStale", Reason::InvalidReply),
        ("sampledLocked", Reason::CoverageLost),
        ("gapLocked", Reason::CoverageLost),
    ] {
        assert_eq!(
            wait_for_review(busy(), Some(host(&[tag])), |_| panic!("bad initial state")).await,
            Err(WaitError::Observer(Stop {
                side: Side::Second,
                reason
            }))
        );
    }
}

#[tokio::test(start_paused = true)]
async fn wait_stops_on_lost_coverage_without_falling_back_to_one_mac() {
    for (tag, reason) in [
        ("gapLocked", Reason::CoverageLost),
        ("expired", Reason::CoverageLost),
        (FIRST, Reason::CoverageLost),
        ("unknown", Reason::Unknown),
        ("end", Reason::Disconnected),
        ("error", Reason::Unavailable),
        ("unsafe", Reason::InvalidReply),
        ("conflict", Reason::InvalidReply),
        ("legacy", Reason::InvalidReply),
        ("private", Reason::InvalidReply),
    ] {
        let result = wait_for_review(
            host(&["firstLocked", "past", OK, OK, OK, OK, OK]),
            Some(host(&[FIRST, OK, OK, OK, OK, OK, tag])),
            |_| {},
        )
        .await;
        assert_eq!(
            result,
            Err(WaitError::Observer(Stop {
                side: Side::Second,
                reason
            })),
            "{tag}"
        );
    }
    assert_eq!(
        wait_for_review(host(&["firstLocked", "stall"]), None, |_| {}).await,
        Err(WaitError::Interrupted)
    );
}

#[tokio::test(start_paused = true)]
async fn wait_deadline_is_shared_and_not_extended_by_status_changes() {
    let mut tags = vec!["firstLocked"];
    tags.extend(["sampledLocked", "past", OK].into_iter().cycle().take(250));
    let start = tokio::time::Instant::now();
    assert_eq!(
        wait_for_review(host(&tags), Some(host(&tags)), |_| {}).await,
        Err(WaitError::Timeout)
    );
    assert_eq!(start.elapsed(), Duration::from_secs(120));
}

#[tokio::test(start_paused = true)]
async fn monitor_requires_a_complete_interval_and_reports_either_lock_without_peer_delay() {
    for (tag, reason, side) in [
        ("sampledLocked", Reason::Locked, Side::Local),
        ("past", Reason::PreviouslyLocked, Side::Second),
    ] {
        let active = host(&[FIRST, OK, OK, tag]);
        let delayed = host(&[FIRST, OK, OK, "stall"]);
        let (a, b) = if side == Side::Local {
            (active, delayed)
        } else {
            (delayed, active)
        };
        let start = tokio::time::Instant::now();
        let mut ticks = Vec::new();
        let end = watch_for_interruption(a, Some(b), || ticks.push(start.elapsed())).await;
        assert_eq!(end, WatchEnd::Observer(Stop { side, reason }));
        assert_eq!(ticks, [Duration::from_millis(500), Duration::from_secs(1)]);
        assert_eq!(start.elapsed(), Duration::from_millis(1500));
    }
    let end = watch_for_interruption(host(&["stall"]), Some(host(&["firstLocked"])), || {
        panic!("unexpected heartbeat")
    })
    .await;
    assert_eq!(
        end,
        WatchEnd::Observer(Stop {
            side: Side::Second,
            reason: Reason::Locked
        })
    );
}

#[tokio::test(start_paused = true)]
async fn monitor_rejects_gaps_and_invalid_peers_before_any_heartbeat() {
    for (tags, reason) in [
        (vec![FIRST, "gapLocked"], Reason::CoverageLost),
        (vec![FIRST, "end"], Reason::Disconnected),
        (vec![FIRST, "unsafe"], Reason::InvalidReply),
        (vec![FIRST, "private"], Reason::InvalidReply),
        (vec![FIRST, "unknown"], Reason::Unknown),
        (vec!["firstStale"], Reason::InvalidReply),
        (vec![FIRST, FIRST], Reason::CoverageLost),
    ] {
        let end = watch_for_interruption(host(&[FIRST, OK]), Some(host(&tags)), || {
            panic!("unexpected heartbeat")
        })
        .await;
        assert_eq!(
            end,
            WatchEnd::Observer(Stop {
                side: Side::Second,
                reason
            }),
            "{tags:?}"
        );
    }
    assert_eq!(
        watch_for_interruption(host(&[FIRST, OK, "stall"]), None, || {}).await,
        WatchEnd::Interrupted
    );
}

#[tokio::test(start_paused = true)]
async fn monitor_never_extends_the_shared_deadline() {
    let mut tags = vec![OK; 245];
    tags[0] = FIRST;
    let start = tokio::time::Instant::now();
    let mut beats = 0;
    let end = watch_for_interruption(host(&tags), Some(host(&tags)), || beats += 1).await;
    assert_eq!(end, WatchEnd::Timeout);
    assert_eq!(start.elapsed(), Duration::from_secs(120));
    assert_eq!(beats, 239);
}

#[tokio::test(start_paused = true)]
async fn monitor_stops_at_the_gap_limit_and_cancellation_closes_both_pipes() {
    let start = tokio::time::Instant::now();
    let end = watch_for_interruption(
        host(&[FIRST, "stall"]),
        Some(host(&[FIRST, OK, OK, OK, OK])),
        || panic!("missing coverage"),
    )
    .await;
    assert_eq!(end, WatchEnd::Interrupted);
    assert_eq!(start.elapsed(), Duration::from_secs(2));

    let (a, mut peer_a) = observer::pipe();
    let (b, mut peer_b) = observer::pipe();
    assert!(
        tokio::time::timeout(
            Duration::from_millis(25),
            watch_for_interruption(a, Some(b), || panic!("handshake incomplete"))
        )
        .await
        .is_err()
    );
    for peer in [&mut peer_a, &mut peer_b] {
        let mut lines = BufReader::new(peer).lines();
        let first = lines.next_line().await.unwrap().unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&first).unwrap()["method"],
            "initialize"
        );
        assert!(lines.next_line().await.unwrap().is_none());
    }
}

#[tokio::test(start_paused = true)]
async fn startup_observes_either_mac_before_the_other_handshake_finishes() {
    for (tag, reason) in [
        ("sampledLocked", Reason::Locked),
        ("past", Reason::PreviouslyLocked),
        ("interrupted", Reason::CoverageLost),
        ("end", Reason::Disconnected),
        ("private", Reason::InvalidReply),
    ] {
        for side in [Side::Local, Side::Second] {
            let fast = host(&[FIRST, OK, tag]);
            let slow = delayed(&[FIRST], 8000);
            let (a, b) = if side == Side::Local {
                (fast, slow)
            } else {
                (slow, fast)
            };
            let start = tokio::time::Instant::now();
            let end = watch_for_interruption(a, Some(b), || panic!("premature heartbeat")).await;
            assert_eq!(end, WatchEnd::Observer(Stop { side, reason }));
            assert_eq!(start.elapsed(), Duration::from_secs(1));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn startup_history_retains_only_complete_joint_readings_without_starting_a_wait() {
    for local_first in [true, false] {
        for tags in [[FIRST, "past", OK], ["firstLocked", OK, OK]] {
            let fast = host(&tags);
            let slow = delayed(&[FIRST], 1250);
            let (a, b) = if local_first {
                (fast, slow)
            } else {
                (slow, fast)
            };
            let report = wait_for_review_report(a, Some(b), |_| panic!("not a current lock")).await;
            assert_eq!(report.outcome, Err(WaitError::NoInitialLock));
            assert!(report.history.is_none());
            let history = report.cleared_during_startup().unwrap();
            assert_eq!(
                history.local,
                if local_first {
                    Signal::PreviouslyLocked
                } else {
                    Signal::NoLockSignal
                }
            );
            assert_eq!(
                history.second,
                Some(if local_first {
                    Signal::NoLockSignal
                } else {
                    Signal::PreviouslyLocked
                })
            );
        }
    }
    let report = wait_for_review_report(
        host(&["firstLocked", OK, OK]),
        Some(delayed(&["private"], 1250)),
        |_| panic!("incomplete join"),
    )
    .await;
    assert!(matches!(
        report.outcome,
        Err(WaitError::Observer(Stop {
            side: Side::Second,
            ..
        }))
    ));
    assert!(report.initial.is_none());
    assert!(report.history.is_none());
}

#[tokio::test(start_paused = true)]
async fn wait_counts_a_relock_within_an_unchanged_round_on_either_mac() {
    for local_first in [true, false] {
        for between in [OK, "past", "sampledLocked"] {
            // Both complete rounds report the same locked side. Only one
            // case contains a full clear interval inside the second round.
            let fast = host(&["firstLocked", between, "sampledLocked", "end"]);
            let slow = host(&[FIRST, "delayedSample", "end"]);
            let (a, b) = if local_first {
                (fast, slow)
            } else {
                (slow, fast)
            };
            let mut changes = 0;
            let report = wait_for_review_report(a, Some(b), |_| changes += 1).await;
            assert!(matches!(
                report.outcome,
                Err(WaitError::Observer(Stop {
                    reason: Reason::Disconnected,
                    ..
                }))
            ));
            assert_eq!(changes, 1);
            let history = report.history.unwrap();
            let (local, second) = (history.local, history.second.unwrap());
            let (fast, slow) = if local_first {
                (local, second)
            } else {
                (second, local)
            };
            assert!(fast.locked);
            assert_eq!(fast.relocked, between == OK);
            assert_eq!(slow, LockHistory::default());
        }
    }
}

#[tokio::test(start_paused = true)]
async fn wait_discards_an_unpaired_relock_when_the_peer_stalls() {
    let fast = host(&["firstLocked", OK, "past", OK, OK, OK, OK]);
    let slow = host(&[FIRST, OK, "stall"]);
    let report = wait_for_review_report(fast, Some(slow), |_| {}).await;
    assert_eq!(report.outcome, Err(WaitError::Interrupted));
    let history = report.history.unwrap();
    assert!(history.local.locked);
    assert!(!history.local.relocked);
    assert_eq!(history.second, Some(LockHistory::default()));
}

#[tokio::test(start_paused = true)]
async fn startup_wait_requires_a_current_lock_in_the_joint_reading() {
    // A has unlocked before B connected, including a possible transient lock.
    for last in [OK, "past"] {
        let result = wait_for_review(
            host(&["firstLocked", "sampledLocked", last]),
            Some(delayed(&[FIRST], 1250)),
            |_| panic!("stale initial lock"),
        )
        .await;
        assert_eq!(result, Err(WaitError::NoInitialLock));
    }

    // The faster B starts clear but locks before A is ready.
    let start = tokio::time::Instant::now();
    let mut changes = vec![];
    let result = wait_for_review(
        delayed(&[FIRST, OK, OK, OK, OK, OK, OK], 1250),
        Some(host(&[
            FIRST,
            OK,
            "sampledLocked",
            "past",
            OK,
            OK,
            OK,
            OK,
            OK,
        ])),
        |s| changes.push((start.elapsed().as_millis(), s.second.unwrap())),
    )
    .await;
    assert_eq!(result, Ok(()));
    assert_eq!(
        changes,
        [
            (1250, Signal::Locked),
            (1750, Signal::PreviouslyLocked),
            (2250, Signal::NoLockSignal)
        ]
    );
    assert_eq!(start.elapsed(), Duration::from_millis(4250));
}

#[tokio::test(start_paused = true)]
async fn startup_finishes_in_flight_reads_before_creating_a_run() {
    let start = tokio::time::Instant::now();
    let mut run = Run::start(
        host(&[FIRST, "slowSample", OK, OK]),
        Some(delayed(&[FIRST, OK, OK], 650)),
    )
    .await
    .unwrap();
    assert_eq!(start.elapsed(), Duration::from_millis(900));
    run.step(no_op).await.unwrap();
    assert_eq!(run.completed(), 1);

    let stop = Run::start(host(&[FIRST, "past"]), Some(delayed(&[FIRST], 8000)))
        .await
        .err()
        .unwrap();
    assert_eq!(
        stop,
        Stop {
            side: Side::Local,
            reason: Reason::PreviouslyLocked
        }
    );
}

#[tokio::test(start_paused = true)]
async fn startup_keeps_one_budget_and_bounds_the_first_status_read() {
    for (delay, elapsed) in [(0, 2000), (11000, 12000)] {
        let start = tokio::time::Instant::now();
        let stop = Run::start(delayed(&["stall"], delay), None)
            .await
            .err()
            .unwrap();
        assert_eq!(stop.reason, Reason::Timeout);
        assert_eq!(start.elapsed(), Duration::from_millis(elapsed));
    }
    let start = tokio::time::Instant::now();
    let mut fast = vec![OK; 25];
    fast[0] = FIRST;
    let result = wait_for_review(host(&fast), Some(delayed(&[FIRST], 13000)), |_| {
        panic!("no joint sample")
    })
    .await;
    assert!(matches!(
        result,
        Err(WaitError::Observer(Stop {
            reason: Reason::Timeout,
            ..
        }))
    ));
    assert_eq!(start.elapsed(), Duration::from_secs(12));
}

#[tokio::test(start_paused = true)]
async fn startup_rejects_a_reply_that_aged_out_before_join() {
    // A took 1.75s to answer and B joined 450ms later, just before
    // A's next refresh. Never publish a joint reading older than 2s.
    let result = wait_for_review(
        host(&["slowFirst"]),
        Some(delayed(&["firstLocked"], 2200)),
        |_| panic!("expired reading"),
    )
    .await;
    assert_eq!(
        result,
        Err(WaitError::Observer(Stop {
            side: Side::Local,
            reason: Reason::Timeout
        }))
    );
}

#[tokio::test(start_paused = true)]
async fn live_checks_refresh_the_first_reply_before_starting_or_confirming_an_action() {
    for (tag, reason) in [
        ("sampledLocked", Reason::Locked),
        ("past", Reason::PreviouslyLocked),
        ("interrupted", Reason::CoverageLost),
        ("end", Reason::Disconnected),
        ("private", Reason::InvalidReply),
    ] {
        for side in [Side::Local, Side::Second] {
            for after in [false, true] {
                let mut base = vec![FIRST];
                if after {
                    base.push(OK);
                }
                let fast = host(&[base.as_slice(), &[OK, tag]].concat());
                let slow = host(&[base.as_slice(), &["delayedSample"]].concat());
                let (a, b) = if side == Side::Local {
                    (fast, slow)
                } else {
                    (slow, fast)
                };
                let mut run = Run::start(a, Some(b)).await.unwrap();
                let calls = Cell::new(0);
                let start = tokio::time::Instant::now();
                let result = run
                    .step(|| {
                        calls.set(calls.get() + 1);
                        no_op()
                    })
                    .await;
                assert_eq!(
                    calls.get(),
                    u8::from(after),
                    "unexpected action while waiting for peer"
                );
                let stop = Stop { side, reason };
                assert_eq!(
                    result,
                    Err(if after {
                        StepError::After(stop)
                    } else {
                        StepError::Before(stop)
                    })
                );
                assert_eq!(start.elapsed(), POLL);
                assert_eq!(run.completed(), 0);
                assert_eq!(run.step(no_op).await, Err(StepError::Ended));
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn live_monitor_rechecks_the_responding_mac_while_the_other_stalls() {
    let start = tokio::time::Instant::now();
    let end = watch_for_interruption(
        host(&[FIRST, "stall"]),
        Some(host(&[FIRST, OK, "past"])),
        || panic!("premature heartbeat"),
    )
    .await;
    assert_eq!(
        end,
        WatchEnd::Observer(Stop {
            side: Side::Second,
            reason: Reason::PreviouslyLocked
        })
    );
    assert_eq!(start.elapsed(), POLL * 2);
}

#[tokio::test(start_paused = true)]
async fn live_wait_never_loses_a_transient_lock_during_a_refresh() {
    // In the first round eligible for review, the late peer takes 750 ms.
    // The other Mac reports a lock and clears it within that same round.
    for tag in ["sampledLocked", "past"] {
        let start = tokio::time::Instant::now();
        let mut events = Vec::new();
        let mut fast = vec!["firstLocked", OK, OK, OK, OK, tag, OK];
        fast.extend([OK; 5]);
        let mut slow = vec![FIRST, OK, OK, OK, OK, "delayedSample"];
        slow.extend([OK; 5]);
        wait_for_review(host(&fast), Some(host(&slow)), |s| {
            events.push((start.elapsed().as_millis(), s.local))
        })
        .await
        .unwrap();
        assert_eq!(
            events,
            [
                (0, Signal::Locked),
                (500, Signal::NoLockSignal),
                (3250, Signal::PreviouslyLocked),
                (3750, Signal::NoLockSignal)
            ]
        );
        assert_eq!(start.elapsed(), Duration::from_millis(5750));
    }
}

#[tokio::test(start_paused = true)]
async fn live_join_rejects_a_reply_that_went_stale_during_an_in_flight_refresh() {
    // A starts a refresh at 500ms. B answers at 750ms, but A's refresh
    // only completes at 1250ms. B's sample is now due for another check.
    let mut run = Run::start(
        host(&[FIRST, OK, "delayedSample"]),
        Some(host(&[FIRST, "delayedSample"])),
    )
    .await
    .unwrap();
    let never = || -> std::future::Ready<Result<(), ()>> { panic!("stale peer") };
    assert_eq!(
        run.step(never).await,
        Err(StepError::Before(Stop {
            side: Side::Second,
            reason: Reason::Timeout
        }))
    );
    assert_eq!(run.step(no_op).await, Err(StepError::Ended));
}

#[tokio::test(start_paused = true)]
async fn follow_reports_a_lock_before_the_stalled_peer_and_never_reconnects() {
    for (side, tag, reason) in [
        (Side::Second, "past", Reason::PreviouslyLocked),
        (Side::Local, "sampledLocked", Reason::Locked),
    ] {
        let fast = host(&[FIRST, OK, tag, OK, OK]);
        let slow = host(&[FIRST, "stall"]);
        let (local, second) = if side == Side::Local {
            (fast, slow)
        } else {
            (slow, fast)
        };
        let mut events = vec![];
        let start = tokio::time::Instant::now();
        let result =
            follow_until_review(local, Some(second), |e| events.push((start.elapsed(), e))).await;
        assert_eq!(
            events,
            [(POLL * 2, FollowEvent::LockObserved(Stop { side, reason }))]
        );
        assert_eq!(result, Err(WatchEnd::Interrupted));
        assert_eq!(start.elapsed(), Duration::from_secs(2));
    }
}

#[tokio::test(start_paused = true)]
async fn follow_keeps_both_pipes_and_restarts_the_clear_period_on_either_mac() {
    let start = tokio::time::Instant::now();
    let mut events = Vec::new();
    let local = host(&[FIRST, OK, OK, OK, OK, OK, "past", OK, OK, OK, OK, OK]);
    let second = host(&[
        FIRST,
        OK,
        "sampledLocked",
        OK,
        OK,
        OK,
        OK,
        OK,
        OK,
        OK,
        OK,
        OK,
    ]);
    follow_until_review(local, Some(second), |e| events.push((start.elapsed(), e)))
        .await
        .unwrap();
    assert_eq!(events[0], (POLL, FollowEvent::Watching));
    assert_eq!(
        events[1],
        (
            POLL * 2,
            FollowEvent::LockObserved(Stop {
                side: Side::Second,
                reason: Reason::Locked
            })
        )
    );
    assert_eq!(events.len(), 12);
    assert!(events[2..].iter().all(|(_, e)| matches!(
        e,
        FollowEvent::Observing(Signals {
            second: Some(_),
            ..
        })
    )));
    assert_eq!(
        events[6].1,
        FollowEvent::Observing(Signals {
            local: Signal::PreviouslyLocked,
            second: Some(Signal::NoLockSignal)
        })
    );
    assert_eq!(start.elapsed(), POLL * 11);
}

#[tokio::test(start_paused = true)]
async fn follow_initial_lock_and_coverage_loss_never_return_to_watching() {
    for (tag, reason) in [
        ("end", Reason::Disconnected),
        ("private", Reason::InvalidReply),
        ("interrupted", Reason::CoverageLost),
        (FIRST, Reason::CoverageLost),
        ("unknown", Reason::Unknown),
    ] {
        let mut events = vec![];
        let outcome =
            follow_until_review(host(&["firstLocked", tag]), None, |e| events.push(e)).await;
        assert_eq!(
            events,
            [
                FollowEvent::LockObserved(Stop {
                    side: Side::Local,
                    reason: Reason::Locked
                }),
                FollowEvent::Observing(Signals {
                    local: Signal::Locked,
                    second: None
                })
            ]
        );
        assert_eq!(
            outcome,
            Err(WatchEnd::Observer(Stop {
                side: Side::Local,
                reason
            }))
        );
    }
}

#[tokio::test(start_paused = true)]
async fn follow_cannot_finish_with_a_stalled_final_notice() {
    let start = tokio::time::Instant::now();
    let mut stalled = false;
    let result = follow_until_review(host(&["firstLocked", OK, OK, OK, OK, OK]), None, |event| {
        if matches!(event, FollowEvent::Observing(_)) && start.elapsed() == POLL * 5 {
            // Emulate a blocked output pipe. Tokio time remains paused,
            // so only the independent wall clock can expire the reply.
            std::thread::sleep(POLL + Duration::from_millis(10));
            stalled = true;
        }
    })
    .await;
    assert!(stalled);
    assert_eq!(
        result,
        Err(WatchEnd::Observer(Stop {
            side: Side::Local,
            reason: Reason::Timeout
        }))
    );
}

#[tokio::test(start_paused = true)]
async fn follow_requires_a_lock_and_shares_one_deadline_across_the_pause() {
    for late in [false, true] {
        let mut tags = vec![OK; 245];
        tags[0] = FIRST;
        if late {
            tags[237] = "past";
        }
        let start = tokio::time::Instant::now();
        let mut locks = 0;
        let result = follow_until_review(host(&tags), None, |event| match event {
            FollowEvent::Watching => assert_eq!(locks, 0),
            FollowEvent::LockObserved(_) => locks += 1,
            FollowEvent::Observing(_) => assert_eq!(locks, 1),
        })
        .await;
        assert_eq!(locks, usize::from(late));
        assert_eq!(result, Err(WatchEnd::Timeout));
        assert_eq!(start.elapsed(), Duration::from_secs(120));
    }
}

#[tokio::test(start_paused = true)]
async fn follow_refresh_at_the_review_boundary_cannot_skip_a_relock() {
    let start = tokio::time::Instant::now();
    let mut fast = vec!["firstLocked", OK, OK, OK, OK, OK, "sampledLocked"];
    fast.extend([OK; 5]);
    let mut slow = vec![FIRST, OK, OK, OK, OK, "delayedSample"];
    slow.extend([OK; 5]);
    let mut notices = 0;
    follow_until_review(host(&fast), Some(host(&slow)), |event| match event {
        FollowEvent::Watching => panic!("cannot resume watching"),
        FollowEvent::LockObserved(_) => notices += 1,
        FollowEvent::Observing(signals) if start.elapsed() == Duration::from_millis(3250) => {
            assert_eq!(signals.local, Signal::Locked);
        }
        _ => {}
    })
    .await
    .unwrap();
    assert_eq!(notices, 1);
    assert_eq!(start.elapsed(), Duration::from_millis(5750));
}

#[tokio::test(start_paused = true)]
async fn step_review_retains_both_connections_and_never_starts_a_blocked_action() {
    let local = host(&[FIRST, OK, OK, OK, OK, "past", OK, OK, OK, OK, OK]);
    let second = host(&[FIRST, OK, OK, "sampledLocked", OK, OK, OK, OK, OK, OK, OK]);
    let mut run = Run::start(local, Some(second)).await.unwrap();
    run.step_with_review(no_op, |_| panic!("clear step"))
        .await
        .unwrap();
    let begin = tokio::time::Instant::now();
    let mut events = Vec::new();
    let never = || -> std::future::Ready<Result<(), ()>> { panic!("must not run") };
    let result = run.step_with_review(never, |e| events.push(e)).await;
    let stop = Stop {
        side: Side::Second,
        reason: Reason::Locked,
    };
    assert_eq!(result, Err(StepError::Before(stop)));
    assert_eq!(events[0], StepReview::Paused(StepPhase::Before, stop));
    assert_eq!(
        events[3],
        StepReview::Observing(Signals {
            local: Signal::PreviouslyLocked,
            second: Some(Signal::NoLockSignal)
        })
    );
    assert_eq!(events.last(), Some(&StepReview::Finished(Ok(()))));
    assert_eq!(events.len(), 10);
    assert_eq!(begin.elapsed(), POLL * 7);
    assert_eq!(run.completed(), 1);
    assert_eq!(run.step(never).await, Err(StepError::Ended));
}

#[tokio::test(start_paused = true)]
async fn step_review_preserves_uncertain_success_after_a_transient_lock() {
    let mut run = Run::start(host(&[FIRST, OK, "past", OK, OK, OK, OK, OK]), None)
        .await
        .unwrap();
    let mut events = Vec::new();
    let calls = Cell::new(0);
    let action = || {
        calls.set(calls.get() + 1);
        no_op()
    };
    let result = run.step_with_review(action, |e| events.push(e)).await;
    let stop = Stop {
        side: Side::Local,
        reason: Reason::PreviouslyLocked,
    };
    assert_eq!(result, Err(StepError::After(stop)));
    assert_eq!(events[0], StepReview::Paused(StepPhase::After, stop));
    assert_eq!(events.last(), Some(&StepReview::Finished(Ok(()))));
    assert_eq!(run.completed(), 0);
    assert_eq!(
        run.step_with_review(action, |_| panic!()).await,
        Err(StepError::Ended)
    );
    assert_eq!(calls.get(), 1);
}

#[tokio::test(start_paused = true)]
async fn step_review_reports_a_lock_before_a_stalled_peer_and_rejects_lost_coverage() {
    let slow = host(&[FIRST, "stall"]);
    let fast = host(&[FIRST, "sampledLocked", OK, OK, OK, OK]);
    let mut run = Run::start(slow, Some(fast)).await.unwrap();
    let mut events = vec![];
    let start = tokio::time::Instant::now();
    let result = run
        .step_with_review(no_op, |event| events.push((start.elapsed(), event)))
        .await;
    let stop = Stop {
        side: Side::Second,
        reason: Reason::Locked,
    };
    assert_eq!(result, Err(StepError::Before(stop)));
    assert_eq!(
        events[0],
        (Duration::ZERO, StepReview::Paused(StepPhase::Before, stop))
    );
    assert_eq!(events.len(), 2);
    assert_eq!(events[1].0, Duration::from_secs(2));
    assert!(matches!(
        events[1].1,
        StepReview::Finished(Err(WatchEnd::Observer(Stop {
            reason: Reason::Timeout,
            ..
        })))
    ));
    for tag in [FIRST, "gapLocked", "expired", "private", "end"] {
        let mut run = Run::start(host(&[FIRST, "sampledLocked", tag]), None)
            .await
            .unwrap();
        let mut events = vec![];
        let result = run
            .step_with_review(no_op, |event| events.push(event))
            .await;
        assert!(matches!(
            result,
            Err(StepError::Before(Stop {
                reason: Reason::Locked,
                ..
            }))
        ));
        assert!(matches!(
            events.last(),
            Some(StepReview::Finished(Err(WatchEnd::Observer(_))))
        ));
        assert_eq!(run.step(no_op).await, Err(StepError::Ended));
    }
}

#[tokio::test(start_paused = true)]
async fn step_review_timeout_cancellation_or_action_error_ends_the_run() {
    let mut tags = vec!["sampledLocked"; 250];
    tags[0] = FIRST;
    let mut run = Run::start(host(&tags), None).await.unwrap();
    let start = tokio::time::Instant::now();
    let mut events = vec![];
    assert!(matches!(
        run.step_with_review(no_op, |e| events.push(e)).await,
        Err(StepError::Before(_))
    ));
    assert_eq!(
        events.last(),
        Some(&StepReview::Finished(Err(WatchEnd::Timeout)))
    );
    assert_eq!(start.elapsed(), Duration::from_secs(120));
    assert_eq!(run.step(no_op).await, Err(StepError::Ended));

    let mut run = Run::start(host(&tags), None).await.unwrap();
    let mut cancelled = vec![];
    assert!(
        tokio::time::timeout(POLL / 2, run.step_with_review(no_op, |e| cancelled.push(e)))
            .await
            .is_err()
    );
    assert!(matches!(cancelled.first(), Some(StepReview::Paused(..))));
    assert!(
        !cancelled
            .iter()
            .any(|e| matches!(e, StepReview::Finished(_)))
    );
    assert_eq!(run.step(no_op).await, Err(StepError::Ended));

    let mut run = Run::start(host(&[FIRST, OK]), None).await.unwrap();
    assert_eq!(
        run.step_with_review(|| async { Err::<(), _>(42) }, |_| panic!())
            .await,
        Err(StepError::Action(42))
    );
    assert_eq!(run.step(no_op).await, Err(StepError::Ended));
}

#[tokio::test(start_paused = true)]
async fn monitored_drops_the_pending_wait_on_either_lock_without_waiting_for_the_peer() {
    struct RecordDrop<'a>(&'a Cell<bool>);
    impl Drop for RecordDrop<'_> {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }
    for side in [Side::Local, Side::Second] {
        for (tag, reason) in [
            ("sampledLocked", Reason::Locked),
            ("past", Reason::PreviouslyLocked),
        ] {
            let slow = host(&[FIRST, OK, "stall"]);
            let fast = host(&[FIRST, OK, OK, tag]);
            let (a, b) = if side == Side::Local {
                (fast, slow)
            } else {
                (slow, fast)
            };
            let mut run = Run::start(a, Some(b)).await.unwrap();
            let dropped = Cell::new(false);
            let start = tokio::time::Instant::now();
            let result = run
                .step_monitored(|| async {
                    let _record = RecordDrop(&dropped);
                    tokio::time::sleep(Duration::from_millis(600)).await;
                    Err::<(), ()>(())
                })
                .await;
            assert_eq!(
                result,
                Err(MonitoredError::During(WatchEnd::Observer(Stop {
                    side,
                    reason
                })))
            );
            assert!(dropped.get());
            assert!(start.elapsed() < Duration::from_millis(1100));
            assert_eq!(run.completed(), 0);
            assert_eq!(run.step(no_op).await, Err(StepError::Ended));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn monitored_prefers_observation_over_a_tied_wakeup_and_rechecks_after_success() {
    let mut run = Run::start(host(&[FIRST, OK, "sampledLocked"]), None)
        .await
        .unwrap();
    let finished = Cell::new(false);
    let result = run
        .step_monitored(|| async {
            tokio::time::sleep(POLL).await;
            finished.set(true);
            Ok::<_, ()>(42)
        })
        .await;
    assert!(matches!(
        result,
        Err(MonitoredError::During(WatchEnd::Observer(Stop {
            reason: Reason::Locked,
            ..
        })))
    ));
    assert!(!finished.get());

    // Wake in-flight. Wait until the pending sample has cleared, then require
    // a distinct post-check. A transient lock discards the output.
    let mut run = Run::start(host(&[FIRST, OK, "delayedSample", "past"]), None)
        .await
        .unwrap();
    let start = tokio::time::Instant::now();
    let result = run
        .step_monitored(|| async {
            tokio::time::sleep(Duration::from_millis(600)).await;
            assert!(start.elapsed() >= Duration::from_millis(1250));
            finished.set(true);
            Ok::<_, ()>(42)
        })
        .await;
    assert!(finished.get());
    assert!(matches!(
        result,
        Err(MonitoredError::After(WatchEnd::Observer(Stop {
            reason: Reason::PreviouslyLocked,
            ..
        })))
    ));
    assert_eq!(run.completed(), 0);
    assert_eq!(run.step_monitored(no_op).await, Err(MonitoredError::Ended));
}

#[tokio::test(start_paused = true)]
async fn monitored_keeps_both_connections_only_on_success_and_never_retries() {
    let tags = [FIRST, OK, OK, OK, OK, OK, OK, "sampledLocked"];
    let mut run = Run::start(host(&tags), Some(host(&tags))).await.unwrap();
    let result = run
        .step_monitored(|| async {
            tokio::time::sleep(Duration::from_millis(1200)).await;
            Ok::<_, ()>(42)
        })
        .await;
    assert_eq!(result, Ok(42));
    run.step(no_op).await.unwrap();
    let never = || -> std::future::Ready<Result<(), ()>> { panic!("unexpected replay") };
    assert!(matches!(
        run.step_monitored(never).await,
        Err(MonitoredError::Before(_))
    ));
    assert_eq!(run.completed(), 2);
    assert_eq!(run.step_monitored(never).await, Err(MonitoredError::Ended));

    let mut run = Run::start(host(&[FIRST, OK]), None).await.unwrap();
    assert_eq!(
        run.step_monitored(|| async { Err::<(), _>(42) }).await,
        Err(MonitoredError::Action(42))
    );
    assert_eq!(run.step(never).await, Err(StepError::Ended));
}

#[tokio::test(start_paused = true)]
async fn monitored_ends_on_lost_coverage_cancellation_gap_or_fixed_deadline() {
    for (tag, reason) in [
        ("end", Reason::Disconnected),
        ("unsafe", Reason::InvalidReply),
        ("expired", Reason::CoverageLost),
    ] {
        let mut run = Run::start(host(&[FIRST, OK, tag]), None).await.unwrap();
        assert_eq!(
            run.step_monitored(pending::<Result<(), ()>>).await,
            Err(MonitoredError::During(WatchEnd::Observer(Stop {
                side: Side::Local,
                reason
            })))
        );
        assert_eq!(run.step(no_op).await, Err(StepError::Ended));
    }
    let mut run = Run::start(host(&[FIRST, OK, "stall"]), None).await.unwrap();
    let start = tokio::time::Instant::now();
    assert_eq!(
        run.step_monitored(pending::<Result<(), ()>>).await,
        Err(MonitoredError::During(WatchEnd::Interrupted))
    );
    assert_eq!(start.elapsed(), Duration::from_secs(2));

    let mut tags = vec![OK; 250];
    tags[0] = FIRST;
    let mut run = Run::start(host(&tags), None).await.unwrap();
    let start = tokio::time::Instant::now();
    assert_eq!(
        run.step_monitored(pending::<Result<(), ()>>).await,
        Err(MonitoredError::During(WatchEnd::Timeout))
    );
    assert_eq!(start.elapsed(), Duration::from_secs(120));
    assert_eq!(run.completed(), 0);

    let mut run = Run::start(host(&tags), None).await.unwrap();
    assert!(
        tokio::time::timeout(
            Duration::from_millis(750),
            run.step_monitored(pending::<Result<(), ()>>)
        )
        .await
        .is_err()
    );
    assert_eq!(run.step_monitored(no_op).await, Err(MonitoredError::Ended));
}

#[tokio::test(start_paused = true)]
async fn guarded_review_cancels_before_notice_and_does_not_wait_for_a_stalled_peer() {
    for side in [Side::Local, Side::Second] {
        let fast = host(&[FIRST, OK, OK, "past", OK, OK]);
        let slow = host(&[FIRST, OK, "stall"]);
        let (a, b) = if side == Side::Local {
            (fast, slow)
        } else {
            (slow, fast)
        };
        let mut run = Run::start(a, Some(b)).await.unwrap();
        let (sender, receiver) = tokio::sync::oneshot::channel::<()>();
        let start = tokio::time::Instant::now();
        let mut events = Vec::new();
        let result = run
            .step_monitored_with_review(
                || async {
                    tokio::time::timeout(Duration::from_millis(600), receiver)
                        .await
                        .expect("wait polled during peer read")
                },
                |event| {
                    assert!(sender.is_closed(), "future must be dropped before notice");
                    events.push((start.elapsed(), event));
                },
            )
            .await;
        let stop = Stop {
            side,
            reason: Reason::PreviouslyLocked,
        };
        assert_eq!(
            result,
            Err(MonitoredError::During(WatchEnd::Observer(stop)))
        );
        assert_eq!(
            events[0],
            (
                POLL * 2,
                MonitoredReview::Paused(MonitoredPhase::During, stop)
            )
        );
        assert_eq!(
            events[1],
            (
                Duration::from_secs(2),
                MonitoredReview::Finished(Err(WatchEnd::Interrupted))
            )
        );
        assert_eq!(events.len(), 2);
        assert_eq!(run.completed(), 0);
        assert_eq!(run.step(no_op).await, Err(StepError::Ended));
    }
}

#[tokio::test(start_paused = true)]
async fn guarded_review_observes_a_relock_on_the_other_mac_without_replaying() {
    let local = host(&[FIRST, OK, OK, OK, "past", OK, OK, OK, OK, OK]);
    let second = host(&[FIRST, OK, "sampledLocked", OK, OK, OK, OK, OK, OK, OK]);
    let mut run = Run::start(local, Some(second)).await.unwrap();
    let start = tokio::time::Instant::now();
    let mut events = Vec::new();
    let mut calls = 0;
    let result = run
        .step_monitored_with_review(
            || {
                calls += 1;
                pending::<Result<(), ()>>()
            },
            |event| events.push(event),
        )
        .await;
    let stop = Stop {
        side: Side::Second,
        reason: Reason::Locked,
    };
    assert_eq!(
        result,
        Err(MonitoredError::During(WatchEnd::Observer(stop)))
    );
    assert_eq!(
        events[0],
        MonitoredReview::Paused(MonitoredPhase::During, stop)
    );
    assert_eq!(
        events[3],
        MonitoredReview::Observing(Signals {
            local: Signal::PreviouslyLocked,
            second: Some(Signal::NoLockSignal)
        })
    );
    assert_eq!(events.last(), Some(&MonitoredReview::Finished(Ok(()))));
    assert_eq!(start.elapsed(), POLL * 8);
    assert_eq!(calls, 1);
    assert_eq!(
        run.step_monitored_with_review(no_op, |_| panic!()).await,
        Err(MonitoredError::Ended)
    );
}

#[tokio::test(start_paused = true)]
async fn guarded_review_distinguishes_both_boundaries_and_retains_only_checked_success() {
    for phase in [MonitoredPhase::Before, MonitoredPhase::After] {
        let mut tags = vec![FIRST, OK, OK, "past", OK, OK, OK, OK, OK];
        if phase == MonitoredPhase::After {
            tags.insert(3, OK);
        }
        let mut run = Run::start(host(&tags), None).await.unwrap();
        run.step_monitored_with_review(no_op, |_| panic!())
            .await
            .unwrap();
        let mut events = Vec::new();
        let mut calls = 0;
        let result = run
            .step_monitored_with_review(
                || {
                    calls += 1;
                    no_op()
                },
                |e| events.push(e),
            )
            .await;
        let stop = Stop {
            side: Side::Local,
            reason: Reason::PreviouslyLocked,
        };
        if phase == MonitoredPhase::Before {
            assert_eq!(calls, 0);
            assert_eq!(result, Err(MonitoredError::Before(stop)));
        } else {
            assert_eq!(calls, 1);
            assert_eq!(result, Err(MonitoredError::After(WatchEnd::Observer(stop))));
        }
        assert_eq!(run.completed(), 1);
        assert_eq!(events[0], MonitoredReview::Paused(phase, stop));
        assert_eq!(events.last(), Some(&MonitoredReview::Finished(Ok(()))));
        assert_eq!(run.step(no_op).await, Err(StepError::Ended));
    }
}

#[tokio::test(start_paused = true)]
async fn guarded_review_shares_the_deadline_and_rejects_lost_coverage_or_cancellation() {
    let mut tags = vec![OK; 260];
    tags[0] = FIRST;
    tags[238] = "sampledLocked";
    let mut run = Run::start(host(&tags), None).await.unwrap();
    let mut events = Vec::new();
    let begin = tokio::time::Instant::now();
    let wait = pending::<Result<(), ()>>;
    let result = run
        .step_monitored_with_review(wait, |e| events.push(e))
        .await;
    assert!(matches!(
        result,
        Err(MonitoredError::During(WatchEnd::Observer(_)))
    ));
    assert_eq!(
        events.last(),
        Some(&MonitoredReview::Finished(Err(WatchEnd::Timeout)))
    );
    assert_eq!(begin.elapsed(), Duration::from_secs(120));

    for tag in ["gapLocked", "unsafe", "end"] {
        let mut run = Run::start(host(&[FIRST, OK, tag]), None).await.unwrap();
        let result = run
            .step_monitored_with_review(wait, |_| panic!("no valid lock"))
            .await;
        assert!(matches!(
            result,
            Err(MonitoredError::During(WatchEnd::Observer(_)))
        ));
        assert_eq!(run.step(no_op).await, Err(StepError::Ended));
    }

    let mut run = Run::start(host(&[FIRST, OK, "sampledLocked", OK]), None)
        .await
        .unwrap();
    let mut cancelled = Vec::new();
    assert!(
        tokio::time::timeout(
            POLL + POLL / 2,
            run.step_monitored_with_review(wait, |e| cancelled.push(e))
        )
        .await
        .is_err()
    );
    assert_eq!(cancelled.len(), 2);
    assert_eq!(run.step(no_op).await, Err(StepError::Ended));
}

#[tokio::test(start_paused = true)]
async fn recheck_requires_five_seconds_after_both_connections_are_ready() {
    let mut samples = [OK; 24];
    samples[0] = FIRST;
    let start = tokio::time::Instant::now();
    recheck_after_return(host(&samples), Some(delayed(&samples, 3200)))
        .await
        .unwrap();
    assert!(start.elapsed() >= Duration::from_millis(8200));

    // A response that arrives at five seconds cannot count if its request
    // began earlier. Force a lock in the following interval.
    samples[9] = "delayedSample";
    samples[10] = "past";
    let end = recheck_after_return(host(&samples), None).await;
    assert_eq!(
        end,
        Err(WatchEnd::Observer(Stop {
            side: Side::Local,
            reason: Reason::PreviouslyLocked,
        }))
    );
}

#[tokio::test(start_paused = true)]
async fn recheck_stops_on_either_lock_even_during_setup_or_the_final_round() {
    for (index, tag, reason) in [
        (0, "firstLocked", Reason::Locked),
        (1, "past", Reason::PreviouslyLocked),
        (10, "sampledLocked", Reason::Locked),
        (10, "past", Reason::PreviouslyLocked),
    ] {
        for side in [Side::Local, Side::Second] {
            let mut samples = [OK; 12];
            samples[0] = FIRST;
            let peer = if index <= 1 {
                delayed(&samples, 3500)
            } else {
                samples[index] = "stall";
                host(&samples)
            };
            samples[index] = tag;
            let reporting = host(&samples);
            let (a, b) = if side == Side::Local {
                (reporting, peer)
            } else {
                (peer, reporting)
            };
            let start = tokio::time::Instant::now();
            let end = recheck_after_return(a, Some(b)).await;
            assert_eq!(end, Err(WatchEnd::Observer(Stop { side, reason })));
            assert_eq!(start.elapsed(), POLL * index as u32);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn recheck_rejects_lost_coverage_and_drops_both_observers_on_cancel() {
    for (tag, reason) in [
        ("end", Reason::Disconnected),
        ("unknown", Reason::Unknown),
        ("gapLocked", Reason::CoverageLost),
        ("unsafe", Reason::InvalidReply),
    ] {
        let mut samples = [OK; 11];
        samples[0] = FIRST;
        let local = host(&samples);
        samples[10] = tag;
        assert_eq!(
            recheck_after_return(local, Some(host(&samples))).await,
            Err(WatchEnd::Observer(Stop {
                side: Side::Second,
                reason
            }))
        );
    }
    let (a, mut left) = observer::pipe();
    let (b, mut right) = observer::pipe();
    let job = tokio::spawn(recheck_after_return(a, Some(b)));
    tokio::task::yield_now().await;
    job.abort();
    assert!(job.await.unwrap_err().is_cancelled());
    for pipe in [&mut left, &mut right] {
        let mut buf = String::new();
        tokio::io::AsyncReadExt::read_to_string(pipe, &mut buf)
            .await
            .unwrap();
        assert!(buf.contains("initialize"));
    }
}

async fn stopped_for_review(phase: StepPhase, paired: bool, monitored: bool) -> Run {
    let mut sequence = [OK; 18];
    sequence[0] = FIRST;
    let other = paired.then(|| host(&sequence));
    sequence[if phase == StepPhase::Before { 3 } else { 4 }] = "sampledLocked";
    let mut run = Run::start(host(&sequence), other).await.unwrap();
    assert_eq!(run.next_step(), Some(1));
    run.step(no_op).await.unwrap();
    let calls = Cell::new(0);
    let action = || {
        calls.set(calls.get() + 1);
        no_op()
    };
    if monitored {
        assert!(
            run.step_monitored_with_review(action, |_| {})
                .await
                .is_err()
        );
    } else {
        assert!(run.step_with_review(action, |_| {}).await.is_err());
    }
    assert_eq!(calls.get(), u8::from(phase == StepPhase::After));
    assert_eq!(run.next_step(), None);
    assert_eq!(
        run.review_point(),
        Some(ReviewPoint {
            step: 2,
            phase,
            paired
        })
    );
    assert_eq!(run.step(no_op).await, Err(StepError::Ended));
    run
}

fn fresh() -> Observer {
    let mut samples = [OK; 22];
    samples[0] = FIRST;
    host(&samples)
}

#[tokio::test(start_paused = true)]
async fn reviewed_restart_keeps_plan_position_and_checks_the_same_new_pipes() {
    for monitored in [false, true] {
        for paired in [false, true] {
            for (phase, review, expected) in [
                (StepPhase::Before, OperatorReview::NotStarted { step: 2 }, 2),
                (
                    StepPhase::After,
                    OperatorReview::EffectVerified { step: 2 },
                    3,
                ),
            ] {
                let old = stopped_for_review(phase, paired, monitored).await;
                let begin = tokio::time::Instant::now();
                let mut run = old
                    .restart_after_review(review, fresh(), paired.then(fresh))
                    .await
                    .unwrap();
                assert!(begin.elapsed() >= Duration::from_secs(5));
                assert_eq!(run.next_step(), Some(expected));
                assert_eq!(run.completed(), 0);
                assert_eq!(run.review_point(), None);
                run.step(no_op).await.unwrap();
                assert_eq!(run.next_step(), Some(expected + 1));
                assert_eq!(run.completed(), 1);
            }
        }
    }
    // A second pause in a fresh run refers to the original plan, not step one.
    let old = stopped_for_review(StepPhase::After, true, false).await;
    let mut samples = [OK; 22];
    samples[0] = FIRST;
    samples[11] = "past";
    let mut run = old
        .restart_after_review(
            OperatorReview::EffectVerified { step: 2 },
            fresh(),
            Some(host(&samples)),
        )
        .await
        .unwrap();
    assert!(matches!(
        run.step_with_review(panic_action, |_| {}).await,
        Err(StepError::Before(_))
    ));
    assert_eq!(
        run.review_point(),
        Some(ReviewPoint {
            step: 3,
            phase: StepPhase::Before,
            paired: true
        })
    );
}

fn panic_action() -> std::future::Ready<Result<(), ()>> {
    panic!("action already performed or not cleared")
}

#[tokio::test(start_paused = true)]
async fn reviewed_restart_rejects_wrong_scope_step_phase_and_expiry() {
    use OperatorReview::*;
    for (phase, paired, review, second, why) in [
        (
            StepPhase::Before,
            true,
            NotStarted { step: 2 },
            false,
            RestartError::WrongScope,
        ),
        (
            StepPhase::Before,
            false,
            NotStarted { step: 2 },
            true,
            RestartError::WrongScope,
        ),
        (
            StepPhase::After,
            true,
            EffectVerified { step: 1 },
            true,
            RestartError::WrongStep,
        ),
        (
            StepPhase::Before,
            false,
            EffectVerified { step: 2 },
            false,
            RestartError::WrongPhase,
        ),
        (
            StepPhase::After,
            true,
            NotStarted { step: 2 },
            true,
            RestartError::WrongPhase,
        ),
    ] {
        let run = stopped_for_review(phase, paired, false).await;
        assert_eq!(
            run.restart_after_review(review, fresh(), second.then(fresh))
                .await
                .err(),
            Some(why)
        );
    }
    for delay in [116, 120] {
        let run = stopped_for_review(StepPhase::Before, false, true).await;
        let start = tokio::time::Instant::now();
        tokio::time::advance(Duration::from_secs(delay)).await;
        assert_eq!(run.review_point().is_some(), delay < 120);
        assert_eq!(
            run.restart_after_review(NotStarted { step: 2 }, fresh(), None)
                .await
                .err(),
            Some(RestartError::Expired)
        );
        assert_eq!(start.elapsed(), Duration::from_secs(120));
    }
}

#[tokio::test(start_paused = true)]
async fn reviewed_restart_refuses_relock_or_loss_on_either_side() {
    for (tag, reason) in [
        ("past", Reason::PreviouslyLocked),
        ("sampledLocked", Reason::Locked),
        ("end", Reason::Disconnected),
        ("unsafe", Reason::InvalidReply),
    ] {
        for side in [Side::Local, Side::Second] {
            let run = stopped_for_review(StepPhase::After, true, true).await;
            let mut samples = [OK; 11];
            samples[0] = FIRST;
            samples[10] = tag;
            let (a, b) = if side == Side::Local {
                (host(&samples), fresh())
            } else {
                (fresh(), host(&samples))
            };
            let err = run
                .restart_after_review(OperatorReview::EffectVerified { step: 2 }, a, Some(b))
                .await
                .err();
            assert_eq!(
                err,
                Some(RestartError::Recheck(WatchEnd::Observer(Stop {
                    side,
                    reason
                })))
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn reviewed_restart_excludes_unfinished_actions_and_incomplete_reviews() {
    let expect_closed = |run: Run| async move {
        assert_eq!(run.review_point(), None);
        assert_eq!(
            run.restart_after_review(OperatorReview::NotStarted { step: 1 }, fresh(), None)
                .await
                .err(),
            Some(RestartError::NotReviewable)
        );
    };
    expect_closed(Run::start(fresh(), None).await.unwrap()).await;
    let mut run = Run::start(fresh(), None).await.unwrap();
    assert!(
        run.step_with_review(|| async { Err::<(), _>(42) }, |_| {})
            .await
            .is_err()
    );
    expect_closed(run).await;
    let mut run = Run::start(host(&[FIRST, "past", "end"]), None)
        .await
        .unwrap();
    assert!(run.step_with_review(panic_action, |_| {}).await.is_err());
    expect_closed(run).await;
    let mut run = Run::start(host(&[FIRST, OK, "past", OK, OK, OK, OK, OK, OK]), None)
        .await
        .unwrap();
    let mut success = false;
    assert!(matches!(
        run.step_monitored_with_review(pending::<Result<(), ()>>, |e| success |=
            matches!(e, StepReview::Finished(Ok(()))))
            .await,
        Err(MonitoredError::During(_))
    ));
    assert!(success);
    expect_closed(run).await;
    let mut run = Run::start(host(&[FIRST, OK, "past", OK, OK, OK, OK, OK]), None)
        .await
        .unwrap();
    assert!(
        tokio::time::timeout(POLL, run.step_with_review(no_op, |_| {}))
            .await
            .is_err()
    );
    expect_closed(run).await;
}

#[tokio::test(start_paused = true)]
async fn continuous_return_requires_lock_evidence_and_a_full_clear_window() {
    let report = observe_ui_return(host(&[FIRST]), Some(host(&[FIRST]))).await;
    assert_eq!(report.outcome, Err(WaitError::NoInitialLock));
    assert!(!report.checking_clear_window);
    assert!(report.waiting_history.is_none());

    let mut a = [OK; 24];
    let mut b = [OK; 24];
    a[0] = "firstLocked";
    b[0] = FIRST;
    let start = tokio::time::Instant::now();
    let report = observe_ui_return(host(&a), Some(delayed(&b, 1250))).await;
    assert_eq!(report.initial.unwrap().local, Signal::PreviouslyLocked);
    assert!(report.waiting_history.unwrap().local.locked);
    assert_eq!(report.outcome, Ok(()));
    assert!(report.checking_clear_window);
    assert!(start.elapsed() >= Duration::from_millis(6750));

    // B stays locked while A briefly relocks. Only a joint clear interval
    // starts the final check. Keep history separate from that result.
    a[3] = "past";
    b[..5].fill("sampledLocked");
    b[0] = "firstLocked";
    let start = tokio::time::Instant::now();
    let report = observe_ui_return(host(&a), Some(host(&b))).await;
    assert_eq!(report.outcome, Ok(()));
    assert!(report.waiting_history.unwrap().local.relocked);
    assert!(start.elapsed() >= Duration::from_millis(7500));
}

#[tokio::test(start_paused = true)]
async fn continuous_return_rejects_a_relock_on_either_side_and_lost_coverage() {
    for side in [Side::Local, Side::Second] {
        for (tag, reason) in [
            ("past", Reason::PreviouslyLocked),
            ("sampledLocked", Reason::Locked),
            ("gapLocked", Reason::CoverageLost),
            ("end", Reason::Disconnected),
        ] {
            let mut samples = [OK; 25];
            samples[0] = "firstLocked";
            let a = host(&samples);
            // Last sample of the five-second window.
            samples[11] = tag;
            let b = host(&samples);
            let (local, second) = if side == Side::Local { (b, a) } else { (a, b) };
            let report = observe_ui_return(local, Some(second)).await;
            assert!(report.checking_clear_window);
            assert_eq!(
                report.outcome,
                Err(WaitError::Observer(Stop { side, reason }))
            );
            assert!(!report.waiting_history.unwrap().local.relocked);
        }
    }
    let report = observe_ui_return(host(&["firstLocked", "end"]), None).await;
    assert!(!report.checking_clear_window);
    assert!(matches!(report.outcome, Err(WaitError::Observer(_))));
}

#[tokio::test(start_paused = true)]
async fn continuous_return_does_not_reset_the_deadline_for_verification() {
    let mut samples = ["sampledLocked"; 260];
    samples[0] = "firstLocked";
    samples[233..].fill(OK);
    let start = tokio::time::Instant::now();
    let report = observe_ui_return(host(&samples), None).await;
    assert!(report.checking_clear_window);
    assert_eq!(report.outcome, Err(WaitError::Timeout));
    assert_eq!(start.elapsed(), Duration::from_secs(120));
}

fn live_sequence() -> [&'static str; 40] {
    let mut sequence = [OK; 40];
    sequence[0] = FIRST;
    sequence[1] = "sampledLocked";
    sequence
}

#[tokio::test(start_paused = true)]
async fn live_review_covers_operator_time_and_keeps_position_without_replaying() {
    use tokio::time::{Instant, sleep};
    for paired in [false, true] {
        for phase in [StepPhase::Before, StepPhase::After] {
            let mut sequence = live_sequence();
            sequence[1] = OK;
            let other = paired.then(|| host(&sequence));
            sequence[if phase == StepPhase::Before { 3 } else { 4 }] = "past";
            let mut run = Run::start(host(&sequence), other).await.unwrap();
            run.step(no_op).await.unwrap();
            let calls = Cell::new(0);
            let point = ReviewPoint {
                step: 2,
                phase,
                paired,
            };
            let began = Instant::now();
            let (run, event) = run
                .step_with_live_review(
                    || {
                        calls.set(calls.get() + 1);
                        no_op()
                    },
                    |_| {},
                    |p| async move {
                        assert_eq!(p, point);
                        sleep(Duration::from_millis(1700)).await;
                        Some(match phase {
                            StepPhase::Before => OperatorReview::NotStarted { step: 2 },
                            StepPhase::After => OperatorReview::EffectVerified { step: 2 },
                        })
                    },
                )
                .await
                .unwrap();
            assert!(began.elapsed() >= Duration::from_millis(9200));
            assert_eq!(event, LiveStep::Reviewed(point));
            assert_eq!(calls.get(), u8::from(phase == StepPhase::After));
            let next = if phase == StepPhase::Before { 2 } else { 3 };
            assert_eq!(run.next_step(), Some(next));
            assert_eq!(run.completed(), 0);
            let (run, result) = run
                .step_with_live_review(
                    || async { Ok::<_, ()>(37) },
                    |_| panic!(),
                    |_| async { panic!("unexpected confirmation") },
                )
                .await
                .unwrap();
            assert_eq!(result, LiveStep::Completed(37));
            assert_eq!(run.next_step(), Some(next + 1));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn live_review_refuses_interruptions_before_during_and_after_confirmation() {
    for side in [Side::Local, Side::Second] {
        for (index, tag, reason, prompted) in [
            (7, "past", Reason::PreviouslyLocked, false),
            (8, "sampledLocked", Reason::Locked, true),
            (9, "end", Reason::Disconnected, true),
            (10, "gapLocked", Reason::CoverageLost, true),
            (11, "past", Reason::PreviouslyLocked, true),
            (15, "unknown", Reason::Unknown, true),
        ] {
            let mut sequence = live_sequence();
            sequence[index] = tag;
            let mut a = host(&sequence);
            let mut b = fresh();
            if side == Side::Second {
                std::mem::swap(&mut a, &mut b);
            }
            let run = Run::start(a, Some(b)).await.unwrap();
            let asked = Cell::new(false);
            let result = run
                .step_with_live_review(
                    || -> std::future::Ready<Result<(), ()>> {
                        panic!("action should never be created")
                    },
                    |_| {},
                    |_| {
                        asked.set(true);
                        async {
                            tokio::time::sleep(Duration::from_millis(1200)).await;
                            Some(OperatorReview::NotStarted { step: 1 })
                        }
                    },
                )
                .await;
            assert_eq!(asked.get(), prompted);
            assert_eq!(
                result.err(),
                Some(LiveStepError::Review(RestartError::Recheck(
                    WatchEnd::Observer(Stop { side, reason })
                )))
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn live_review_validates_decision_and_never_extends_the_original_deadline() {
    for (answer, expected) in [
        (None, LiveStepError::Declined),
        (
            Some(OperatorReview::NotStarted { step: 2 }),
            LiveStepError::Review(RestartError::WrongStep),
        ),
        (
            Some(OperatorReview::EffectVerified { step: 1 }),
            LiveStepError::Review(RestartError::WrongPhase),
        ),
    ] {
        let run = Run::start(host(&live_sequence()), None).await.unwrap();
        let result = run
            .step_with_live_review(no_op, |_| {}, |_| async { answer })
            .await;
        assert_eq!(result.err(), Some(expected));
    }
    for delay in [114, 150] {
        let mut samples = [OK; 260];
        samples[0] = FIRST;
        samples[1] = "past";
        let run = Run::start(host(&samples), None).await.unwrap();
        let start = tokio::time::Instant::now();
        let result = run
            .step_with_live_review(
                no_op,
                |_| {},
                |_| async {
                    tokio::time::sleep(Duration::from_secs(delay)).await;
                    Some(OperatorReview::NotStarted { step: 1 })
                },
            )
            .await;
        assert_eq!(
            result.err(),
            Some(LiveStepError::Review(RestartError::Recheck(
                WatchEnd::Timeout
            )))
        );
        assert_eq!(start.elapsed(), Duration::from_secs(120));
    }
}

#[tokio::test(start_paused = true)]
async fn live_review_cancellation_drops_the_prompt_and_prevents_any_replay() {
    let run = Run::start(host(&live_sequence()), Some(fresh()))
        .await
        .unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let (answer, waiting) = tokio::sync::oneshot::channel();
    let job = tokio::spawn(run.step_with_live_review(
        || -> std::future::Ready<Result<(), ()>> { panic!("must not run") },
        |_| {},
        |_| async move {
            tx.send(()).unwrap();
            waiting.await.unwrap()
        },
    ));
    rx.await.unwrap();
    job.abort();
    assert!(job.await.is_err_and(|err| err.is_cancelled()));
    assert!(
        answer
            .send(Some(OperatorReview::NotStarted { step: 1 }))
            .is_err()
    );
}

#[tokio::test(start_paused = true)]
async fn supervised_cycle_needs_clear_start_current_target_lock_and_fifteen_more_seconds() {
    use CyclePhase::*;
    let mut clear = [OK; 44];
    clear[0] = FIRST;
    let mut target = clear;
    target[4..6].fill("sampledLocked");
    target[6] = "past";
    for pair in [false, true] {
        let mut phases = vec![];
        let start = tokio::time::Instant::now();
        let local = if pair { host(&clear) } else { host(&target) };
        let second = pair.then(|| host(&target));
        observe_lock_cycle(local, second, |p| phases.push((p, start.elapsed())))
            .await
            .unwrap();
        assert_eq!(
            phases.iter().map(|p| p.0).collect::<Vec<_>>(),
            [Baseline, WaitingForLock, WaitingForReturn, VerifyClear]
        );
        assert!(phases[1].1 >= Duration::from_millis(500));
        assert!(phases[3].1 >= Duration::from_millis(3500));
        assert!(start.elapsed() >= phases[3].1 + Duration::from_secs(15));
    }
}

#[tokio::test(start_paused = true)]
async fn supervised_cycle_rejects_the_wrong_mac_gaps_and_relock_on_the_last_sample() {
    use CyclePhase::*;
    let mut clear = [OK; 42];
    clear[0] = FIRST;
    let mut target = clear;
    target[2] = "sampledLocked";
    for (side, index, tag, reason, phase) in [
        (Side::Second, 0, "firstLocked", Reason::Locked, Baseline),
        (Side::Local, 1, "past", Reason::PreviouslyLocked, Baseline),
        (
            Side::Second,
            2,
            "past",
            Reason::PreviouslyLocked,
            WaitingForLock,
        ),
        (
            Side::Local,
            2,
            "sampledLocked",
            Reason::Locked,
            WaitingForLock,
        ),
        (
            Side::Local,
            3,
            "past",
            Reason::PreviouslyLocked,
            WaitingForReturn,
        ),
        (
            Side::Second,
            3,
            "unknown",
            Reason::Unknown,
            WaitingForReturn,
        ),
        (
            Side::Second,
            3,
            "end",
            Reason::Disconnected,
            WaitingForReturn,
        ),
        (
            Side::Second,
            4,
            "gapLocked",
            Reason::CoverageLost,
            VerifyClear,
        ),
        (
            Side::Second,
            33,
            "past",
            Reason::PreviouslyLocked,
            VerifyClear,
        ),
        (
            Side::Local,
            33,
            "sampledLocked",
            Reason::Locked,
            VerifyClear,
        ),
    ] {
        let mut a = clear;
        let mut b = target;
        if side == Side::Local {
            a[index] = tag
        } else {
            b[index] = tag
        }
        let mut last = None;
        let result = observe_lock_cycle(host(&a), Some(host(&b)), |p| last = Some(p)).await;
        assert_eq!(
            result,
            Err(WatchEnd::Observer(Stop { side, reason })),
            "{index} {tag}"
        );
        assert_eq!(last, Some(phase));
    }
}

#[tokio::test(start_paused = true)]
async fn supervised_cycle_never_extends_the_deadline_or_joins_separate_locks() {
    use CyclePhase::*;
    for (lock, phase) in [(None, WaitingForLock), (Some(220), VerifyClear)] {
        let mut samples = [OK; 260];
        samples[0] = FIRST;
        if let Some(index) = lock {
            samples[index] = "sampledLocked"
        }
        let start = tokio::time::Instant::now();
        let mut last = None;
        let result = observe_lock_cycle(host(&samples), None, |p| last = Some(p)).await;
        assert_eq!(result, Err(WatchEnd::Timeout));
        assert_eq!(last, Some(phase));
        assert_eq!(start.elapsed(), Duration::from_secs(120));
    }
    let local = host(&[FIRST, OK, OK, "delayedSample"]);
    let second = host(&[FIRST, OK, "sampledLocked", OK, "sampledLocked"]);
    let mut last = None;
    let result = observe_lock_cycle(local, Some(second), |p| last = Some(p)).await;
    assert_eq!(
        result,
        Err(WatchEnd::Observer(Stop {
            side: Side::Second,
            reason: Reason::Locked
        }))
    );
    assert_eq!(last, Some(WaitingForReturn));
}
