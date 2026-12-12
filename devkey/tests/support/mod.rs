//! Simulated phone for tests against a real loopback bridge.
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    time::Duration,
};

pub fn signed(key: &SigningKey, action: &str, id: &str, message: &str) -> Value {
    let sig: Signature = key.sign(message.as_bytes());
    json!({"action":action,"id":id,"signature":B64.encode(sig.to_der())})
}
pub fn raw_post(address: SocketAddr, body: &Value, expected: u16) -> Value {
    assert!(address.ip().is_loopback());
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(5)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let text = body.to_string();
    write!(stream,"POST /devkey/v2 HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",text.len(),text).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    assert!(
        response.starts_with(&format!("HTTP/1.1 {expected} ")),
        "{response}"
    );
    if expected == 200 {
        serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap()
    } else {
        Value::Null
    }
}
pub fn encrypted(pin: &str, address: SocketAddr, p: &Value, expected: u16) -> Value {
    let (body, pending) =
        devkey_protocol::wire::start(pin, &serde_json::to_vec(p).unwrap()).unwrap();
    let outer = raw_post(address, &serde_json::to_value(body).unwrap(), expected);
    if expected != 200 {
        return Value::Null;
    }
    assert!(outer.get("grants").is_none());
    let plain = pending
        .finish(&serde_json::from_value(outer).unwrap())
        .unwrap();
    serde_json::from_slice(&plain).unwrap()
}
