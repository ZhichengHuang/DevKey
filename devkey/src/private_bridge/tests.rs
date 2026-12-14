use super::*;
use std::os::unix::fs::symlink;

struct Home(PathBuf);
impl Home {
    fn new() -> Self {
        let path = Path::new("/tmp").join(random());
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
}
impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn socket_restart_preserves_live_and_unrelated_files() {
    let root = Home::new();
    let preview = location(&root.0, false, true).unwrap();
    let system = location(&root.0, true, true).unwrap();
    assert_ne!(preview, system);
    let first = listen(&preview).await.unwrap();
    let system_listener = listen(&system).await.unwrap();
    assert!(listen(&preview).await.is_err());
    let client = UnixStream::connect(&preview).await.unwrap();
    assert_eq!(client.peer_cred().unwrap().uid(), uid());
    drop((client, first));
    let second = listen(&preview).await.unwrap();
    assert!(UnixStream::connect(&system).await.is_ok());
    drop((second, system_listener));
    fs::remove_file(&preview).unwrap();
    symlink(&system, &preview).unwrap();
    assert!(listen(&preview).await.is_err());
    assert_eq!(fs::read_link(&preview).unwrap(), system);
    fs::remove_file(&preview).unwrap();
    fs::write(&preview, b"keep").unwrap();
    assert!(listen(&preview).await.is_err());
    assert_eq!(fs::read(&preview).unwrap(), b"keep");
}

#[test]
fn private_directories_must_be_owned_unlinked_and_restrictive() {
    let root = Home::new();
    let dir = root.0.join(".devkey-bridge");
    assert!(location(&root.0, false, false).is_err());
    assert!(!dir.exists());
    symlink(&root.0, &dir).unwrap();
    assert!(location(&root.0, false, true).is_err());
    fs::remove_file(&dir).unwrap();
    location(&root.0, false, true).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(location(&root.0, false, true).is_err());
    assert!(location(&root.0, true, false).is_err());
}

#[test]
fn private_probe_rejects_ambiguous_or_encoded_http_replies() {
    let body = r#"{"noise":"example"}"#;
    let good = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    assert!(reply(good.as_bytes()).is_ok());
    for line in [
        "Content-Length: 19",
        "Content-Type: application/json",
        "Transfer-Encoding: chunked",
        "Content-Encoding: gzip",
    ] {
        assert!(
            reply(
                good.replace("\r\n\r\n", &format!("\r\n{line}\r\n\r\n"))
                    .as_bytes()
            )
            .is_err()
        );
    }
    for bad in [
        good.replace("200", "307"),
        good.replace("application/json", "text/html"),
        good.replace("Content-Length", "X-Length"),
        format!("{good}x"),
        good.replace("noise", "wrong"),
    ] {
        assert!(reply(bad.as_bytes()).is_err());
    }
}
