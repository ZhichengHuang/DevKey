//! The account panel never receives another session's token or commitment.
use super::*;
use devkey_cloud::sessions::{
    Cursor, Entry, Inventory, OTHER_LIMIT, Older, Removed, Revoke, RevokeOlder, session_id,
};
use nsh_core::platform::Lifecycle;

#[derive(Clone, PartialEq)]
pub(super) struct Page {
    pub(super) list: Inventory,
    cursor: Option<Cursor>,
    // Reject a repeated visible label even across pages. Keep neither a
    // credential nor the other pages' full lists.
    prior: Vec<String>,
}

impl Page {
    pub(super) fn next(&self) -> Option<Cursor> {
        self.list.next_cursor(self.cursor.as_ref())
    }
}

fn decode<T: serde::de::DeserializeOwned + serde::Serialize>(body: &str) -> Result<T> {
    let data: T = serde_json::from_str(body)?;
    // Do not accept a positional array in place of any wire object.
    ensure!(
        serde_json::from_str::<serde_json::Value>(body)? == serde_json::to_value(&data)?,
        "invalid session response"
    );
    Ok(data)
}

impl Session {
    fn validate_list(&self, result: &Inventory, at: u64, cursor: Option<&Cursor>) -> Result<()> {
        let hash = session_hash(&self.origin, &self.secret).context("invalid local session")?;
        let current = session_id(&self.origin, &hash).context("invalid local reference")?;
        ensure!(
            result.valid_page(&self.id, &current, self.expires, at, cursor),
            "invalid inventory"
        );
        Ok(())
    }

    fn inventory(&self, body: &str, at: u64) -> Result<Inventory> {
        let result = decode(body)?;
        self.validate_list(&result, at, None)?;
        Ok(result)
    }

    fn older(&self, prior: &Page, body: &str, at: u64) -> Result<Page> {
        let expected = prior.next().context("missing cursor")?;
        let Older { cursor, inventory } = decode(body)?;
        ensure!(expected == cursor, "wrong continuation");
        self.validate_list(&inventory, at, Some(&cursor))?;
        let anchor = prior.list.others.last().context("missing anchor")?;
        let mut labels = prior.prior.clone();
        labels.extend(
            prior
                .list
                .others
                .iter()
                .map(|entry| entry.session_id[..8].to_owned()),
        );
        ensure!(
            inventory.current == prior.list.current
                && anchor.expires > at
                && inventory.others.iter().all(|r| r.issued <= anchor.issued
                    && !labels.iter().any(|v| v == &r.session_id[..8])),
            "ambiguous session"
        );
        Ok(Page {
            list: inventory,
            cursor: Some(cursor),
            prior: labels,
        })
    }

    async fn manage(
        &self,
        action: Action,
        target: Option<String>,
        previous: Option<Page>,
    ) -> Result<Option<Page>> {
        let mut req = self.request(action, now())?;
        let cursor = previous.as_ref().and_then(|v| v.cursor.clone());
        match action {
            Action::Older => {
                let next = previous
                    .as_ref()
                    .and_then(Page::next)
                    .context("no older sessions")?;
                req = req.body(serde_json::to_vec(&next)?);
            }
            Action::Revoke(_) => {
                let session_id = target.clone().context("missing selection")?;
                req = req.body(match cursor.clone() {
                    Some(cursor) => serde_json::to_vec(&RevokeOlder { session_id, cursor })?,
                    None => serde_json::to_vec(&Revoke { session_id })?,
                });
            }
            Action::Review | Action::Others => {}
            _ => anyhow::bail!("invalid action"),
        }
        let (status, body) = send(req).await?;
        if status == 403 {
            return Ok(None);
        }
        ensure!(status == 200, "session list unavailable");
        let at = now();
        if action == Action::Older {
            return self
                .older(previous.as_ref().context("missing page")?, &body, at)
                .map(Some);
        }
        let list = if let (Some(id), Some(expected)) = (&target, cursor) {
            // Absence from page one alone cannot confirm an older logout.
            let Removed { removed, inventory } = decode(&body)?;
            ensure!(
                removed.session_id == *id && removed.cursor == expected,
                "wrong receipt"
            );
            self.validate_list(&inventory, at, None)?;
            inventory
        } else {
            self.inventory(&body, at)?
        };
        if let Some(id) = target {
            ensure!(
                list.others.iter().all(|s| s.session_id != id),
                "session still listed"
            );
        }
        Ok(Some(Page {
            list,
            cursor: None,
            prior: Vec::new(),
        }))
    }
}

fn label(row: &Entry) -> String {
    let minutes = row.expires.saturating_sub(now()).div_ceil(60);
    format!("{} · 查询时约剩 {minutes} 分钟", &row.session_id[..8])
}

impl Panel {
    pub(super) fn manage(self, session: Rc<Session>, action: Action) {
        if lifecycle() != Lifecycle::Active {
            return;
        }
        let target = match action {
            Action::Revoke(i) => {
                let Some(row) = self
                    .inventory
                    .with(|v| v.as_ref()?.list.others.get(i).cloned())
                else {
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
                    .with(|v| v.as_ref().is_some_and(|i| !i.list.others.is_empty()))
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
            Action::Review | Action::Older => None,
            _ => return,
        };
        // The full ID was captured from the exact list the user reviewed.
        // Every list change discards confirmation before rows can be reused.
        self.confirm.set(None);
        let previous = self.inventory.get();
        let epoch = self.epoch.get();
        self.inventory.set(None);
        self.busy.set(true);
        self.info.set("正在核实有效会话…".into());
        self.launch(async move {
            let result = session.manage(action, target, previous).await;
            self.busy.set(false);
            if !self
                .current
                .with(|v| v.as_ref().is_some_and(|s| Rc::ptr_eq(s, &session)))
            {
                return;
            }
            if !matches!(result, Ok(None))
                && (self.epoch.get() != epoch || lifecycle() != Lifecycle::Active)
            {
                self.info
                    .set("会话列表已关闭。请重新查看，核实之前的操作结果。".into());
                return;
            }
            match result {
                Ok(Some(list)) => {
                    self.active(&session, list.list.active_sessions);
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
                Err(_) if action == Action::Older => self
                    .info
                    .set("无法核实更早的会话。请从最新列表重新查看，并检查账号服务版本。".into()),
                Err(_) if action == Action::Review => self
                    .info
                    .set("无法查看其他会话，请检查网络及账号服务版本。".into()),
                Err(_) => self
                    .info
                    .set("未确认退出结果，请重新查看会话。不会自动重试。".into()),
            }
        });
    }

    pub(super) fn rows(self) -> impl IntoElement {
        let mut entries = view().gap_2();
        for i in 0..OTHER_LIMIT {
            let row = move || {
                self.inventory
                    .with(|v| v.as_ref()?.list.others.get(i).cloned())
            };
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
                    v.as_ref().map_or_else(String::new, |page| {
                        let list = &page.list;
                        if let Some(cursor) = &page.cursor {
                            return format!(
                                "当前会话 {}\n其他会话 · 显示第 {}–{} 个 / {}",
                                label(&list.current),
                                cursor.offset + 1,
                                u64::from(cursor.offset) + list.others.len() as u64,
                                list.active_sessions - 1
                            );
                        }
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
    use nsh_testing::{Headless, StubNetwork, StubResponse, StubRoute};
    use serde_json::{Value, json};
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

    const EARLIER: &str = "查看更早的会话";
    const STALE: &str = "无法核实更早的会话。请从最新列表重新查看，并检查账号服务版本。";

    fn page(offset: usize) -> Inventory {
        let mut result = list(13);
        result.others = result
            .others
            .into_iter()
            .skip(offset)
            .take(OTHER_LIMIT)
            .collect();
        result
    }

    fn sequence(steps: Vec<(&'static str, Value, u16, Value)>) -> (Headless, Arc<StubNetwork>) {
        let mut config = nsh_engine::EngineConfig::new(nsh_engine::Root::of::<ReviewSession>());
        config.clock = nsh_core::time::Clock::manual(std::time::UNIX_EPOCH);
        // Mount the full scrollable panel so assertions see the bottom actions too.
        config.viewport.height.0 = 1600.;
        let steps = std::sync::Mutex::new(steps.into_iter());
        let route = StubRoute::Handler(Arc::new(move |req, reply| {
            let (path, body, status, result) =
                steps.lock().unwrap().next().expect("unexpected retry");
            assert_eq!(req.url, format!("{SITE}/v1/{path}"));
            assert!(!req.follow_redirects);
            assert_eq!(req.cache, HttpCache::NoStore);
            let HttpBody::Bytes(buf) = req.body else {
                panic!("missing request")
            };
            assert_eq!(serde_json::from_slice::<Value>(&buf).unwrap(), body);
            let mut response = StubResponse::default();
            response.status = status;
            response.body = serde_json::to_vec(&result).unwrap();
            reply.send(response);
        }));
        let network = Arc::new(
            StubNetwork::new([
                (format!("POST {SITE}/v1/sessions"), route.clone()),
                (format!("POST {SITE}/v1/revoke-session"), route),
            ])
            .with_clock(config.clock.clone()),
        );
        config.network = Some(network.clone());
        let mut app = Headless::start(config).unwrap();
        app.first_render().unwrap();
        app.pause_clock().unwrap();
        app.press("查看其他会话").unwrap();
        app.wait_for(EARLIER).unwrap();
        (app, network)
    }

    #[test]
    fn older_session_pages_revoke_only_the_confirmed_row_and_return_to_latest() {
        let first = page(0).next_cursor(None).unwrap();
        let last = page(6).next_cursor(Some(&first)).unwrap();
        let selected = page(12).others.remove(0);
        let removal = json!({"cursor":last, "session_id":selected.session_id});
        let mut refreshed = page(0);
        refreshed.active_sessions -= 1;
        let (mut app, network) = sequence(vec![
            ("sessions", json!({}), 200, json!(page(0))),
            (
                "sessions",
                json!(first),
                200,
                json!({"cursor":first,"inventory":page(6)}),
            ),
            (
                "sessions",
                json!(last),
                200,
                json!({"cursor":last,"inventory":page(12)}),
            ),
            (
                "revoke-session",
                removal.clone(),
                200,
                json!({"removed":removal,"inventory":refreshed}),
            ),
        ]);
        for offset in [0, 6] {
            let row = label(&page(offset).others[0]);
            app.wait_for(&format!("退出 {row}")).unwrap();
            app.press(&format!("退出 {row}")).unwrap();
            app.wait_for(&format!("确认退出 {row}")).unwrap();
            app.press(EARLIER).unwrap();
        }
        let row = label(&selected);
        app.wait_for(&format!("退出 {row}")).unwrap();
        assert!(!app.shows(EARLIER));
        assert!(app.shows(&format!(
            "当前会话 {}\n其他会话 · 显示第 13–13 个 / 13",
            label(&page(0).current)
        )));
        app.press(&format!("退出 {row}")).unwrap();
        app.wait_for(&format!("确认退出 {row}")).unwrap();
        assert_eq!(network.requests().len(), 3);
        app.press(&format!("确认退出 {row}")).unwrap();
        app.wait_for(&format!(
            "text:当前会话 {}\n其他会话 · 显示 6 / 12",
            label(&page(0).current)
        ))
        .unwrap();
        assert!(app.shows(EARLIER));
        assert!(app.shows("退出登录"));
        assert_eq!(network.requests().len(), 4);
    }

    #[test]
    fn older_sessions_reject_stale_boundaries_and_wrong_receipts() {
        let cursor = page(0).next_cursor(None).unwrap();
        let mut wrong = cursor.clone();
        wrong.after = page(0).others[2].session_id.clone();
        for (status, echoed) in [(409, &cursor), (200, &wrong)] {
            let (mut app, network) = sequence(vec![
                ("sessions", json!({}), 200, json!(page(0))),
                (
                    "sessions",
                    json!(cursor),
                    status,
                    json!({"cursor":echoed,"inventory":page(6)}),
                ),
            ]);
            app.press(EARLIER).unwrap();
            app.wait_for(STALE).unwrap();
            assert!(!app.shows("退出其他会话"));
            assert_eq!(network.requests().len(), 2);
        }
        let entry = &page(6).others[0];
        let request = json!({"cursor":cursor,"session_id":entry.session_id});
        let mut wrong_id = [7; 16];
        wrong_id[15] = 0;
        for receipt in [
            json!({"cursor":cursor,"session_id":URL_SAFE_NO_PAD.encode(wrong_id)}),
            json!({"cursor":wrong,"session_id":entry.session_id}),
            Value::Null,
        ] {
            let mut refreshed = page(0);
            refreshed.active_sessions -= 1;
            let result = if receipt.is_null() {
                json!(refreshed)
            } else {
                json!({"removed":receipt,"inventory":refreshed})
            };
            let (mut app, network) = sequence(vec![
                ("sessions", json!({}), 200, json!(page(0))),
                (
                    "sessions",
                    json!(cursor),
                    200,
                    json!({"cursor":cursor,"inventory":page(6)}),
                ),
                ("revoke-session", request.clone(), 200, result),
            ]);
            app.press(EARLIER).unwrap();
            let row = label(entry);
            for verb in ["退出", "确认退出"] {
                let key = format!("{verb} {row}");
                app.wait_for(&key).unwrap();
                app.press(&key).unwrap();
            }
            app.wait_for("未确认退出结果，请重新查看会话。不会自动重试。")
                .unwrap();
            assert!(!app.shows("退出其他会话"));
            assert!(app.shows("退出登录"));
            assert_eq!(network.requests().len(), 3);
        }
    }

    #[test]
    fn older_sessions_hide_on_background_and_reject_labels_from_any_page() {
        let cursor = page(0).next_cursor(None).unwrap();
        let second = json!({"cursor":cursor,"inventory":page(6)});
        let (mut app, network) = sequence(vec![
            ("sessions", json!({}), 200, json!(page(0))),
            ("sessions", json!(cursor), 200, second.clone()),
        ]);
        app.press(EARLIER).unwrap();
        let row = label(&page(6).others[0]);
        app.wait_for(&format!("退出 {row}")).unwrap();
        app.press(&format!("退出 {row}")).unwrap();
        app.wait_for(&format!("确认退出 {row}")).unwrap();
        app.set_environment("leave", |e| e.lifecycle = Lifecycle::Background)
            .unwrap();
        app.wait_for("已隐藏登录会话列表，请重新查看。").unwrap();
        app.set_environment("return", |e| e.lifecycle = Lifecycle::Active)
            .unwrap();
        assert!(!app.shows("退出其他会话"));
        assert!(app.shows("退出登录"));
        assert_eq!(network.requests().len(), 2);

        let initial = Page {
            list: page(0),
            cursor: None,
            prior: Vec::new(),
        };
        let next = user().older(&initial, &second.to_string(), now()).unwrap();
        let mut collision = [1; 16];
        collision[15] = 0;
        let mut last = page(12);
        last.others[0].session_id = URL_SAFE_NO_PAD.encode(collision);
        let result = json!({"cursor":next.next(),"inventory":last});
        assert!(user().older(&next, &result.to_string(), now()).is_err());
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
