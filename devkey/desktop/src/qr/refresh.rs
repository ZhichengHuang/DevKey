//! A snapshot of the latest authenticated inbox, tied to the visible QR.
//! No timer polls the service, and no value enters settings or approvals.
use super::*;
use nsh_base::button;
use std::{
    sync::mpsc,
    time::{Duration, SystemTime},
};

#[derive(Clone, Copy, PartialEq)]
struct Start(nsh_core::time::Instant, SystemTime);

impl Start {
    fn fresh(self, limit: Duration) -> bool {
        nsh_core::time::now() < self.0 + limit
            && self.1.elapsed().is_ok_and(|elapsed| elapsed < limit)
    }
}

const READY: &str = "先在 iPhone 点「刷新申请」，再对照两端三段刷新码。仅核对连接。";
const FAILED: &str = "无法核对。请确认服务和版本，重新显示配对二维码。";
const EMPTY: &str = "最近一分钟没有可对照的刷新码。请在 iPhone 再刷新一次。";

#[derive(Debug, PartialEq)]
enum Receipt {
    Empty,
    Code(String, Duration),
}

fn receipt(pair: &Pairing, value: &Value) -> Option<Receipt> {
    if value["version"] != 1
        || value["preview"] != !pair.system()
        || value["pairing"] != pair.code()
    {
        return None;
    }
    let millis = value["remainingMillis"].as_u64()?;
    let code = value.get("refreshCode")?;
    if code.is_null() && millis == 0 {
        return Some(Receipt::Empty);
    }
    let code = code.as_str()?;
    if !(1..=60000).contains(&millis) || !devkey_protocol::pairing::valid_refresh_code(code) {
        return None;
    }
    Some(Receipt::Code(
        format!("读取时的刷新码 · {code}"),
        Duration::from_millis(millis),
    ))
}

pub(super) fn panel(pair: Pairing) -> impl IntoElement {
    panel_with(pair, |system| crate::request(system, "refresh-check"))
}

fn panel_with(pair: Pairing, read: fn(bool) -> Option<Value>) -> impl IntoElement {
    let system = pair.system();
    let (tx, rx) = mpsc::channel::<(Start, Option<Value>)>();
    let pending = signal(None::<Start>);
    let shown = signal(None::<(Start, Duration)>);
    let label = signal(READY.to_owned());
    effect(move || {
        if lifecycle() != nsh_core::platform::Lifecycle::Active {
            pending.set(None);
            shown.set(None);
            label.set(READY.to_owned());
        }
    });
    set_interval(Duration::from_millis(200), move || {
        while let Ok((start, result)) = rx.try_recv() {
            if pending.get() != Some(start) {
                continue;
            }
            pending.set(None);
            match result.as_ref().and_then(|v| receipt(&pair, v)) {
                Some(Receipt::Code(text, limit)) => {
                    shown.set(Some((start, limit)));
                    label.set(text);
                }
                Some(Receipt::Empty) => label.set(EMPTY.to_owned()),
                None => label.set(FAILED.to_owned()),
            }
        }
        // Measure from before the IPC call to include queueing and sleep.
        if shown
            .get()
            .is_some_and(|(start, limit)| !start.fresh(limit))
        {
            shown.set(None);
            label.set(READY.to_owned());
        }
    });
    view()
        .gap_2()
        .items_center()
        .child(text(move || label.get()))
        .child(
            button()
                .p_2()
                .on_press(move || {
                    if pending.get().is_some()
                        || lifecycle() != nsh_core::platform::Lifecycle::Active
                    {
                        return;
                    }
                    let tx = tx.clone();
                    let start = Start(nsh_core::time::now(), SystemTime::now());
                    pending.set(Some(start));
                    shown.set(None);
                    label.set("正在读取本机服务…".into());
                    if std::thread::Builder::new()
                        .spawn(move || {
                            let _ = tx.send((start, read(system)));
                        })
                        .is_err()
                    {
                        pending.set(None);
                        label.set(FAILED.to_owned());
                    }
                })
                .child(text("对照 iPhone 刷新码")),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pairing() -> Pairing {
        let id = "00000000-0000-4000-8000-000000000001";
        let pin = devkey_protocol::wire::Identity::load(&[7; 32])
            .unwrap()
            .public();
        Pairing::new("test.example.org", &format!("{id}.{pin}"), true).unwrap()
    }

    fn sample() -> Value {
        json!({"version":1,"pairing":pairing().code(),"preview":false,
            "remainingMillis":30000,"refreshCode":"FFFF-0123-ABCD"})
    }

    #[test]
    fn refresh_checks_identity_mode_lifetime_and_format() {
        let pair = pairing();
        for (key, bad) in [
            ("pairing", json!("different")),
            ("preview", json!(true)),
            ("version", json!(2)),
            ("remainingMillis", json!(60001)),
            ("remainingMillis", json!(0)),
            ("refreshCode", json!("ffff-0123-abcd")),
            ("refreshCode", json!("FFFF-0123-ABCD\n")),
            ("refreshCode", json!("F-FFF0123-ABCD")),
            ("refreshCode", json!(null)),
        ] {
            let mut value = sample();
            value[key] = bad;
            assert!(receipt(&pair, &value).is_none());
        }
        let mut empty = sample();
        empty["refreshCode"] = Value::Null;
        empty["remainingMillis"] = json!(0);
        assert_eq!(receipt(&pair, &empty), Some(Receipt::Empty));
    }

    #[component]
    fn TestPanel() -> impl IntoElement {
        panel_with(pairing(), |system| system.then(sample))
    }
    #[test]
    fn refresh_code_requires_click_and_expires() {
        let mut config = nsh_engine::EngineConfig::new(nsh_engine::Root::of::<TestPanel>());
        config.clock = nsh_core::time::Clock::manual(SystemTime::UNIX_EPOCH);
        let mut app = nsh_testing::Headless::start(config).unwrap();
        app.first_render().unwrap();
        app.pause_clock().unwrap();
        app.wait_for(READY).unwrap();
        let code = "读取时的刷新码 · FFFF-0123-ABCD";
        assert!(!app.shows(code));
        app.press("对照 iPhone 刷新码").unwrap();
        for _ in 0..50 {
            std::thread::sleep(Duration::from_millis(10));
            app.fast_forward(Duration::from_millis(201)).unwrap();
            if app.shows(code) {
                break;
            }
        }
        assert!(app.shows(code));
        app.fast_forward(Duration::from_secs(31)).unwrap();
        assert!(!app.shows(code));
        app.wait_for(READY).unwrap();
    }
}
