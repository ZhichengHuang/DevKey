//! Reminders are independent of approvals. A tap on a push never
//! selects a Mac, sends an inbox request or authorizes an operation.
use super::{Book, connection, enclave, now, send, sites::Site, wait};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use devkey_protocol::{
    Phone,
    alerts::{ACTION, LIFETIME, Trigger},
};
use nsh_base::{button, theme};
use nsh_core::prelude::*;
use std::time::Duration;

#[cfg(target_os = "ios")]
pub(super) mod ios;
#[cfg(not(target_os = "ios"))]
mod ios {
    pub(super) async fn token(_: &str) -> anyhow::Result<String> {
        #[cfg(test)]
        return Ok("00ab12".into());
        #[cfg(not(test))]
        anyhow::bail!("requires iPhone")
    }
}

#[derive(Clone, Copy)]
enum Action {
    Check,
    Once(Trigger),
    Enable,
    Disable,
}

async fn exchange(site: Site, book: Book, action: Action) -> Result<&'static str> {
    let (url, mac, pin) = connection(&site.host, &site.code)?;
    let verify = || -> Result<()> {
        ensure!(
            site.verified_mode()
                && book.selected(&site.host, &site.code) == Some(&site)
                && Book::load()? == book,
            "site changed"
        );
        Ok(())
    };
    verify()?;
    let inbox = wait::read(site.clone()).await?;
    book.verified(&site.host, &site.code, &inbox)?;
    let Some(offer) = &inbox.alerts else {
        return Ok("提醒未启用。请先在此 Mac 启动新版提醒发送进程。");
    };
    ensure!(offer.valid(), "unexpected offer");
    if matches!(action, Action::Check | Action::Once(_)) {
        let screen = inbox.lock_alert_armed || inbox.lock_alert_challenge.is_some();
        let file = inbox.file_alert_armed || inbox.file_alert_challenge.is_some();
        ensure!(
            !(screen && file)
                && !(inbox.lock_alert_armed && inbox.lock_alert_challenge.is_some())
                && !(inbox.file_alert_armed && inbox.file_alert_challenge.is_some()),
            "ambiguous reminder"
        );
    }
    let enable = match action {
        Action::Check => {
            return Ok(if offer.until > now() && inbox.lock_alert_armed {
                "已登记审批提醒，本次共享的锁屏提醒尚未发送。"
            } else if offer.until > now() && inbox.file_alert_armed {
                "已登记审批提醒，本次共享的钥匙串锁定提醒尚未发送。"
            } else if offer.until > now() {
                "已登记提醒，实际送达取决于 Apple 和设备设置。"
            } else {
                "Mac 发送进程在线，尚未登记提醒。"
            });
        }
        Action::Once(trigger) => {
            let at = now();
            if offer.until <= at {
                return Ok(if trigger == Trigger::Screen {
                    "请先开启审批提醒，再为本次共享登记锁屏提醒。"
                } else {
                    "请先开启审批提醒，再为本次共享登记钥匙串锁定提醒。"
                });
            }
            if inbox.lock_alert_armed || inbox.file_alert_armed {
                return Ok("本次共享已开启一次提醒，无需重复登记。");
            }
            let challenge = if trigger == Trigger::Screen {
                let Some(challenge) = &inbox.lock_alert_challenge else {
                    return Ok(
                        "请在 Mac 核对手机，选择允许提醒的共享。打包时可展开「打包时也需要锁屏提醒」。每次共享最多提醒一次。",
                    );
                };
                challenge
            } else {
                let Some(challenge) = &inbox.file_alert_challenge else {
                    return Ok("请在 Mac 的「打包时只需钥匙串锁定提醒」中开启共享。");
                };
                if inbox.unlocked_file_trigger() != Some(trigger) {
                    return Ok("无法核实对应钥匙串已解锁。请核对 Mac 共享类型和文件状态。");
                }
                challenge
            };
            if inbox.lock_hint != Some(crate::ScreenLockHint::NoLockSignal) {
                return Ok("请先核对原桌面，在 Mac 锁屏前开启本次提醒。");
            }
            let active = || lifecycle() == nsh_core::platform::Lifecycle::Active;
            verify()?;
            ensure!(active(), "inactive");
            let id = format!("{at}:{challenge}");
            let message = offer.reminder_message(trigger, &mac, &id)?;
            let started = nsh_core::time::now();
            let signature = B64.encode(enclave::sign(true, message.as_bytes())?);
            verify()?;
            let after = now();
            ensure!(
                active()
                    && (at..=at + 30).contains(&after)
                    && after < offer.until
                    && nsh_core::time::now() < started + Duration::from_secs(30),
                "stale signature"
            );
            let signed = Phone {
                action: trigger.action().into(),
                id,
                signature,
            };
            let reply: serde_json::Value = serde_json::from_str(&send(url, &pin, &signed).await?)?;
            verify()?;
            ensure!(
                active()
                    && reply["mac"] == mac
                    && reply["id"] == signed.id
                    && reply["nonce"] == offer.nonce
                    && reply["armed"] == true,
                "unexpected acknowledgment"
            );
            return Ok(match trigger {
                Trigger::Screen => "已开启本次共享的锁屏提醒，最多一次。收到后请手动刷新。",
                Trigger::DefaultFile => "已开启默认钥匙串锁定提醒，最多一次。收到后请手动刷新。",
                Trigger::SelectedFile => "已开启所选钥匙串锁定提醒，最多一次。收到后请手动刷新。",
            });
        }
        Action::Enable => true,
        Action::Disable => false,
    };
    let token = if enable {
        let Ok(token) = ios::token(&offer.topic).await else {
            return Ok("无法注册提醒。请检查通知权限、Bundle ID、推送签名和网络。");
        };
        token
    } else {
        "off".into()
    };
    verify()?;
    let id = format!("{}:{token}", now());
    let message = offer.message(&mac, &id)?;
    let signature = B64.encode(enclave::sign(true, message.as_bytes())?);
    verify()?;
    let signed = Phone {
        action: ACTION.into(),
        id,
        signature,
    };
    let reply: serde_json::Value = serde_json::from_str(&send(url, &pin, &signed).await?)?;
    let until = reply["until"].as_u64().context("missing alert expiry")?;
    ensure!(
        reply["nonce"] == offer.nonce
            && reply["mac"] == mac
            && if enable {
                until.abs_diff(now() + LIFETIME) <= 60
            } else {
                until == 0
            },
        "unexpected acknowledgment"
    );
    Ok(if enable {
        "已登记此 Mac 的提醒，最长 8 小时。收到后请手动刷新申请。"
    } else {
        "已关闭此 Mac 的提醒。已发出的通知仍可能到达。"
    })
}

pub(super) fn panel(
    selected: impl Fn() -> Option<Site> + Copy + 'static,
    book: Signal<Book>,
    busy: Signal<bool>,
    status: Signal<String>,
) -> impl IntoElement {
    let control = move |label: &'static str, action: Action| {
        button()
            .p_2()
            .rounded(px(10.))
            .bg(move || theme().secondary)
            .disabled(move || busy.get())
            .on_press(move || {
                if busy.get() {
                    return;
                }
                let Some(site) = selected() else { return };
                let original = book.get();
                busy.set(true);
                status.set("正在核对提醒设置…".into());
                spawn(async move {
                    let limit = nsh_core::time::now() + Duration::from_secs(50);
                    let result = wait::bounded(exchange(site, original, action), limit).await;
                    status.set(
                        result
                            .and_then(Result::ok)
                            .unwrap_or("未确认提醒设置，请检查连接并查询提醒状态。")
                            .into(),
                    );
                    busy.set(false);
                });
            })
            .child(text(label))
    };
    view().gap_2()
        .child(text("审批提醒").font_weight(FontWeight::SEMIBOLD))
        .child(text("仅限自己的 Mac。开启会将 Apple 设备令牌加密发给此 Mac，由它向 Apple 发送通用提醒。通知不能批准操作。").text_color(move||theme().muted_foreground))
        .child(control("查询提醒状态",Action::Check))
        .child(control("开启提醒 · 最长 8 小时",Action::Enable))
        .child(text("锁屏提醒仅在本次共享期间有效。只锁定钥匙串不会触发锁屏提醒。Apple 会收到通用通知和发送时间。").text_color(move||theme().muted_foreground))
        .child(control("本次共享锁屏时提醒一次",Action::Once(Trigger::Screen)))
        .child(text("只在钥匙串锁定时提醒需在 Mac 和此处选同一类型。每次共享限一种提醒，通知不含文件信息。").text_color(move||theme().muted_foreground))
        .child(control("默认钥匙串锁定时提醒一次",Action::Once(Trigger::DefaultFile)))
        .child(control("所选钥匙串锁定时提醒一次",Action::Once(Trigger::SelectedFile)))
        .child(control("关闭此 Mac 的提醒",Action::Disable))
}
