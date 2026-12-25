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

#[test]
fn catalog_only_presets_are_fixed_and_separate_from_phone_proofs() {
    for (name, endpoint) in [
        ("xai", "https://api.x.ai/v1/models"),
        ("deepseek", "https://api.deepseek.com/v1/models"),
        ("elevenlabs", "https://api.elevenlabs.io/v1/models"),
        ("ark", "https://ark.cn-beijing.volces.com/api/v3/models"),
        ("openrouter", "https://openrouter.ai/api/v1/models"),
        (
            "gemini",
            "https://generativelanguage.googleapis.com/v1beta/models",
        ),
    ] {
        let r = route(name);
        let p = r.provider();
        assert_eq!(p.endpoint(), endpoint);
        assert_eq!(p.secret(), format!("{}_API_KEY", name.to_ascii_uppercase()));
        assert_eq!(serde_json::to_value(p).unwrap(), json!(name));
        assert!(r.matches(&p.audience(HOST)));
        assert!(!r.matches(&format!("{}?key=demo", p.audience(HOST))));
        assert!(p.credential(None, Some("sk1.fixture.test")).is_none());
        assert!(devkey_edge::phone::resource("demo", p, HOST).is_none());
    }
}
#[test]
fn catalog_models_validate_qualified_names_and_page_shapes() {
    use devkey_edge::{body_limit, filter_for};
    for (p, prefix) in [
        (Provider::Openrouter, "org/"),
        (Provider::Gemini, "models/"),
    ] {
        let gemini = p == Provider::Gemini;
        let page = |id: String, n| {
            serde_json::to_vec(&if gemini {
                json!({"nextPageToken":KEY,"models":vec![json!({"name":id,"extra":KEY});n]})
            } else {
                json!({"data":vec![json!({"id":id,"extra":KEY});n]})
            })
            .unwrap()
        };
        let id = format!("{prefix}test-v2:preview");
        let result = filter_for(p, &page(id.clone(), 1), KEY).unwrap();
        assert_eq!(
            serde_json::to_value(result).unwrap(),
            json!({"data":[{"id":id}]})
        );
        assert!(filter_for(p, &page(id.clone(), p.model_limit()), KEY).is_some());
        assert!(filter_for(p, &page(id, p.model_limit() + 1), KEY).is_none());
        for part in [
            "",
            "..",
            "sk1.demo",
            "sk-key",
            "a/b",
            "a?b",
            "a%2Fb",
            "\nb",
            "../example",
            KEY,
        ] {
            assert!(filter_for(p, &page(format!("{prefix}{part}"), 1), KEY).is_none());
        }
        assert!(filter_for(p, &page("test".to_string(), 1), KEY).is_none());
        assert!(filter_for(p, &vec![b' '; body_limit(p) + 1], KEY).is_none());
        assert!(filter_for(Provider::Openai, &page("org/model".into(), 1), KEY).is_none());
    }
    for bad in [
        r#"{"models":[{"name":"org/test"}]}"#,
        r#"{"models":[["models/test"]]}"#,
        r#"[[{"name":"models/test"}]]"#,
        r#"{"models":[{"name":"models/a","name":"models/b"}]}"#,
    ] {
        assert!(filter_for(Provider::Gemini, bad.as_bytes(), KEY).is_none());
    }
}

#[test]
fn elevenlabs_accepts_one_grant_and_only_for_its_own_catalog() {
    let p = Provider::Elevenlabs;
    let grant = "sk1.fixture.test";
    let header = "Bearer sk1.fixture.test";
    assert_eq!(p.catalog_credential(None, None, Some(grant)), Some(grant));
    assert_eq!(p.catalog_credential(Some(header), None, None), Some(grant));
    for other in [
        Provider::Openai,
        Provider::Gemini,
        Provider::Anthropic,
        Provider::Deepseek,
        Provider::Openrouter,
        Provider::Xai,
    ] {
        assert!(other.catalog_credential(None, None, Some(grant)).is_none());
        assert!(!route("elevenlabs").matches(&other.audience(HOST)));
    }
    assert!(
        p.catalog_credential(Some(header), None, Some(grant))
            .is_none()
    );
    assert!(
        p.catalog_credential(None, Some(grant), Some(grant))
            .is_none()
    );
    for bad in [KEY, header, "sk1.a.b, sk1.c.d", "sk1.a.\nb"] {
        assert!(p.catalog_credential(None, None, Some(bad)).is_none());
    }
    assert!(!devkey_catalog_routes::stream::model_valid(
        p,
        "eleven_multilingual_v2"
    ));
}

#[test]
fn elevenlabs_accepts_bounded_object_arrays_and_only_returns_ids() {
    let read = |bytes: &[u8]| devkey_edge::filter_for(Provider::Elevenlabs, bytes, KEY);
    let raw = serde_json::to_vec(&json!([
        {"model_id":"eleven_multilingual_v2","name":KEY,"languages":[{"name":KEY}]},
        {"model_id":"eleven_flash_v2_5","can_do_text_to_speech":true}
    ]))
    .unwrap();
    assert_eq!(
        serde_json::to_value(read(&raw).unwrap()).unwrap(),
        json!({
            "data":[{"id":"eleven_multilingual_v2"},{"id":"eleven_flash_v2_5"}]
        })
    );
    assert!(filter(&raw, KEY).is_none());
    for bad in [
        r#"{"data":[{"id":"a"}]}"#,
        r#"{"models":[{"model_id":"a"}]}"#,
        r#"[["a"]]"#,
        r#"[{"id":"a"}]"#,
        r#"[{"model_id":"a","model_id":"b"}]"#,
        r#"[{"model_id":"a"},{"model_id":null}]"#,
        r#"[{"model_id":"x/y"}]"#,
        r#"[{"model_id":"sk1.malformed"}]"#,
        r#"[{"model_id":"prefix_synthetic_12345678"}]"#,
    ] {
        assert!(read(bad.as_bytes()).is_none());
    }
    for n in [0, 512, 513, 2049] {
        let rows = serde_json::to_vec(&vec![json!({"model_id":"demo"}); n]).unwrap();
        assert_eq!(read(&rows).is_some(), n <= 512);
    }
}

#[test]
fn ark_catalog_binds_region_path_and_filters_provider_metadata() {
    use devkey_edge::filter_for;
    let r = route("ark");
    let p = Provider::Ark;
    assert_eq!(r.provider(), p);
    assert_eq!(
        p.audience(HOST),
        "https://catalog.example.com/ark/api/v3/models"
    );
    assert_eq!(
        p.endpoint(),
        "https://ark.cn-beijing.volces.com/api/v3/models"
    );
    assert!(r.matches(&p.audience(HOST)));
    assert!(!r.matches(p.endpoint()));
    for path in [
        "/ark/v1/models",
        "/ark/api/v3/models/",
        "/ark/api/v3/models/example",
        "/ark/api/v3/models?limit=1",
        "/ark/api/v3/chat/completions",
        "/ark/api/v3/embeddings",
        "/openai/v1/models",
    ] {
        assert!(!r.matches(&format!("https://{HOST}{path}")));
    }
    assert_eq!(
        p.catalog_credential(Some("Bearer sk1.fixture.test"), None, None),
        Some("sk1.fixture.test")
    );
    assert!(
        p.catalog_credential(None, None, Some("sk1.fixture.test"))
            .is_none()
    );
    let read = |b: &[u8]| filter_for(p, b, KEY);
    let page =
        json!({"object":"list","extra":KEY,"data":[{"id":"example-1.5-pro-001","owned_by":KEY}]});
    let clean = read(&serde_json::to_vec(&page).unwrap()).unwrap();
    assert_eq!(
        serde_json::to_value(clean).unwrap(),
        json!({"data":[{"id":"example-1.5-pro-001"}]})
    );
    for invalid in [
        json!({"models":[{"name":"models/test"}]}),
        json!([{"model_id":"other"}]),
        json!({"data":[{"id":"org/name"}]}),
        json!({"data":[{"id":"ok"},{"id":KEY}]}),
        json!({"data":vec![json!({"id":"ok"});513]}),
    ] {
        assert!(read(&serde_json::to_vec(&invalid).unwrap()).is_none());
    }
}

#[test]
fn fish_grant_only_matches_the_fixed_voice_catalog() {
    let route = route("fish");
    let p = route.provider();
    assert_eq!(p, Provider::Fish);
    assert_eq!(p.endpoint(), "https://api.fish.audio/model");
    assert_eq!(p.secret(), "FISH_AUDIO_KEY");
    assert_eq!(serde_json::to_value(p).unwrap(), json!("fish"));
    assert_eq!(p.audience(HOST), "https://catalog.example.com/fish/model");
    assert!(route.matches(&p.audience(HOST)));
    for other in [
        "model/",
        "model?self_only=true",
        "model/example",
        "model?page_number=2",
        "v1/models",
        "v1/tts",
        "v1/asr",
    ] {
        assert!(!route.matches(&format!("https://{HOST}/fish/{other}")));
    }
    assert!(devkey_edge::phone::resource("demo", p, HOST).is_none());
    assert!(
        p.catalog_credential(None, Some("sk1.example.test"), None)
            .is_none()
    );
    assert!(
        p.catalog_credential(None, None, Some("sk1.example.test"))
            .is_none()
    );
}

#[test]
fn fish_filters_private_unlisted_samples_and_author_metadata_before_returning_ids() {
    let read = |page: serde_json::Value| {
        devkey_edge::filter_for(Provider::Fish, &serde_json::to_vec(&page).unwrap(), KEY)
            .map(|v| serde_json::to_value(v).unwrap())
    };
    let public = json!({"_id":"abc123","visibility":"public","title":KEY,"samples":[{"audio":KEY}],"author":{"_id":KEY}});
    let private = json!({"_id":"hidden","visibility":"private"});
    let unlisted = json!({"_id":"shared","visibility":"unlist"});
    assert_eq!(
        read(json!({"items":[private,public,unlisted],"total":600,"next":KEY})),
        Some(json!({"data":[{"id":"abc123"}]}))
    );
    assert_eq!(
        read(json!({"items":[private,unlisted]})),
        Some(json!({"data":[]}))
    );
    assert!(read(json!({"items":vec![private;513]})).is_none());
    for page in [
        json!({"data":[{"id":"sample"}]}),
        json!([[public]]),
        json!({"items":[["abc123","public"]]}),
        json!({"items":[public,{"_id":"ambiguous"}]}),
        json!({"items":[public,{"visibility":"public","id":"ambiguous"}]}),
        json!({"items":[{"_id":"abc","visibility":"PUBLIC"}]}),
        json!({"items":[{"_id":"abc","visibility":true}]}),
        json!({"items":[{"_id":"sk-secret","visibility":"public"}]}),
        json!({"items":[{"_id":KEY,"visibility":"public"}]}),
        json!({"items":[{"_id":"unsafe/path","visibility":"public"}]}),
    ] {
        assert!(read(page).is_none());
    }
    assert!(
        devkey_edge::filter_for(
            Provider::Fish,
            br#"{"items":[{"_id":"sample","visibility":"private","visibility":"public"}]}"#,
            KEY
        )
        .is_none()
    );
}
