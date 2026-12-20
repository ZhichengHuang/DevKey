use super::*;
use devkey_cloud::grants::invitations::history::{Browse, LIMIT};

fn checked_page(s: &Session, prior: &Screen, body: &str, next: bool, at: u64) -> Result<Page> {
    let anchor = if next {
        let page = prior
            .history
            .as_ref()
            .filter(|p| p.more)
            .context("no next page")?;
        Some(page.devices.last().context("empty page")?)
    } else {
        None
    };
    let shape: serde_json::Value = serde_json::from_str(body)?;
    ensure!(
        shape.is_object()
            && shape["target"].is_object()
            && shape["devices"]
                .as_array()
                .is_some_and(|rows| rows.iter().all(|r| r.is_object())),
        "invalid list"
    );
    let page: Page = serde_json::from_str(body)?;
    ensure!(
        s.expires > at
            && page.owner == s.id
            && page.session_id == label(s)?
            && page.target == prior.overview.target
            && page.target.valid(&s.origin)
            && page.valid_rows(at, anchor),
        "wrong account or page"
    );
    Ok(page)
}

impl Panel {
    pub(super) fn browse(self, s: Rc<Session>, mut prior: Screen, next: bool, epoch: u64) {
        if prior.code.is_some() {
            return;
        }
        let after = if next {
            let Some(anchor) = prior
                .history
                .as_ref()
                .filter(|p| p.more)
                .and_then(|p| p.devices.last())
            else {
                return;
            };
            anchor.invite.clone()
        } else {
            String::new()
        };
        self.confirm.set(None);
        self.busy.set(true);
        self.info.set("正在读取登记记录…".into());
        self.launch(async move {
            let result = async {
                let body = serde_json::to_vec(&Browse {
                    devices_after: after,
                })?;
                let request = HttpRequest::post(format!("{}/v1/grants/invite", s.origin), body)
                    .header("Authorization", format!("Bearer {}", s.secret.as_str()));
                let (status, body) = send(request).await?;
                ensure!(status == 200, "server refused");
                checked_page(&s, &prior, &body, next, now())
            }
            .await;
            self.busy.set(false);
            if self.epoch.get() != epoch || lifecycle() != Lifecycle::Active {
                return;
            }
            if let Ok(page) = result {
                prior.overview.current = None;
                prior.window = None;
                prior.history = Some(page);
                self.invitation.set(Some(prior));
                self.info
                    .set("仅列出通过本站邀请登记且记录仍保留的设备。".into());
            } else {
                self.dismiss_grant();
                self.info
                    .set("无法核对登记记录。请重新打开邀请页，检查账号和站点版本。".into());
            }
        })
    }
    pub(super) fn device_rows(self, epoch: u64) -> impl IntoElement {
        let mut rows = view().gap_2();
        for i in 0..LIMIT {
            let row = move || {
                let s = self.current.get()?;
                self.invitation.with(|v| {
                    let screen = v.as_ref()?;
                    let row = screen.history.as_ref()?.devices.get(i)?;
                    screen.visible(&s.origin, row).then(|| row.clone())
                })
            };
            rows = rows.child(when(
                move || row().is_some(),
                move || {
                    button()
                        .p_3()
                        .rounded(px(10.))
                        .bg(move || theme().background)
                        .disabled(move || self.busy.get() || lifecycle() != Lifecycle::Active)
                        .on_press(move || self.perform(Action::Invite(Step::Select(i), epoch)))
                        .child(text(move || {
                            row().map_or_else(String::new, |r| {
                                let state = if r.state == State::Used {
                                    "已登记"
                                } else {
                                    "已撤销"
                                };
                                format!("查看设备 {} · {state}\n{}", i + 1, r.device)
                            })
                        }))
                },
            ));
        }
        rows
    }
}
