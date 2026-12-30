//! One explicit, signed check for this phone and site. No automatic login or retry.
use super::*;
use devkey_cloud::readiness::{Snapshot, State};
use nsh_core::platform::Lifecycle;

enum Outcome {
    Checked(Snapshot, u64),
    Limited,
    Unsupported,
}

async fn fetch_state(site: &str) -> Result<Outcome> {
    let mut nonce = [0u8; 16];
    getrandom::getrandom(&mut nonce).map_err(|_| anyhow::anyhow!("no device entropy"))?;
    let query = enclave::registration_check(site, now(), URL_SAFE_NO_PAD.encode(nonce))?;
    let id = query.account_id(site, now()).context("invalid check")?;
    let started = nsh_core::time::now();
    let (status, body) = send(HttpRequest::post(
        format!("{site}/v1/session"),
        serde_json::to_vec(&query)?,
    ))
    .await?;
    match status {
        429 => return Ok(Outcome::Limited),
        400 | 404 => return Ok(Outcome::Unsupported),
        200 => (),
        _ => anyhow::bail!("check unavailable"),
    }
    ensure!(body.starts_with('{'));
    let snapshot: Snapshot = serde_json::from_str(&body)?;
    ensure!(snapshot.matches(&id, &query, now()));
    let delay = (nsh_core::time::now() - started)
        .as_secs()
        .saturating_add(1);
    Ok(Outcome::Checked(snapshot, delay))
}

fn describe(snapshot: &Snapshot, delay: u64) -> (String, u64) {
    let mut ttl = 60;
    let advice = match snapshot.registration {
        State::Registered {} => "已注册，请点「登录已有账号」。".into(),
        State::Disabled {} => "账号已停用，请联系本站管理员。".into(),
        State::Closed {} => "本站已关闭新用户注册，请联系管理员。".into(),
        State::Open {} => "本站开放注册，可点「注册并登录」。".into(),
        State::Missing {} => "尚无注册批准。请复制本站账号 ID，交给可信管理员核实。".into(),
        State::Future {} => "注册批准尚未生效，请稍后再检查。".into(),
        State::Expired {} => "注册批准已过期，请联系管理员重新批准。".into(),
        State::Approved { expires } => {
            let remaining = expires
                .saturating_sub(snapshot.observed)
                .saturating_sub(delay);
            if remaining == 0 {
                "注册批准可能已过期，请重新检查。".into()
            } else {
                ttl = ttl.min(remaining);
                format!("已获注册批准，收到时约剩 {remaining} 秒。请尽快点「注册并登录」。")
            }
        }
    };
    (
        format!(
            "{}\n{advice}\n本次只查询状态，未执行注册或登录。",
            snapshot.account_id
        ),
        ttl,
    )
}

impl Panel {
    pub(super) fn check_registration(self, site: String) {
        let epoch = self.epoch.get();
        self.info.set("正在检查本站注册状态…".into());
        self.launch(async move {
            let result = fetch_state(&site).await;
            self.busy.set(false);
            if matches!(result, Ok(Outcome::Limited)) {
                self.cooldown.set(Some(Cooldown {
                    site: site.clone(),
                    until: now().saturating_add(60),
                }));
            }
            if self.epoch.get() != epoch
                || lifecycle() != Lifecycle::Active
                || self.current.with(Option::is_some)
                || origin(&self.domain.get()).ok().as_ref() != Some(&site)
            {
                self.info.set("已收起注册检查，请重新查询。".into());
                return;
            }
            match result {
                Ok(Outcome::Checked(snapshot, delay)) => {
                    let (note, ttl) = describe(&snapshot, delay);
                    self.info.set("已隐藏注册状态，请重新检查。".into());
                    self.readiness.set(Some(format!("{site}\n{note}")));
                    self.owner.run(move || {
                        set_timeout(Duration::from_secs(ttl), move || {
                            if self.epoch.get() == epoch {
                                self.readiness.set(None);
                            }
                        });
                    });
                }
                Ok(Outcome::Limited) => {
                    self.info.set("本站登录请求过多，请在 60 秒后重试。".into())
                }
                Ok(Outcome::Unsupported) => self
                    .info
                    .set("本站未接受注册检查，请向管理员核对站点地址和账号服务版本。".into()),
                Err(_) => self
                    .info
                    .set("未能确认注册状态，请核对站点、网络、生物识别和设备时间。".into()),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use devkey_cloud::readiness::Query;
    use nsh_core::platform::{HttpBody, HttpCache};
    use nsh_engine::{EngineConfig, Root};
    use nsh_testing::{Headless, StubNetwork, StubResponse, StubRoute};
    use std::sync::Arc;
    const SITE: &str = "https://test.example.org";
    const BUTTON: &str = "检查我的注册状态";

    #[component]
    fn Screen() -> impl IntoElement {
        let panel = Panel::new();
        panel.domain.set("test.example.org".into());
        view().child(panel.view()).child(
            button()
                .on_press(move || panel.dismiss_grant())
                .child(text("收起")),
        )
    }
    fn start(case: &'static str) -> (Headless, Arc<StubNetwork>) {
        let mut config = EngineConfig::new(Root::of::<Screen>());
        config.clock = nsh_core::time::Clock::manual(std::time::UNIX_EPOCH);
        let route = StubRoute::Handler(Arc::new(move |req, reply| {
            assert!(!req.follow_redirects && req.cache == HttpCache::NoStore);
            assert!(
                !req.headers
                    .iter()
                    .any(|(k, _)| k.eq_ignore_ascii_case("authorization"))
            );
            let HttpBody::Bytes(bytes) = req.body else {
                panic!()
            };
            let query: Query = serde_json::from_slice(&bytes).unwrap();
            let id = query.account_id(SITE, now()).unwrap();
            assert_eq!(id, enclave::enrollment_id(SITE).unwrap());
            assert!(serde_json::from_slice::<devkey_cloud::Login>(&bytes).is_err());
            let mut response = StubResponse::default();
            response.status = 200;
            let observed = now();
            let mut value = serde_json::json!({
                "account_id":id, "observed":observed,"readiness_nonce":query.readiness_nonce,
                "registration":{"state":"approved","expires":observed+9}
            });
            match case {
                "owner" => value["account_id"] = "other".into(),
                "nonce" => value["readiness_nonce"] = "other".into(),
                "old" => value["observed"] = (observed - 200).into(),
                "extra" => value["registration"]["secret"] = true.into(),
                "legacy" => response.status = 400,
                "limited" => response.status = 429,
                "late" => response.delay = Duration::from_secs(5),
                "ok" => (),
                _ => panic!(),
            }
            response.body = serde_json::to_vec(&value).unwrap();
            reply.send(response);
        }));
        let network = Arc::new(
            StubNetwork::new([(format!("POST {SITE}/v1/session"), route)])
                .with_clock(config.clock.clone()),
        );
        config.network = Some(network.clone());
        let mut app = Headless::start(config).unwrap();
        app.first_render().unwrap();
        app.pause_clock().unwrap();
        app.wait_for(BUTTON).unwrap();
        assert!(network.requests().is_empty());
        app.press(BUTTON).unwrap();
        (app, network)
    }

    #[test]
    fn registration_check_is_one_explicit_read_and_hides_on_expiry_or_dismissal() {
        let id = enclave::enrollment_id(SITE).unwrap();
        let result = format!(
            "text:{SITE}\n{id}\n已获注册批准，收到时约剩 8 秒。请尽快点「注册并登录」。\n本次只查询状态，未执行注册或登录。"
        );
        for action in ["expire", "edit", "background", "dismiss"] {
            let (mut app, network) = start("ok");
            app.wait_for(&result).unwrap();
            match action {
                "expire" => app.fast_forward(Duration::from_secs(9)).unwrap(),
                "edit" => app
                    .type_text("text:test.example.org", "new.example.org")
                    .unwrap(),
                "background" => app
                    .set_environment("leave", |env| env.lifecycle = Lifecycle::Background)
                    .unwrap(),
                _ => app.press("收起").unwrap(),
            }
            app.wait_for_gone(&result, Duration::from_millis(350))
                .unwrap();
            assert!(app.shows("注册并登录") && !app.shows("退出登录"));
            assert_eq!(network.requests().len(), 1);
            assert!(app.screen().clipboard().is_none());
        }
    }

    #[test]
    fn no_login_fallback_for_unknown_stale_or_mismatched_readiness() {
        for case in [
            "owner", "nonce", "old", "extra", "legacy", "limited", "late",
        ] {
            let (mut app, network) = start(case);
            let note = match case {
                "legacy" => "本站未接受注册检查，请向管理员核对站点地址和账号服务版本。",
                "limited" => "本站登录请求过多，请在 60 秒后重试。",
                "late" => {
                    app.wait_for("正在检查本站注册状态…").unwrap();
                    app.press("收起").unwrap();
                    app.fast_forward(Duration::from_secs(6)).unwrap();
                    "已收起注册检查，请重新查询。"
                }
                _ => "未能确认注册状态，请核对站点、网络、生物识别和设备时间。",
            };
            app.wait_for(note).unwrap();
            if case == "limited" {
                app.press("注册并登录").unwrap();
                app.press(BUTTON).unwrap();
            }
            assert_eq!(network.requests().len(), 1);
            assert!(app.shows("登录已有账号") && !app.shows("退出登录"));
        }
    }
}
