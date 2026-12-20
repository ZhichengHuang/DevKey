use super::*;
use p256::ecdsa::signature::Verifier;

fn provider() -> Provider {
    Provider {
        sender: Sender {
            instance: random(),
            environment: "development".into(),
            topic: "dev.example.phone".into(),
        },
        team: "ABCDE01234".into(),
        key_id: "KEY0012345".into(),
        key: SigningKey::from_slice(&[3; 32]).unwrap(),
        cached: None,
    }
}
#[test]
fn jwt_is_scoped_cached_and_contains_no_grant_data() -> Result<()> {
    let mut p = provider();
    let a = p.bearer(100)?;
    assert!(a.is_sensitive());
    assert_eq!(a, p.bearer(2799)?);
    assert_ne!(a, p.bearer(2800)?);
    assert!(p.bearer(2799).is_err());
    let token = a.to_str()?.strip_prefix("bearer ").unwrap();
    let (input, sig) = token.rsplit_once('.').unwrap();
    let (head, body) = input.split_once('.').unwrap();
    let decode = |s: &str| serde_json::from_slice::<Value>(&B64.decode(s).unwrap()).unwrap();
    assert_eq!(decode(head), json!({"alg":"ES256","kid":"KEY0012345"}));
    assert_eq!(decode(body), json!({"iss":"ABCDE01234","iat":100}));
    p.key
        .verifying_key()
        .verify(input.as_bytes(), &Signature::from_slice(&B64.decode(sig)?)?)?;
    Ok(())
}
#[tokio::test]
async fn http2_alert_has_no_identifiers_or_approval_action_in_payload() -> Result<()> {
    let mut p = provider();
    let at = now();
    for token in ["", "001", "AA11", "ff?key=123", "../example", "00\n"] {
        assert!(
            p.request(&json!({"token":token,"until":at+30}), at)
                .is_err()
        );
    }
    let job = json!({"token":"ff0011","until":at+80});
    assert!(p.request(&job, at + 80).is_err());
    assert_eq!(p.host(), "api.sandbox.push.apple.com");
    p.sender.environment = "production".into();
    let (client, server) = tokio::io::duplex(8192);
    let h = tokio::spawn(async move {
        let mut server = h2::server::handshake(server).await.unwrap();
        let (req, mut tx) = server.accept().await.unwrap().unwrap();
        assert_eq!(req.method(), "POST");
        assert_eq!(req.uri(), "https://api.push.apple.com/3/device/ff0011");
        assert_eq!(req.headers()["apns-topic"], "dev.example.phone");
        assert_eq!(req.headers()["apns-push-type"], "alert");
        assert_eq!(req.headers()["apns-expiration"], "0");
        let body = req.into_body().data().await.unwrap().unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap(),
            json!({"aps":{"alert":{"title":"DevKey","body":"有待核对的申请。请打开 DevKey 并刷新。"},"sound":"default"}})
        );
        tx.send_response(http::Response::new(()), true).unwrap();
        let (req, mut tx) = server.accept().await.unwrap().unwrap();
        assert_eq!(req.headers()["apns-collapse-id"], "devkey-notice-v1");
        assert_eq!(req.headers()["apns-expiration"], "0");
        let body = req.into_body().data().await.unwrap().unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap(),
            json!({"aps":{"alert":{"title":"DevKey","body":"有新提示。请打开 DevKey 并刷新。"},"sound":"default"}})
        );
        tx.send_response(http::Response::new(()), true).unwrap();
        while server.accept().await.is_some() {}
    });
    let (tx, conn) = h2::client::handshake(client).await?;
    let drive = tokio::spawn(conn);
    let mut conn = Some(tx);
    assert_eq!(p.send(&mut conn, &job).await?, 200);
    let notice = json!({"token":"ff0011","until":at+8,"notice":true});
    assert_eq!(p.send(&mut conn, &notice).await?, 200);
    drop(conn);
    drive.abort();
    h.await?;
    Ok(())
}

#[test]
fn desktop_registration_is_bounded_and_stops_on_phone_disable() {
    let at = Duration::from_secs;
    let mut early = Enrollment::default();
    assert_eq!(early.update(false, at(0)), None);
    assert_eq!(early.update(false, at(299)), None);
    assert_eq!(early.update(true, at(300)), Some(ENDED));
    let mut active = Enrollment::default();
    assert_eq!(active.update(true, at(17)), Some(REGISTERED));
    assert_eq!(active.update(true, at(310)), None);
    assert_eq!(active.update(false, at(311)), Some(ENDED));
    let mut renewed = Enrollment::default();
    assert_eq!(renewed.update(true, at(250)), Some(REGISTERED));
    assert_eq!(renewed.update(true, at(28800)), Some(ENDED));
}
