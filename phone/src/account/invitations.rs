//! Only a confirmed iPhone action can mint or export a fresh code. No
//! secret is displayed, saved, sent to the Worker, or put in a grant.
mod filter;
mod history;
mod preflight;
mod window;
use super::*;
use devkey_cloud::grants::invitations::history::Page;
use devkey_cloud::grants::windows::Info;
use devkey_cloud::{
    grants::{
        self as catalog,
        enrollment::binding,
        invitations::{Change, Command, Lookup, Overview, State},
    },
    sessions::session_id,
};
use filter::Filter;
use nsh_core::platform::Lifecycle;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Step {
    Create,
    Issue,
    Back,
    Check,
    Copy,
    Cancel,
    Revoke,
    Close,
    Devices,
    More,
    Select(usize),
    FindDevice,
    ApplyFilter,
    ClearFilter,
    InspectWindow,
    OpenWindow,
    EndWindow,
}

#[derive(Clone, PartialEq)]
pub(super) struct Screen {
    overview: Overview,
    preview: Option<preflight::Preview>,
    history: Option<Page>,
    filter: Option<Filter>,
    window: Option<Info>,
    code: Option<Rc<Zeroizing<String>>>,
}

impl Screen {
    fn label(&self, site: &str) -> String {
        let o = &self.overview;
        let t = &o.target;
        let scope = format!(
            "仅登记模型列表客户端。普通申请仍需单独批准。\n站点 {site}\n账号 {}\n目标 {}\n环境 {}\n签发公钥 {}",
            o.owner,
            t.audience(),
            t.environment,
            t.issuer
        );
        if let Some(preview) = &self.preview {
            return format!("{scope}\n{}", preview.note());
        }
        if let Some(page) = &self.history {
            let note = self.filter_note(page, site);
            return format!("{scope}\n邀请登记记录 · 仅当前目标\n{note}");
        }
        let Some(r) = &o.current else {
            return format!(
                "{scope}\n登记码从创建起 10 分钟内可用一次。设备登记后一直保留到撤销。"
            );
        };
        let note = match r.state {
            State::Pending if self.code.is_some() => {
                "创建起 10 分钟内可用一次，仅本次页面可复制。持码者可抢先登记，关闭页面不会自动取消。"
            }
            State::Pending => "无法重新导出已发出的码。若原码丢失，请先取消再创建。",
            State::Used => "已登记。请核对完整设备编号和客户端指纹，同名环境可能有多台设备。",
            State::Revoked => "设备已撤销。请另行核对已签发令牌。",
            State::Cancelled => "登记码已取消。",
            State::Expired => "登记码已过期。",
        };
        let device = if r.device.is_empty() {
            String::new()
        } else {
            let verified = if self.filter.is_some() && self.visible(site, r) {
                " · 已匹配原指纹"
            } else {
                ""
            };
            let pin = filter::fingerprint(site, o, r).unwrap_or_default();
            format!("\n设备 {}\n客户端指纹{verified}\n{pin}", r.device)
        };
        let extra = self
            .window
            .as_ref()
            .map(window::summary)
            .unwrap_or_default();
        format!("{scope}\n邀请编号 {}{device}\n{note}{extra}", r.invite)
    }

    fn permit(&self, step: Step) -> bool {
        if self.preview.is_some() {
            return matches!(step, Step::Close | Step::Issue | Step::Back);
        }
        if let Some(page) = &self.history {
            let editing = matches!(self.filter, Some(Filter::Editing(_)));
            if editing {
                return matches!(step, Step::Close | Step::ApplyFilter | Step::ClearFilter);
            }
            return match step {
                Step::FindDevice => self.filter.is_none() && !page.devices.is_empty(),
                Step::ClearFilter => self.filter.is_some(),
                Step::Close | Step::Devices => true,
                Step::More => page.more,
                Step::Select(i) => i < page.devices.len(),
                _ => false,
            };
        }
        let r = self.overview.current.as_ref();
        let state = r.map(|x| x.state);
        match step {
            Step::Devices => self.code.is_none(),
            Step::More
            | Step::Issue
            | Step::Back
            | Step::Select(_)
            | Step::FindDevice
            | Step::ApplyFilter
            | Step::ClearFilter => false,
            Step::Create => self.filter.is_none() && state != Some(State::Pending),
            Step::Copy => {
                self.code.is_some()
                    && r.is_some_and(|x| {
                        x.state == State::Pending && x.issued <= now() && x.expires > now()
                    })
            }
            Step::Check => r.is_some(),
            Step::Cancel => state == Some(State::Pending),
            Step::Revoke | Step::InspectWindow => state == Some(State::Used),
            Step::OpenWindow => {
                state == Some(State::Used) && self.window.as_ref().is_some_and(|v| v.opened == 0)
            }
            Step::EndWindow => {
                state == Some(State::Used)
                    && self
                        .window
                        .as_ref()
                        .is_some_and(|v| v.opened > 0 && v.valid_at(now()))
            }
            Step::Close => true,
        }
    }
}

pub(super) fn label(s: &Session) -> Result<String> {
    let hash = session_hash(&s.origin, &s.secret).context("expired session")?;
    session_id(&s.origin, &hash).context("invalid session")
}

pub(super) fn secret() -> Result<Zeroizing<String>> {
    let mut buf = Zeroizing::new([0u8; 32]);
    getrandom::getrandom(buf.as_mut()).map_err(|_| anyhow::anyhow!("no entropy"))?;
    Ok(Zeroizing::new(URL_SAFE_NO_PAD.encode(buf.as_slice())))
}

fn sign(s: &Session, current: &Screen, step: Step, seed: Option<&str>) -> Result<Command> {
    let o = &current.overview;
    let (change, invite, device) = match (step, seed, o.current.as_ref()) {
        (Step::Issue, Some(seed), _) => {
            let reviewed = current
                .preview
                .as_ref()
                .context("missing review")?
                .reviewed(s, o)?;
            let key = catalog::key(seed).context("invalid seed")?;
            (
                Change::CreateReviewed(reviewed),
                URL_SAFE_NO_PAD.encode(key.verifying_key().as_bytes()),
                String::new(),
            )
        }
        (Step::Cancel, None, Some(r)) if r.state == State::Pending => {
            (Change::Cancel, r.invite.clone(), String::new())
        }
        (Step::Revoke, None, Some(r)) if r.state == State::Used => {
            (Change::Revoke, r.invite.clone(), r.device.clone())
        }
        _ => anyhow::bail!("invalid change"),
    };
    sign_command(s, o, change, invite, device)
}

fn sign_command(
    s: &Session,
    o: &Overview,
    change: Change,
    invite: String,
    device: String,
) -> Result<Command> {
    ensure!(
        o.owner == s.id
            && o.session_id == label(s)?
            && o.target.valid(&s.origin)
            && s.expires > now(),
        "invalid scope"
    );
    let mut c = Command {
        change,
        invite,
        device,
        owner: s.id.clone(),
        session_id: o.session_id.clone(),
        resource: o.target.resource(&s.origin),
        issued: now(),
        signature: String::new(),
    };
    enclave::account_invitation(&s.origin, &mut c)?;
    Ok(c)
}

fn checked(
    s: &Session,
    body: &str,
    prior: Option<&Screen>,
    cmd: Option<&Command>,
    at: u64,
) -> Result<Overview> {
    let shape: serde_json::Value = serde_json::from_str(body)?;
    ensure!(
        shape["target"].is_object()
            && shape
                .get("current")
                .is_some_and(|r| r.is_null() || r.is_object()),
        "unexpected shape"
    );
    let o: Overview = serde_json::from_str(body)?;
    ensure!(
        o.owner == s.id
            && o.session_id == label(s)?
            && s.expires > at
            && o.target.valid(&s.origin)
            && o.current.as_ref().is_none_or(|r| r.valid(at)),
        "wrong account"
    );
    if let Some(p) = prior {
        ensure!(p.overview.target == o.target, "route changed");
        let r = o.current.as_ref().context("missing invitation")?;
        if let Some(c) = cmd {
            ensure!(
                r.invite == c.invite
                    && match c.change {
                        Change::Create | Change::CreateChecked(_) => false,
                        Change::CreateReviewed(_) =>
                            r.state == State::Pending && r.issued == c.issued,
                        Change::Cancel => r.state == State::Cancelled,
                        Change::Open | Change::Stop(_) => false,
                        Change::Revoke => r.state == State::Revoked && r.device == c.device,
                    },
                "wrong receipt"
            );
        } else {
            let old = p.overview.current.as_ref().context("no previous record")?;
            ensure!(
                old.invite == r.invite
                    && old.issued == r.issued
                    && (old.device.is_empty() || old.device == r.device)
                    && match old.state {
                        State::Used => matches!(r.state, State::Used | State::Revoked),
                        State::Pending => true,
                        closed => closed == r.state,
                    },
                "unexpected record"
            );
        }
    }
    Ok(o)
}

impl Panel {
    fn reset_preview(self, note: &str) {
        self.confirm.set(None);
        self.invitation.update(|value| {
            if let Some(v) = value {
                v.preview = None
            }
        });
        self.info.set(note.into());
    }

    pub(super) fn expire_code(self) {
        if !self.busy.get()
            && self.invitation.with(|s| {
                s.as_ref()
                    .and_then(|s| s.preview.as_ref())
                    .is_some_and(|v| !v.live())
            })
        {
            self.reset_preview("设备清单核对已过期，请重新查询。");
        }
        if self.invitation.with(|s| {
            s.as_ref()
                .and_then(|v| v.window.as_ref())
                .is_some_and(|v| !v.valid_at(now()))
        }) {
            self.invitation.update(|s| {
                if let Some(v) = s {
                    v.window = None
                }
            });
            self.confirm.set(None);
            self.info
                .set("授权时段已过期或本机时间已变化。请重新查询。".into());
        }
        if self.invitation.with(|s| {
            s.as_ref()
                .is_some_and(|s| s.code.is_some() && !s.permit(Step::Copy))
        }) {
            self.invitation.update(|s| {
                if let Some(s) = s {
                    s.code = None
                }
            });
            self.confirm.set(None);
        }
    }
    pub(super) fn manage_invite(self, s: Rc<Session>, action: Action) {
        if self.busy.get() || lifecycle() != Lifecycle::Active || s.expires <= now() {
            return;
        }
        let (prior, command, seed) = match action {
            Action::Invitations => {
                self.dismiss_grant();
                self.inventory.set(None);
                (None, None, None)
            }
            Action::Invite(step, epoch) => {
                if epoch != self.epoch.get() {
                    return;
                }
                let Some(mut current) = self.invitation.get() else {
                    return;
                };
                if !current.permit(step) {
                    return;
                }
                if step == Step::Close {
                    self.dismiss_grant();
                    return;
                }
                if !current.bound(&s) {
                    self.dismiss_grant();
                    self.info
                        .set("无法核对原客户端，请重新查看登记设备。".into());
                    return;
                }
                let step = match step {
                    Step::Create => {
                        self.inspect_active(s, current, epoch);
                        return;
                    }
                    Step::Back => {
                        self.reset_preview("已取消本次创建。");
                        return;
                    }
                    Step::FindDevice | Step::ApplyFilter | Step::ClearFilter => {
                        self.edit_filter(current, step);
                        return;
                    }
                    Step::Devices | Step::More => {
                        self.browse(s, current, step == Step::More, epoch);
                        return;
                    }
                    Step::InspectWindow | Step::OpenWindow | Step::EndWindow => {
                        self.manage_window(s, current, step, epoch);
                        return;
                    }
                    Step::Select(i) => {
                        let Some(page) = current.history.take() else {
                            return;
                        };
                        let Some(row) = page.devices.get(i) else {
                            return;
                        };
                        if !current.visible(&s.origin, row) {
                            return;
                        }
                        current.overview.current = Some(row.clone());
                        Step::Check
                    }
                    _ => step,
                };
                if !matches!(step, Step::Check | Step::Issue) && self.confirm.get() != Some(action)
                {
                    self.confirm.set(Some(action));
                    self.info.set(
                        match step {
                            Step::Copy => {
                                "将覆盖本机剪贴板，最多保留 60 秒。仅粘贴到可信的私密渠道。"
                            }
                            Step::Cancel => "仅取消下方未使用的登记码。",
                            _ => "请核对设备指纹。撤销会停用此设备在该账号的登记，不能再次登记同一密钥。",
                        }
                        .into(),
                    );
                    return;
                }
                self.confirm.set(None);
                if step == Step::Copy {
                    let Some(r) = &current.overview.current else {
                        return;
                    };
                    let Some(code) = current.code else { return };
                    let seconds = r.expires.saturating_sub(now()).min(60);
                    self.export_code(code, seconds);
                    return;
                }
                // Do not retain an exported code in the network task.
                current.code = None;
                if step == Step::Check {
                    (Some(current), None, None)
                } else {
                    let seed = if step == Step::Issue {
                        match secret() {
                            Ok(seed) => Some(seed),
                            Err(_) => {
                                self.info.set("生成失败，未签名。".into());
                                return;
                            }
                        }
                    } else {
                        None
                    };
                    let Ok(cmd) = sign(&s, &current, step, seed.as_ref().map(|s| s.as_str()))
                    else {
                        self.info.set("未签名，请重新核对。".into());
                        return;
                    };
                    if step == Step::Issue && !current.preview.as_ref().is_some_and(|v| v.live()) {
                        self.reset_preview("设备清单核对已过期，未提交。请重新查询。");
                        return;
                    }
                    (Some(current), Some(cmd), seed)
                }
            }
            _ => return,
        };
        let epoch = self.epoch.get();
        if !matches!(action, Action::Invitations)
            && !matches!(action,Action::Invite(_,n) if n==epoch)
        {
            return;
        }
        if lifecycle() != Lifecycle::Active || s.expires <= now() {
            return;
        }
        self.confirm.set(None);
        self.busy.set(true);
        self.info.set("正在核对邀请状态…".into());
        self.launch(async move {
            let result = async {
                let body = if let Some(c) = &command {
                    serde_json::to_vec(c)?
                } else if let Some(old) = &prior {
                    serde_json::to_vec(&Lookup {
                        lookup: old
                            .overview
                            .current
                            .as_ref()
                            .context("missing")?
                            .invite
                            .clone(),
                    })?
                } else {
                    b"{}".to_vec()
                };
                let request = HttpRequest::post(format!("{}/v1/grants/invite", s.origin), body)
                    .header("Authorization", format!("Bearer {}", s.secret.as_str()));
                let (status, body) = send(request).await?;
                ensure!(status == 200, "server refused");
                let overview = checked(&s, &body, prior.as_ref(), command.as_ref(), now())?;
                let code = if let Some(r) = overview
                    .current
                    .as_ref()
                    .filter(|r| r.state == State::Pending)
                {
                    if let Some(seed) = seed {
                        let scope = binding(&s.id, &overview.target.resource(&s.origin), &r.invite);
                        Some(Rc::new(Zeroizing::new(format!(
                            "dk1.{scope}.{}",
                            seed.as_str()
                        ))))
                    } else {
                        if self.epoch.get() == epoch {
                            self.invitation
                                .with(|v| v.as_ref().and_then(|s| s.code.clone()))
                        } else {
                            None
                        }
                    }
                } else {
                    None
                };
                let screen = Screen {
                    overview,
                    preview: None,
                    filter: prior.and_then(|p| p.filter),
                    code,
                    history: None,
                    window: None,
                };
                ensure!(screen.bound(&s), "client mismatch");
                Ok::<_, anyhow::Error>(screen)
            }
            .await;
            self.busy.set(false);
            if self.epoch.get() != epoch || lifecycle() != Lifecycle::Active {
                return;
            }
            match result {
                Ok(screen) => {
                    self.info.set("请核对本站邀请和设备状态。".into());
                    self.invitation.set(Some(screen));
                }
                Err(_) => {
                    self.dismiss_grant();
                    self.info.set(
                        "未确认邀请状态。请核对站点授权，再打开邀请查询。不会自动重试。".into(),
                    );
                }
            }
        });
    }

    fn export_code(self, code: Rc<Zeroizing<String>>, seconds: u64) {
        if seconds == 0 {
            return;
        }
        #[cfg(target_os = "ios")]
        {
            if enclave::copy_invitation(code.as_str(), seconds).is_ok() {
                self.info
                    .set("已请求复制到本机剪贴板，最多保留 60 秒。".into());
            } else {
                self.info.set("未能复制。".into());
            }
        }
        #[cfg(all(not(target_os = "ios"), test))]
        {
            self.busy.set(true);
            self.launch(async move {
                let _ = set_clipboard_text(code.as_str().to_owned()).await;
                self.busy.set(false);
                self.info.set("测试剪贴板已更新".into());
            });
        }
        #[cfg(all(not(target_os = "ios"), not(test)))]
        {
            let _ = code;
            self.info.set("需要在 iPhone 上复制。".into());
        }
    }

    pub(super) fn invitation_card(self) -> impl IntoElement {
        let epoch = self.epoch.get();
        let control = move |step: Step, normal: &'static str, confirm: &'static str| {
            let action = Action::Invite(step, epoch);
            when(
                move || {
                    self.invitation
                        .with(|s| s.as_ref().is_some_and(|s| s.permit(step)))
                },
                move || {
                    button()
                        .p_3()
                        .items_center()
                        .rounded(px(10.))
                        .bg(move || theme().background)
                        .disabled(move || self.busy.get() || lifecycle() != Lifecycle::Active)
                        .on_press(move || self.perform(action))
                        .child(text(move || {
                            if self.confirm.get() == Some(action) {
                                confirm
                            } else {
                                normal
                            }
                        }))
                },
            )
        };
        view()
            .gap_2()
            .child(text(move || {
                let Some(s) = self.current.get() else {
                    return String::new();
                };
                self.invitation
                    .with(|v| v.as_ref().map(|x| x.label(&s.origin)).unwrap_or_default())
            }))
            .child(control(
                Step::Create,
                "创建一次性登记码",
                "创建一次性登记码",
            ))
            .child(control(Step::Back, "返回核对设备", "返回核对设备"))
            .child(control(Step::Issue, "确认签名并创建", "确认签名并创建"))
            .child(control(Step::Copy, "复制登记码到本机", "确认覆盖剪贴板"))
            .child(control(Step::Check, "核对登记状态", "核对登记状态"))
            .child(control(Step::Cancel, "取消本次邀请", "确认签名取消邀请"))
            .child(control(Step::InspectWindow, "查看环境授权", "查看环境授权"))
            .child(control(
                Step::OpenWindow,
                "允许此设备使用五分钟",
                "确认签名开启五分钟授权",
            ))
            .child(control(
                Step::EndWindow,
                "结束环境授权",
                "确认签名结束本次授权",
            ))
            .child(control(Step::Revoke, "撤销此登记设备", "确认签名撤销设备"))
            .child(control(
                Step::FindDevice,
                "按原客户端指纹查找",
                "按原客户端指纹查找",
            ))
            .child(self.filter_field(epoch))
            .child(control(
                Step::ApplyFilter,
                "仅显示匹配设备",
                "仅显示匹配设备",
            ))
            .child(control(Step::ClearFilter, "取消指纹筛选", "取消指纹筛选"))
            .child(self.device_rows(epoch))
            .child(control(Step::More, "查看更早的设备", "查看更早的设备"))
            .child(when(
                move || {
                    self.invitation
                        .with(|s| s.as_ref().is_some_and(|v| v.history.is_none()))
                },
                move || control(Step::Devices, "查看邀请登记设备", "查看邀请登记设备"),
            ))
            .child(when(
                move || {
                    self.invitation
                        .with(|s| s.as_ref().is_some_and(|v| v.history.is_some()))
                },
                move || control(Step::Devices, "刷新并回到最新", "刷新并回到最新"),
            ))
            .child(control(Step::Close, "关闭邀请页面", "关闭邀请页面"))
    }
}

#[cfg(all(test, not(target_os = "ios")))]
mod tests;
