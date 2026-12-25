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

#[test]
fn paid_routes_pin_provider_path_secret_and_token_field() {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
    use ed25519_dalek::SigningKey;
    let issuer = B64.encode(SigningKey::from_bytes(&[7; 32]).verifying_key().as_bytes());
    for (mode, p, origin) in [
        ("chat-stream", "openai", ORIGIN),
        (
            "chat-ark",
            "ark",
            "https://ark.cn-beijing.volces.com/api/v3/chat/completions",
        ),
        ("chat-xai", "xai", "https://api.x.ai/v1/chat/completions"),
        (
            "chat-deepseek",
            "deepseek",
            "https://api.deepseek.com/v1/chat/completions",
        ),
        (
            "chat-openrouter",
            "openrouter",
            "https://openrouter.ai/api/v1/chat/completions",
        ),
    ] {
        let t = Target::from_mode(mode).unwrap();
        assert_eq!(t.endpoint(), origin);
        assert_eq!(t.secret(), format!("STREAM_{}_API_KEY", p.to_uppercase()));
        let r = t.route("stream.example.com", "demo", &issuer).unwrap();
        assert_eq!(r.provider().name(), p);
        let v1 = format!("https://stream.example.com/{p}/v1/chat/completions");
        if p == "ark" {
            assert!(r.matches("https://stream.example.com/ark/api/v3/chat/completions"));
            assert!(!r.matches(&v1));
            assert!(!r.matches("https://stream.example.com/ark/api/v3/models"));
        } else {
            assert!(r.matches(&v1));
        }
        assert!(!r.matches(&format!("https://stream.example.com/{p}/v1/models")));
        let model = if p == "openrouter" {
            "org/model-v2"
        } else {
            MODEL
        };
        let (field, other) = if p == "openai" {
            ("max_completion_tokens", "max_tokens")
        } else {
            ("max_tokens", "max_completion_tokens")
        };
        let body = json!({"model":model,"stream":true,(field):64,"messages":[{"role":"user","content":"test"}]});
        let encode = |body: &serde_json::Value| request_for(t, body.to_string().as_bytes(), model);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&encode(&body).unwrap()).unwrap(),
            body
        );
        for (name, value) in [
            (field, json!(0)),
            (field, json!(65)),
            (field, json!(-1)),
            (other, json!(null)),
            (other, json!(32)),
            ("provider", json!({"order":["other"]})),
            ("models", json!(["fallback"])),
            ("tools", json!([])),
        ] {
            let mut bad = body.clone();
            bad[name] = value;
            assert!(encode(&bad).is_none());
        }
        let mut wrong = body.clone();
        wrong.as_object_mut().unwrap().remove(field);
        wrong[other] = json!(1);
        assert!(encode(&wrong).is_none());
    }
    for bad in [
        "chat-gemini",
        "disabled",
        "chat-OpenAI",
        "chat-xai/",
        "account-pool",
    ] {
        assert!(Target::from_mode(bad).is_none());
    }
    for bad in [
        "openrouter/auto",
        "org/test:free",
        "org/test:online",
        "../x",
        "org/../other",
        "org/sk-key",
        "/x",
        "org//m",
        "x",
        "org/test?q",
    ] {
        assert!(!Target::Openrouter.valid_model(bad));
    }
}

#[test]
fn compatible_stream_hides_reasoning_and_allows_one_usage_trailer_after_finish() {
    let trailer = format!(
        "data: {}\n\n",
        json!({"choices":[],"usage":{"private":KEY}})
    );
    let reasoning = format!(
        "data: {}\n\n",
        json!({"choices":[{"index":0,"delta":{"reasoning_content":KEY}}]})
    );
    let end = delta("visible", Some("stop"));
    let done = "data: [DONE]\n\n";
    for t in [
        Target::Xai,
        Target::Openrouter,
        Target::Deepseek,
        Target::Ark,
    ] {
        let model = if t == Target::Openrouter {
            "org/test"
        } else {
            MODEL
        };
        let mut d = Decoder::new(t);
        for event in [&reasoning, &end, &trailer] {
            let emitted = String::from_utf8(d.feed(event.as_bytes(), KEY, model).unwrap()).unwrap();
            assert!(
                !emitted.contains(KEY) && !emitted.contains("stop") && !emitted.contains("usage")
            );
            assert!(!d.done());
        }
        let text = String::from_utf8(d.feed(done.as_bytes(), KEY, model).unwrap()).unwrap();
        assert!(text.contains("stop") && text.ends_with(done) && d.done());
        for bad in [
            trailer.clone(),
            format!("{end}{trailer}{trailer}"),
            format!("{end}{trailer}{end}"),
            format!("{end}data: {{\"choices\":[],\"usage\":{{}},\"error\":{{}}}}\n\n"),
            format!("{end}data: {{\"choices\":[]}}\n\n"),
            "data: {\"choices\":[{\"index\":0,\"delta\":[\"x\"]}]}\n\n".to_string(),
        ] {
            assert!(Decoder::new(t).feed(bad.as_bytes(), KEY, model).is_none());
        }
    }
    assert!(
        Decoder::default()
            .feed(format!("{end}{trailer}").as_bytes(), KEY, MODEL)
            .is_none()
    );
}
