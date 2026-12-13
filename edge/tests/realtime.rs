use devkey_edge::realtime::{MAX_FRAME, Turn, origin};
use serde_json::{Value, json};
const KEY: &str = "synthetic_realtime_key";
const MODEL: &str = "test-model";
fn create() -> Value {
    json!({"type":"response.create","response":{"output_modalities":["text"],"max_output_tokens":64,"input":[{"type":"message","role":"user","content":[{"type":"input_text","text":"测试"}]}]}})
}
fn receive(t: &mut Turn, event: Value) -> Option<Vec<String>> {
    t.receive(&event.to_string(), MODEL, KEY)
}
fn hello() -> Value {
    json!({"type":"session.created","session":{"model":MODEL,"secret":KEY}})
}
fn ready() -> Turn {
    let mut t = Turn::default();
    assert_eq!(
        receive(&mut t, hello()).unwrap(),
        [json!({"type":"session.created","session":{"model":MODEL}}).to_string()]
    );
    t
}
fn active() -> Turn {
    let mut t = ready();
    let request: Value = serde_json::from_str(&t.submit(&create().to_string()).unwrap()).unwrap();
    assert_eq!(request["response"]["input"], create()["response"]["input"]);
    assert_eq!(request["response"]["conversation"], "none");
    assert_eq!(request["response"]["tools"], json!([]));
    assert_eq!(request["response"]["tool_choice"], "none");
    let started =
        json!({"type":"response.created","response":{"id":"r","status":"in_progress","extra":KEY}});
    assert_eq!(
        receive(&mut t, started).unwrap(),
        [r#"{"type":"response.created"}"#]
    );
    t
}
fn delta(s: &str) -> Value {
    json!({"type":"response.output_text.delta","response_id":"r","delta":s})
}
fn end(s: &str) -> Value {
    json!({"type":"response.output_text.done","response_id":"r","text":s})
}
fn done() -> Value {
    json!({"type":"response.done","response":{"status":"completed","id":"r","extra":KEY}})
}
#[test]
fn realtime_one_text_request_only() {
    assert_eq!(
        origin(MODEL).unwrap(),
        "https://api.openai.com/v1/realtime?model=test-model"
    );
    for m in ["", "/", "a&key=x", "other?q", "sk-x", "a#x"] {
        assert!(origin(m).is_none())
    }
    let raw = create().to_string();
    assert!(Turn::default().submit(&raw).is_none());
    assert!(active().submit(&raw).is_none());
    for bad in [
        raw.replace("\"role\":", "\"role\":\"user\",\"role\":"),
        format!("{}{}", " ".repeat(8192), raw),
    ] {
        assert!(ready().submit(&bad).is_none());
    }
    for (field, value) in [
        ("/type", json!("session.update")),
        ("/response/output_modalities", json!(["text", "audio"])),
        ("/response/max_output_tokens", json!(0)),
        ("/response/max_output_tokens", json!(65)),
        ("/response/input/0/role", json!("system")),
        ("/response/input/0/content/0", json!(["input_text", "hi"])),
        ("/response/input/0/content/0/text", json!("测".repeat(1366))),
        ("/response/input/0/content/0/text", json!("\0")),
    ] {
        let mut input = create();
        *input.pointer_mut(field).unwrap() = value;
        assert!(ready().submit(&input.to_string()).is_none(), "{field}");
    }
    for field in [
        "",
        "/response",
        "/response/input/0",
        "/response/input/0/content/0",
    ] {
        let mut input = create();
        input.pointer_mut(field).unwrap()["tools"] = json!([]);
        assert!(ready().submit(&input.to_string()).is_none());
    }
}
#[test]
fn realtime_response_order_and_identity() {
    let mut bad = hello();
    bad["session"]["model"] = json!("other");
    assert!(receive(&mut Turn::default(), bad).is_none());
    assert!(receive(&mut ready(), delta("x")).is_none());
    let mut wrong = delta("x");
    wrong["response_id"] = json!("wrong");
    for event in [
        hello(),
        wrong,
        end(""),
        done(),
        json!({"type":"response.output_item.added","response_id":"r","item":{"type":"function_call"}}),
    ] {
        assert!(receive(&mut active(), event).is_none());
    }
    let mut t = active();
    receive(&mut t, delta("ok")).unwrap();
    assert!(receive(&mut t, end("wrong")).is_none());
    let mut partial = done();
    partial["response"]["status"] = json!("incomplete");
    let mut swapped = done();
    swapped["response"]["id"] = json!("another");
    for bad in [partial, swapped, delta("late"), end("ok")] {
        let mut t = active();
        receive(&mut t, delta("ok")).unwrap();
        receive(&mut t, end("ok")).unwrap();
        assert!(receive(&mut t, bad).is_none());
        assert!(!t.complete());
    }
}
#[test]
fn realtime_no_cross_frame_credentials() {
    for s in [KEY, "sk-", "sk1."] {
        for i in 1..s.len() {
            let mut t = active();
            assert!(receive(&mut t, delta(&s[..i])).unwrap().is_empty());
            assert!(receive(&mut t, delta(&s[i..])).is_none());
        }
    }
    let mut t = active();
    let mut messages = receive(&mut t, delta("你好sk")).unwrap();
    assert!(receive(&mut t, end("你好sk")).unwrap().is_empty());
    messages.extend(receive(&mut t, done()).unwrap());
    assert_eq!(
        messages,
        [
            json!({"type":"response.output_text.delta","delta":"你好"}).to_string(),
            json!({"type":"response.output_text.delta","delta":"sk"}).to_string(),
            json!({"type":"response.done","response":{"status":"completed"}}).to_string()
        ]
    );
    assert!(t.complete());
    assert!(receive(&mut t, done()).is_none());
    assert!(t.submit(&create().to_string()).is_none());
}
#[test]
fn realtime_frame_limits() {
    let mut t = Turn::default();
    let meta = json!({"type":"rate_limits.updated"}).to_string();
    let padded = format!("{meta:MAX_FRAME$}");
    assert!(t.receive(&format!("{padded} "), MODEL, KEY).is_none());
    for (frame, n) in [(meta, 128), (padded, 16)] {
        let mut t = Turn::default();
        for _ in 0..n {
            assert!(t.receive(&frame, MODEL, KEY).unwrap().is_empty());
        }
        assert!(t.receive(&frame, MODEL, KEY).is_none());
    }
    let mut t = active();
    receive(&mut t, delta(&"a".repeat(8192))).unwrap();
    assert!(receive(&mut t, delta("a")).is_none());
}
