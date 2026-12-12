//! The account panel never receives another session's token or commitment.
use super::*;
use devkey_cloud::sessions::{Entry, Inventory, OTHER_LIMIT, Revoke, session_id};

impl Session {
    fn inventory(&self, body: &str, at: u64) -> Result<Inventory> {
        let hash = session_hash(&self.origin, &self.secret).context("invalid local session")?;
        let current = session_id(&self.origin, &hash).context("invalid local reference")?;
        let result: Inventory = serde_json::from_str(body)?;
        ensure!(
            result.valid_for(&self.id, &current, self.expires, at),
            "invalid inventory"
        );
        Ok(result)
    }
    async fn manage(&self, action: Action, target: Option<String>) -> Result<Option<Inventory>> {
        let mut req = self.request(action, now())?;
        if matches!(action, Action::Revoke(_)) {
            let session_id = target.clone().context("missing selection")?;
            req = req.body(serde_json::to_vec(&Revoke { session_id })?);
        }
        let (status, body) = send(req).await?;
        if status == 403 {
            return Ok(None);
        }
        ensure!(status == 200, "session list unavailable");
        let result = self.inventory(&body, now())?;
        if let Some(id) = target {
            ensure!(
                result.others.iter().all(|s| s.session_id != id),
                "session still listed"
            );
        }
        Ok(Some(result))
    }
}

fn label(row: &Entry) -> String {
    let minutes = row.expires.saturating_sub(now()).div_ceil(60);
    format!("{} · 查询时约剩 {minutes} 分钟", &row.session_id[..8])
}

impl Panel {
    pub(super) fn manage(self, session: Rc<Session>, action: Action) {
        let target = match action {
            Action::Revoke(i) => {
                let Some(row) = self.inventory.with(|v| v.as_ref()?.others.get(i).cloned()) else {
                    return;
                };
                if row.expires <= now() {
                    self.inventory.set(None);
                    self.confirm.set(None);
                    self.info.set("所选会话已过期，请重新查看。".into());
                    return;
                }
                if self.confirm.get() != Some(action) {
                    self.confirm.set(Some(action));
                    self.info.set(format!(
                        "仅退出会话 {}，保留本次登录。",
                        &row.session_id[..8]
                    ));
                    return;
                }
                Some(row.session_id)
            }
            Action::Others => {
                if !self
                    .inventory
                    .with(|v| v.as_ref().is_some_and(|i| !i.others.is_empty()))
                {
                    return;
                }
                if self.confirm.get() != Some(action) {
                    self.confirm.set(Some(action));
                    self.info.set("退出此账号的所有其他会话，包括未显示的会话。保留本次登录，Mac 配对不受影响。".into());
                    return;
                }
                None
            }
            Action::Review => None,
            _ => return,
        };
        // The full ID was captured from the exact list the user reviewed.
        // Every list change discards confirmation before rows can be reused.
        self.confirm.set(None);
        self.inventory.set(None);
        self.busy.set(true);
        self.info.set("正在核实有效会话…".into());
        self.launch(async move {
            match session.manage(action, target).await {
                Ok(Some(list)) => {
                    self.active(&session, list.active_sessions);
                    let note = match action {
                        Action::Revoke(_) => "已退出所选会话。",
                        Action::Others => "已处理退出其他会话的请求，请核对最新列表。",
                        _ => "短码标识一次登录，不代表设备。",
                    };
                    self.info.update(|v| {
                        v.push('\n');
                        v.push_str(note)
                    });
                    self.inventory.set(Some(list));
                }
                Ok(None) => self.clear("会话已失效，请重新登录"),
                Err(_) if action == Action::Review => self
                    .info
                    .set("无法查看其他会话，请检查网络及账号服务版本。".into()),
                Err(_) => self
                    .info
                    .set("未确认退出结果，请重新查看会话。不会自动重试。".into()),
            }
            self.busy.set(false);
        });
    }

    pub(super) fn rows(self) -> impl IntoElement {
        let mut entries = view().gap_2();
        for i in 0..OTHER_LIMIT {
            let row = move || self.inventory.with(|v| v.as_ref()?.others.get(i).cloned());
            entries = entries.child(when(
                move || row().is_some(),
                move || {
                    let action = Action::Revoke(i);
                    button()
                        .p_2()
                        .rounded(px(8.))
                        .bg(move || theme().background)
                        .disabled(move || self.busy.get())
                        .on_press(move || self.perform(action))
                        .child(text(move || {
                            let verb = if self.confirm.get() == Some(action) {
                                "确认退出"
                            } else {
                                "退出"
                            };
                            row().map_or_else(String::new, |r| format!("{verb} {}", label(&r)))
                        }))
                },
            ));
        }
        view()
            .gap_2()
            .child(text(move || {
                self.inventory.with(|v| {
                    v.as_ref().map_or_else(String::new, |list| {
                        format!(
                            "当前会话 {}\n其他会话 · 显示 {} / {}",
                            label(&list.current),
                            list.others.len(),
                            list.active_sessions - 1
                        )
                    })
                })
            }))
            .child(entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::platform::{HttpBody, HttpCache};
    use nsh_testing::{Headless, StubNetwork, StubResponse};
    use std::sync::{Arc, OnceLock};

    const SITE: &str = "https://accounts.example.org";

    fn user() -> Session {
        static START: OnceLock<u64> = OnceLock::new();
        Session {
            origin: SITE.into(),
            id: "alice".into(),
            secret: Zeroizing::new(URL_SAFE_NO_PAD.encode([1; 32])),
            expires: *START.get_or_init(now) + 300,
        }
    }

    #[component]
    fn ReviewSession() -> impl IntoElement {
        let panel = Panel::new();
        panel.current.set(Some(Rc::new(user())));
        panel.view()
    }

    fn list(n: u8) -> Inventory {
        let session = user();
        let hash = session_hash(SITE, &session.secret).unwrap();
        let row = |session_id| Entry {
            session_id,
            issued: session.expires - 900,
            expires: session.expires,
        };
        Inventory {
            account_id: session.id,
            active_sessions: u64::from(n) + 1,
            current: row(session_id(SITE, &hash).unwrap()),
            others: (1..=n)
                .map(|i| row(URL_SAFE_NO_PAD.encode([i; 16])))
                .collect(),
        }
    }

    fn reply(status: u16, n: u8) -> StubResponse {
        let mut response = StubResponse::default();
        response.status = status;
        response.body = serde_json::to_vec(&list(n)).unwrap();
        response
    }

    fn start(path: &str, response: StubResponse) -> (Headless, Arc<StubNetwork>) {
        let mut config = nsh_engine::EngineConfig::new(nsh_engine::Root::of::<ReviewSession>());
        config.clock = nsh_core::time::Clock::manual(std::time::UNIX_EPOCH);
        let network = Arc::new(
            StubNetwork::new([
                (format!("POST {SITE}/v1/sessions"), reply(200, 2)),
                (format!("POST {SITE}/v1/{path}"), response),
            ])
            .with_clock(config.clock.clone()),
        );
        config.network = Some(network.clone());
        let mut app = Headless::start(config).unwrap();
        app.first_render().unwrap();
        app.pause_clock().unwrap();
        app.press("查看其他会话").unwrap();
        app.wait_for("退出其他会话").unwrap();
        (app, network)
    }

    #[test]
    fn changing_selection_cancels_confirmation_and_sends_only_the_full_chosen_id() {
        let (mut app, network) = start("revoke-session", reply(200, 1));
        let entries = list(2).others;
        for entry in &entries {
            app.press(&format!("退出 {}", label(entry))).unwrap();
            app.wait_for(&format!("确认退出 {}", label(entry))).unwrap();
        }
        app.wait_for(&format!("退出 {}", label(&entries[0])))
            .unwrap();
        assert_eq!(network.requests().len(), 1);
        app.press(&format!("确认退出 {}", label(&entries[1])))
            .unwrap();
        app.wait_for(&format!("退出 {}", label(&entries[0])))
            .unwrap();
        assert!(!app.shows(&format!("退出 {}", label(&entries[1]))));
        assert!(app.shows("退出登录"));
        let requests = network.requests();
        assert_eq!(requests.len(), 2);
        assert!(
            requests
                .iter()
                .all(|r| !r.follow_redirects && r.cache == HttpCache::NoStore)
        );
        assert_eq!(requests[1].url, format!("{SITE}/v1/revoke-session"));
        let HttpBody::Bytes(bytes) = &requests[1].body else {
            panic!("missing selection")
        };
        assert_eq!(
            serde_json::from_slice::<Revoke>(bytes).unwrap().session_id,
            entries[1].session_id
        );
    }

    #[test]
    fn logout_others_retains_current_unless_denied_and_never_retries() {
        for (status, delay) in [(200, 0), (403, 0), (409, 0), (200, 30)] {
            let mut response = reply(status, 0);
            response.delay = Duration::from_secs(delay);
            let (mut app, network) = start("logout-others", response);
            app.press("退出其他会话").unwrap();
            app.wait_for("确认退出其他会话").unwrap();
            assert_eq!(network.requests().len(), 1);
            app.press("确认退出其他会话").unwrap();
            if delay > 0 {
                app.wait_for("正在核实有效会话…").unwrap();
                app.fast_forward(Duration::from_secs(21)).unwrap();
            }
            if status == 403 {
                app.wait_for("登录已有账号").unwrap();
            } else if status == 409 || delay > 0 {
                app.wait_for("未确认退出结果，请重新查看会话。不会自动重试。")
                    .unwrap();
            } else {
                app.wait_for(&format!(
                    "text:当前会话 {}\n其他会话 · 显示 0 / 0",
                    label(&list(0).current)
                ))
                .unwrap();
            }
            app.fast_forward(Duration::from_secs(35)).unwrap();
            assert_eq!(app.shows("退出登录"), status != 403);
            assert!(!app.shows("退出其他会话"));
            let requests = network.requests();
            assert_eq!(requests.len(), 2);
            assert!(matches!(&requests[1].body, HttpBody::Bytes(b) if b==b"{}"));
        }
    }

    #[test]
    fn inventory_is_bound_to_local_account_secret_and_expiry() {
        let session = user();
        let mut data = serde_json::to_value(list(6)).unwrap();
        assert!(data.to_string().len() <= 1024);
        assert!(session.inventory(&data.to_string(), now()).is_ok());
        data["account_id"] = "bob".into();
        assert!(session.inventory(&data.to_string(), now()).is_err());
        data["account_id"] = "alice".into();
        data["unexpected"] = 1.into();
        assert!(session.inventory(&data.to_string(), now()).is_err());
        data.as_object_mut().unwrap().remove("unexpected");
        data["current"]["session_id"] = URL_SAFE_NO_PAD.encode([9; 16]).into();
        assert!(session.inventory(&data.to_string(), now()).is_err());
    }
}
