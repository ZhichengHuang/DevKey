//! Visible alerts only. No background fetch, custom approval actions,
//! device token persistence or clipboard. Register afresh on user request.
use super::*;
use futures_channel::oneshot::{self, Sender};
use nsh_platform_ios::{ApplicationEvent, on_application_event};
use objc2::MainThreadMarker;
use objc2_foundation::NSBundle;
use objc2_ui_kit::UIApplication;
use std::sync::{Mutex, Once};

static PENDING: Mutex<Option<Sender<Option<String>>>> = Mutex::new(None);

pub(crate) fn install() {
    static INSTALL: Once = Once::new();
    if MainThreadMarker::new().is_none() {
        return;
    }
    INSTALL.call_once(|| {
        on_application_event(|event| {
            let token = match event {
                ApplicationEvent::RegisteredForRemoteNotifications { device_token, .. } => {
                    use std::fmt::Write;
                    Some(device_token.iter().fold(String::new(), |mut s, b| {
                        let _ = write!(s, "{b:02x}");
                        s
                    }))
                }
                ApplicationEvent::FailedToRegisterForRemoteNotifications { .. } => None,
                _ => return,
            };
            if let Some(tx) = PENDING.lock().ok().and_then(|mut slot| slot.take()) {
                let _ = tx.send(token);
            }
        })
    });
}

pub(super) async fn token(topic: &str) -> Result<String> {
    ensure!(
        NSBundle::mainBundle()
            .bundleIdentifier()
            .is_some_and(|id| id.to_string() == topic),
        "wrong topic"
    );
    ensure!(
        request_notification_permission().await.as_str() == "granted",
        "notification permission required"
    );
    let (tx, rx) = oneshot::channel();
    *PENDING
        .lock()
        .map_err(|_| anyhow::anyhow!("registration unavailable"))? = Some(tx);
    run_on_main_thread(|| {
        if let Some(mtm) = MainThreadMarker::new() {
            UIApplication::sharedApplication(mtm).registerForRemoteNotifications();
        }
    })
    .await
    .map_err(|_| anyhow::anyhow!("registration unavailable"))?;
    rx.await?.context("registration rejected")
}
