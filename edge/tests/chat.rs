use devkey_edge::chat::*;
use serde_json::json;
const MODEL: &str = "example-text";
const KEY: &str = "synthetic_key_123456";
fn delta(content: &str, reason: Option<&str>) -> String {
    let item = json!({"choices":[{"index":0,"delta":{"content":content},"finish_reason":reason}],"private":"hidden"});
    format!("data: {item}\r\n\r\n")
}
#[test]
fn one_pinned_prompt_and_cost_bound() {
    let req = json!({"model":MODEL,"max_completion_tokens":64,"stream":true,"messages":[{"role":"user","content":"你好"}]});
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(
            &request(req.to_string().as_bytes(), MODEL).unwrap()
        )
        .unwrap(),
        req
    );
    for raw in [
        json!([MODEL, true, 32, [["user", "x"]]]),
        json!({"model":MODEL,"stream":true,"max_completion_tokens":1,"messages":[["user","x"]]}),
    ] {
        assert!(request(raw.to_string().as_bytes(), MODEL).is_none());
    }
    for (field, value) in [
        ("model", json!("other")),
        ("stream", json!(false)),
        ("tools", json!([])),
        ("max_completion_tokens", json!(65)),
        ("max_completion_tokens", json!(0)),
        ("messages", json!([])),
        ("messages", json!([{"role":"system","content":"x"}])),
        (
            "messages",
            json!([{"role":"user","content":"a".repeat(4097)}]),
        ),
        (
            "messages",
            json!([{"role":"user","content":"x","name":"a"}]),
        ),
    ] {
        let mut bad = req.clone();
        bad[field] = value;
        assert!(request(bad.to_string().as_bytes(), MODEL).is_none())
    }
    assert!(
        request(
            req.to_string()
                .replacen('{', "{\"stream\":true,", 1)
                .as_bytes(),
            MODEL
        )
        .is_none()
    );
    assert!(request(&vec![0; MAX_INPUT + 1], MODEL).is_none());
}
#[test]
fn all_utf8_and_frame_boundaries_preserve_text() {
    let s = format!(
        ": ignored\r\n\r\n{}{}data: [DONE]\n\n",
        delta("中文🙂\n", None),
        delta("ends", Some("stop"))
    );
    let source = s.as_bytes();
    for pos in 0..=source.len() {
        let mut d = Decoder::default();
        let mut out = d.feed(&source[..pos], KEY, MODEL).unwrap();
        out.extend(d.feed(&source[pos..], KEY, MODEL).unwrap());
        let text = String::from_utf8(out).unwrap();
        assert!(d.done() && text.ends_with("data: [DONE]\n\n"));
        assert!(!text.contains("hidden") && !text.contains("ignored"));
        let joined = text
            .split("\n\n")
            .filter_map(|s| {
                serde_json::from_str::<serde_json::Value>(s.strip_prefix("data: ")?).ok()
            })
            .filter_map(|v| {
                v["choices"][0]["delta"]["content"]
                    .as_str()
                    .map(str::to_owned)
            })
            .collect::<String>();
        assert_eq!(joined, "中文🙂\nends")
    }
}
#[test]
fn split_credentials_are_withheld_before_release() {
    for secret in [KEY, "sk-", "sk1."] {
        for pos in 1..secret.len() {
            let mut d = Decoder::default();
            assert!(
                d.feed(delta(&secret[..pos], None).as_bytes(), KEY, MODEL)
                    .unwrap()
                    .is_empty()
            );
            assert!(
                d.feed(delta(&secret[pos..], None).as_bytes(), KEY, MODEL)
                    .is_none()
            );
        }
    }
    let mut d = Decoder::default();
    assert!(
        d.feed(
            delta(KEY, None).replace('_', "\\u005f").as_bytes(),
            KEY,
            MODEL
        )
        .is_none()
    );
}
#[test]
fn no_success_on_bad_or_truncated_sse() {
    for s in [
        "data: [DONE]\n\n",
        "data: {}\n\n",
        "data: a\ndata: b\n\n",
        "event: error\n\n",
        "data: \rbad\n\n",
        "data: {\"choices\":[]}\n\n",
        &delta("x", Some("tool_calls")),
        &delta("x", Some("content_filter")),
        &delta("x", None).replace("\"content\":", "\"tool_calls\":[] ,\"content\":"),
        &"x".repeat(16385),
    ] {
        assert!(Decoder::default().feed(s.as_bytes(), KEY, MODEL).is_none());
    }
    let mut d = Decoder::default();
    let data = d
        .feed(delta("ok", Some("stop")).as_bytes(), KEY, MODEL)
        .unwrap();
    assert!(!d.done() && !String::from_utf8(data).unwrap().contains("stop"));
    assert!(d.feed(delta("late", None).as_bytes(), KEY, MODEL).is_none());
    assert!(
        Decoder::default()
            .feed(&vec![0; MAX_STREAM + 1], KEY, MODEL)
            .is_none()
    );
    let mut d = Decoder::default();
    for _ in 0..128 {
        assert!(d.feed(delta("x", None).as_bytes(), KEY, MODEL).is_some())
    }
    assert!(d.feed(delta("x", None).as_bytes(), KEY, MODEL).is_none())
}
