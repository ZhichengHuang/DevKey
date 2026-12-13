use super::*;
use ed25519_dalek::{Signer, SigningKey};
const HOST: &str = "stream.example.org";
const MODEL: &str = "example-text";
const MODE: &str = "chat-deepseek";
fn token(key: &SigningKey, claims: &serde_json::Value) -> String {
    let signed = format!("sk1.{}", B64.encode(claims.to_string()));
    format!(
        "{signed}.{}",
        B64.encode(key.sign(signed.as_bytes()).to_bytes())
    )
}
#[test]
fn only_exact_single_target_grants_are_sent() {
    let key = SigningKey::from_bytes(&[17; 32]);
    let issuer = B64.encode(key.verifying_key().as_bytes());
    for bad in [
        "127.0.0.1",
        "stream.example.org:443",
        "https://stream.example.org",
        "a..org",
        "a.test/",
    ] {
        assert!(Config::new(bad, "demo", MODE, MODEL, &issuer).is_none());
    }
    let c = Config::new(HOST, "demo", MODE, MODEL, &issuer).unwrap();
    let claims = json!({"v":1,"iat":100,"exp":220,"env":"demo","gid":"cg-demo","p":["deepseek"],"aud":c.url,"kid":"unused"});
    let grant = token(&key, &claims);
    assert_eq!(c.verify(&grant, 100), Some(220));
    assert_eq!(c.verify(&grant, 220), None);
    assert_eq!(c.verify(&grant, 99), None);
    assert!(
        c.verify(&token(&SigningKey::from_bytes(&[18; 32]), &claims), 101)
            .is_none()
    );
    for (name, value) in [
        ("iat", json!(0)),
        ("exp", json!(221)),
        ("env", json!("elsewhere")),
        ("gid", json!("cg-")),
        ("gid", json!("cg-illegal/")),
        ("aud", json!([c.url])),
        (
            "aud",
            json!("https://stream.example.org/deepseek/v1/models"),
        ),
        ("p", json!(["openai"])),
        ("p", json!(["deepseek", "xai"])),
        ("unknown", json!(1)),
    ] {
        let mut bad = claims.clone();
        bad[name] = value;
        assert!(c.verify(&token(&key, &bad), 101).is_none());
    }
    for (text, max_tokens) in [
        (" ", 1),
        ("hi", 0),
        ("hi", 65),
        ("sk1.invalid", 1),
        ("sk-private", 8),
    ] {
        assert!(
            c.body(&Input {
                grant: grant.clone(),
                text: text.into(),
                max_tokens
            })
            .is_none()
        );
    }
}
fn chunk(delta: serde_json::Value, end: Option<&str>) -> String {
    format!(
        "data: {}\n\n",
        json!({"object":"chat.completion.chunk","model":MODEL,"choices":[{"index":0,"delta":delta,"finish_reason":end}]})
    )
}
#[test]
fn interrupted_streams_and_credential_echoes_never_release_text() {
    let first = chunk(json!({"content":"你好"}), None);
    let stop = chunk(json!({}), Some("length"));
    let done = "data: [DONE]\n\n";
    let ok = format!("{first}{stop}{done}");
    let parsed: serde_json::Value =
        serde_json::from_str(&answer(ok.as_bytes(), MODEL).unwrap()).unwrap();
    assert_eq!(
        parsed,
        json!({"model":MODEL,"text":"你好","finishReason":"length"})
    );
    assert!(answer(ok.as_bytes(), "other").is_none());
    let leak = chunk(json!({"content":"sk"}), None) + &chunk(json!({"content":"1.fake"}), None);
    for bad in [
        format!("{first}{stop}"),
        format!("{first}{done}"),
        format!("{leak}{stop}{done}"),
        format!("{ok}{done}"),
        format!("{stop}{first}{done}"),
        format!("{first}data: {{\"error\":{{}}}}\n\n{done}"),
        ok.replace("length", "tool_calls"),
        ok.replace("\"content\"", "\"tool_calls\""),
    ] {
        assert!(answer(bad.as_bytes(), MODEL).is_none());
    }
}

#[test]
#[ignore = "uses isolated Worker and loopback adapter only"]
fn isolated_client() {
    let read = |key| std::env::var(key).unwrap();
    let mode = read("STREAM_TEST_MODE");
    let model = if mode == "chat-openrouter" {
        "org/example-text"
    } else {
        MODEL
    };
    let c = Config::new(HOST, "demo", &mode, model, &read("STREAM_TEST_PUBLIC")).unwrap();
    let input = Input {
        grant: read("STREAM_TEST_FIXTURE"),
        text: "测试".into(),
        max_tokens: 32,
    };
    let transport = Transport {
        loopback: Some(read("STREAM_TEST_ADDR").parse().unwrap()),
    };
    let answer = transport.send(&c, &input);
    match read("STREAM_TEST_EXPECT").as_str() {
        "ok" => assert_eq!(
            serde_json::from_str::<serde_json::Value>(&answer.unwrap()).unwrap(),
            json!({"model":model,"text":"测试🙂","finishReason":"stop"})
        ),
        "lost" => assert_eq!(answer.unwrap_err(), LOST),
        "denied" => assert_eq!(answer.unwrap_err(), DENIED),
        _ => panic!("invalid fixture"),
    }
}
