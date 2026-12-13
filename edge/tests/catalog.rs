use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use devkey_edge::{Provider, Route, filter, valid_key};
use devkey_gateway::Error;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::json;

const HOST: &str = "catalog.example.com";
const KEY: &str = "synthetic_12345678";

fn public() -> String {
    B64.encode(SigningKey::from_bytes(&[42; 32]).verifying_key().as_bytes())
}
fn route(provider: &str) -> Route {
    Route::new(HOST, "demo", provider, &public()).unwrap()
}
#[test]
fn route_is_fixed_and_has_no_url_or_method_override() {
    let r = route("openai");
    assert_eq!(r.provider().endpoint(), "https://api.openai.com/v1/models");
    assert_eq!(r.provider().secret(), "OPENAI_API_KEY");
    assert_eq!(route("anthropic").provider().secret(), "ANTHROPIC_API_KEY");
    let url = "https://catalog.example.com/openai/v1/models";
    assert!(r.matches(url));
    assert!(!route("anthropic").matches(url));
    for suffix in ["/", "?", "#", "?key=raw", "%2fanything", "/../messages"] {
        assert!(!r.matches(&format!("{url}{suffix}")));
    }
    for host in [
        "a",
        "a.b.",
        "a..b",
        "-a.b",
        "a.B",
        "a.b/",
        "a.b:443",
        "a.b@c.d",
        "https://a.b",
        "*.b",
        "a.b?",
    ] {
        assert!(Route::new(host, "demo", "openai", &public()).is_none())
    }
    assert!(Route::new(HOST, "", "openai", &public()).is_none());
    assert!(Route::new(HOST, "demo", "other", &public()).is_none());
    assert!(Route::new(HOST, "demo", "openai", "not-a-key").is_none());
}
#[test]
fn a_single_credential_source_is_mandatory() {
    let value = "sk1.fixture.test";
    for provider in [Provider::Openai, Provider::Anthropic] {
        assert_eq!(
            provider.credential(Some("Bearer sk1.fixture.test"), None),
            Some(value)
        );
        assert!(
            provider
                .credential(Some("Bearer sk1.fixture.test"), Some(value))
                .is_none()
        );
        assert!(provider.credential(None, None).is_none());
        for bad in [
            "sk1.a.b",
            "Bearer real",
            "Basic sk1.a.b",
            "Bearer sk1.a.b,sk1.a.b",
            "Bearer sk1.a.b\n",
        ] {
            assert!(provider.credential(Some(bad), None).is_none())
        }
    }
    assert_eq!(
        Provider::Anthropic.credential(None, Some(value)),
        Some(value)
    );
    assert!(Provider::Openai.credential(None, Some(value)).is_none());
}
#[test]
fn exact_grant_lifetime_and_revocation_deadlines() {
    let signer = SigningKey::from_bytes(&[42; 32]);
    let issue = |exp| {
        let claims = json!({"v":1,"env":"demo","p":["openai"],"iat":1000,"exp":exp,
            "gid":"cg-sample000123","aud":"https://catalog.example.com"});
        let signed = format!("sk1.{}", B64.encode(serde_json::to_vec(&claims).unwrap()));
        format!(
            "{signed}.{}",
            B64.encode(signer.sign(signed.as_bytes()).to_bytes())
        )
    };
    let r = route("openai");
    let token = issue(1300);
    let list = br#"{"at":1179999,"revoked":[]}"#;
    assert_eq!(r.check(&token, Some(list), 1299999), Ok(()));
    assert_eq!(r.check(&token, Some(list), 1300000), Err(Error::Denied));
    assert_eq!(
        r.check(&issue(1301), Some(list), 1299999),
        Err(Error::Denied)
    );
    assert_eq!(
        route("anthropic").check(&token, Some(list), 1299999),
        Err(Error::Denied)
    );
    for store in [
        None,
        Some(br#"{"at":1179998,"revoked":[]}"#.as_slice()),
        Some(br#"{"at":1300000,"revoked":[]}"#),
    ] {
        assert_eq!(
            r.check(&token, store, 1299999),
            Err(Error::RevocationsUnavailable)
        );
    }
    assert_eq!(
        r.check(
            &token,
            Some(br#"{"at":1299999,"revoked":["cg-sample000123"]}"#),
            1299999
        ),
        Err(Error::Denied)
    );
}
#[test]
fn only_bounded_model_identifiers_leave_the_worker() {
    let ids = |data| {
        filter(
            &serde_json::to_vec(&json!({"data":data,"extra":KEY})).unwrap(),
            KEY,
        )
    };
    let ok = ids(vec![json!({"id":"model-1:demo","owned_by":KEY})]).unwrap();
    assert_eq!(
        serde_json::to_value(ok).unwrap(),
        json!({"data":[{"id":"model-1:demo"}]})
    );
    for id in [
        KEY,
        "",
        "sk-secret",
        "sk1.a.b",
        "%2F",
        "a\nb",
        "_invalid",
        &"a".repeat(129),
    ] {
        assert!(ids(vec![json!({"id":id})]).is_none());
    }
    assert!(ids(vec![json!({"id":"a"}); 512]).is_some());
    assert!(ids(vec![json!({"id":"a"}); 513]).is_none());
    assert!(filter(br#"{"data":[{"id":"a","id":"b"}]}"#, KEY).is_none());
    for bad in [
        "",
        "short",
        "sk1.invalid.token",
        "has whitespace in the key",
        &"x".repeat(513),
    ] {
        assert!(!valid_key(bad));
    }
}
#[test]
fn admission_budget_groups_privacy_addresses_by_route() {
    let r = route("anthropic");
    let ip = "192.0.2.1";
    assert_eq!(r.ingress_key(ip), r.ingress_key("::ffff:192.0.2.1"));
    assert_ne!(r.ingress_key(ip), route("openai").ingress_key(ip));
    assert!(r.ingress_key("192.0.2.1, 192.0.2.2").is_none());
    assert_eq!(r.ingress_key("2001:db8::1"), r.ingress_key("2001:db8::2"));
    assert_ne!(r.ingress_key("2001:db8::1"), r.ingress_key("2001:db8:1::1"));
}
