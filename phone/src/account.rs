//! Volatile self-hosted account sessions. No token or signing material is
//! available to the Mac approval bridge or its pairing UI.
mod clients;
mod grants;
mod history;
mod inbox;
mod invitations;
mod manage;
mod multi;
mod readiness;
mod site_link;
mod summary;
use super::{enclave, now, origin};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use devkey_cloud::{SESSION_SECONDS, SessionInfo, session_hash};
pub(crate) use multi::Accounts;
use nsh_base::{button, input, theme};
use nsh_core::prelude::*;
use std::{rc::Rc, time::Duration};
pub(crate) use summary::Reader;
use zeroize::Zeroizing;

#[derive(PartialEq)]
struct Session {
    origin: String,
    id: String,
    secret: Zeroizing<String>,
    expires: u64,
}

#[derive(Copy, Clone, PartialEq)]
enum Action {
    Clients(clients::Scope),
    Client(clients::Step, u64),
    Invitations,
    Invite(invitations::Step, u64),
    OpenLookup(grants::Kind),
    Lookup(grants::Kind, u64),
    CloseLookup(u64),
    NextGrant,
    NextStream,
    KeepApproval(u64),
    ForgetApproval(u64),
    CheckApproval(u64),
    WithdrawApproval(u64),
    Decide(bool, u64),
    CopyId,
    CopyFinance(u64),
    CheckRegistration,
    Enroll,
    Login,
    Refresh,
    Review,
    Older,
    Revoke(usize),
    Others,
    Logout,
    LogoutAll,
}

fn validate(body: &str, expected: &str, at: u64) -> Result<SessionInfo> {
    ensure!(body.len() <= 1024, "large account response");
    let state: SessionInfo = serde_json::from_str(body)?;
    ensure!(
        state.account_id == expected
            && state.active_sessions > 0
            && state.expires > at
            && state.expires - at <= SESSION_SECONDS + 90,
        "invalid session"
    );
    Ok(state)
}
async fn send(mut req: HttpRequest) -> Result<(u16, String)> {
    req.follow_redirects = false;
    req.cache = nsh_core::platform::HttpCache::NoStore;
    let reply = super::wait::bounded(
        fetch(req.header("Content-Type", "application/json")),
        nsh_core::time::now() + Duration::from_secs(20),
    )
    .await
    .context("account request timed out")?
    .map_err(|_| anyhow::anyhow!("offline"))?;
    if reply.status() != 200 {
        // Never display a provider or edge error document in the app.
        return Ok((reply.status(), String::new()));
    }
    let body = reply.text();
    ensure!(body.len() <= 2048, "large account response");
    Ok((reply.status(), body))
}
#[derive(Clone, PartialEq)]
struct Cooldown {
    site: String,
    until: u64,
}

impl Cooldown {
    fn remaining(&self, site: &str, at: u64) -> u64 {
        if site == self.site {
            self.until.saturating_sub(at).min(60)
        } else {
            0
        }
    }
}

enum LoginReply {
    SignedIn(Rc<Session>, u64),
    Limited(Cooldown),
}

fn login_reply(
    site: String,
    id: String,
    secret: Zeroizing<String>,
    status: u16,
    body: &str,
    at: u64,
) -> Result<LoginReply> {
    if status == 429 {
        return Ok(LoginReply::Limited(Cooldown {
            site,
            until: at.saturating_add(60),
        }));
    }
    ensure!(status == 200, "session refused");
    let info = validate(body, &id, at)?;
    Ok(LoginReply::SignedIn(
        Rc::new(Session {
            origin: site,
            id,
            secret,
            expires: info.expires,
        }),
        info.active_sessions,
    ))
}

async fn start(site: String, enroll: bool) -> Result<LoginReply> {
    let mut bytes = Zeroizing::new([0u8; 32]);
    getrandom::getrandom(bytes.as_mut()).map_err(|_| anyhow::anyhow!("no device entropy"))?;
    let secret = Zeroizing::new(URL_SAFE_NO_PAD.encode(bytes.as_slice()));
    let hash = session_hash(&site, &secret).context("invalid commitment")?;
    let proof = enclave::login(&site, now(), hash, enroll)?;
    let id = proof
        .account_id(&site, now())
        .context("invalid signature")?;
    let (status, body) = send(HttpRequest::post(
        format!("{site}/v1/session"),
        serde_json::to_vec(&proof)?,
    ))
    .await?;
    login_reply(site, id, secret, status, &body, now())
}
impl Session {
    fn request(&self, action: Action, at: u64) -> Result<HttpRequest> {
        ensure!(self.expires > at, "session expired");
        let path = match action {
            Action::Review | Action::Older => "sessions",
            Action::Revoke(_) => "revoke-session",
            Action::Others => "logout-others",
            Action::Refresh => "me",
            Action::Logout => "logout",
            Action::LogoutAll => "logout-all",
            _ => anyhow::bail!("invalid session action"),
        };
        // The destination is fixed at login. Never consult an editable field.
        let mut req = HttpRequest::post(format!("{}/v1/{path}", self.origin), b"{}".to_vec())
            .header("Authorization", format!("Bearer {}", self.secret.as_str()));
        req.follow_redirects = false;
        Ok(req)
    }
    async fn call(&self, action: Action) -> Result<Option<u64>> {
        let (status, body) = send(self.request(action, now())?).await?;
        if status == 403 {
            return Ok(None);
        }
        ensure!(status == 200, "session refused");
        if action == Action::Refresh {
            let info = validate(&body, &self.id, now())?;
            ensure!(info.expires == self.expires, "unexpected expiry change");
            return Ok(Some(info.active_sessions));
        }
        let receipt: serde_json::Value = serde_json::from_str(&body)?;
        ensure!(receipt["signed_out"] == true, "unknown result");
        Ok(Some(0))
    }
}

// Placed in the app root so folding the account settings does not abandon
// live credentials. No session is ever serialized to Keychain or preferences.
#[derive(Clone, Copy)]
pub(super) struct Panel {
    owner: Owner,
    domain: Signal<String>,
    site_draft: Signal<Option<site_link::Draft>>,
    current: Signal<Option<Rc<Session>>>,
    sites: Stored<Vec<Signal<Option<Rc<Session>>>>>,
    inbox: inbox::Inbox,
    busy: Signal<bool>,
    readiness: Signal<Option<String>>,
    cooldown: Signal<Option<Cooldown>>,
    confirm: Signal<Option<Action>>,
    clients: Signal<Option<clients::Screen>>,
    inventory: Signal<Option<manage::Page>>,
    info: Signal<String>,
    lookup: Signal<Option<grants::Lookup>>,
    grant: Signal<Option<grants::Review>>,
    invitation: Signal<Option<invitations::Screen>>,
    unclaimed: Signal<Option<grants::Unclaimed>>,
    last_review: Signal<Option<grants::Tracked>>,
    handoff: Signal<Option<grants::FinanceLink>>,
    saved: Signal<grants::Saved>,
    declarations: grants::Declarations,
    epoch: Signal<u64>,
}
impl Panel {
    pub(super) fn new() -> Self {
        let panel = Self {
            owner: Owner::current(),
            domain: signal(String::new()),
            site_draft: signal(None),
            current: signal(None),
            sites: stored(vec![]),
            inbox: inbox::Inbox::new(),
            busy: signal(false),
            readiness: signal(None),
            cooldown: signal(None),
            confirm: signal(None),
            clients: signal(None),
            inventory: signal(None),
            lookup: signal(None),
            grant: signal(None),
            invitation: signal(None),
            unclaimed: signal(None),
            last_review: signal(None),
            handoff: signal(None),
            saved: signal(grants::Saved::default()),
            declarations: grants::Declarations::new(),
            epoch: signal(0),
            info: signal("账号独立于 Mac 审批。请只登录你信任的站点。".into()),
        };
        effect(move || {
            if crate::wait::interruption().is_some() {
                untracked(move || panel.close_inbox());
            }
        });
        effect(move || {
            if lifecycle() == nsh_core::platform::Lifecycle::Background {
                untracked(move || {
                    panel.dismiss_grant();
                    if panel.inventory.with(Option::is_some) {
                        panel.inventory.set(None);
                        panel.confirm.set(None);
                        panel.info.set("已隐藏登录会话列表，请重新查看。".into());
                    }
                });
            }
        });
        set_interval(Duration::from_secs(5), move || {
            panel.expire_site();
            panel.expire_code();
            panel.expire_clients();
            panel.expire_reviews();
            panel.expire_handoff();
            panel.expire_unclaimed();
            if !panel.busy.get()
                && panel
                    .current
                    .with(|v| v.as_ref().is_some_and(|s| s.expires <= now()))
            {
                panel.clear("会话已过期，请重新登录");
            }
        });
        panel
    }
    fn clear(self, note: &str) {
        self.dismiss_grant();
        self.current.set(None);
        self.confirm.set(None);
        self.inventory.set(None);
        self.info.set(note.into());
    }
    fn active(self, session: &Session, count: u64) {
        let remaining = session.expires.saturating_sub(now()).div_ceil(60);
        self.info.set(format!(
            "已登录 · {}\n账号 ID · {}\n有效会话 {count} 个 · 查询时剩余约 {remaining} 分钟",
            session.origin, session.id
        ));
    }
    // Keep the exchange alive even if the user folds the account panel.
    fn launch(self, task: impl Future<Output = ()> + 'static) {
        self.owner.run(|| spawn(task));
    }
    fn export_code(self, code: Rc<Zeroizing<String>>, seconds: u64) {
        if seconds == 0 {
            return;
        }
        #[cfg(target_os = "ios")]
        {
            if enclave::copy_local(code.as_str(), seconds).is_ok() {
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

    fn copy_id(self, site: String) {
        let Ok(id) = enclave::enrollment_id(&site) else {
            self.info
                .set("无法读取本站账号密钥，请检查手机密码与生物识别设置。".into());
            return;
        };
        self.busy.set(true);
        self.launch(async move {
            let note = if matches!(set_clipboard_text(id.clone()).await, ClipboardWrite::Failed) {
                "复制失败，请手动核对"
            } else {
                "账号 ID 已复制"
            };
            self.info
                .set(format!("{site}\n{id}\n{note}，仅交给可信管理员。"));
            self.busy.set(false);
        });
    }
    fn perform(self, action: Action) {
        if self.busy.get() || self.site_draft.with(Option::is_some) || self.inbox_open() {
            return;
        }
        if matches!(action, Action::Clients(_) | Action::Client(..)) {
            if let Some(s) = self.current.get() {
                self.manage_clients(s, action);
            }
            return;
        }
        if self.clients.with(Option::is_some) {
            return;
        }
        if matches!(action, Action::Invitations | Action::Invite(..)) {
            if let Some(s) = self.current.get() {
                self.manage_invite(s, action)
            }
            return;
        }
        if let Action::CopyFinance(epoch) = action {
            self.copy_finance(epoch);
            return;
        }
        if let Action::KeepApproval(epoch) | Action::ForgetApproval(epoch) = action {
            self.file_review(epoch, matches!(action, Action::KeepApproval(_)));
            return;
        }
        if let Action::CheckApproval(epoch) | Action::WithdrawApproval(epoch) = action {
            if epoch != self.epoch.get() {
                return;
            }
            if let Some(session) = self.current.get() {
                self.approval_status(session, action);
            }
            return;
        }
        if matches!(
            action,
            Action::NextGrant
                | Action::NextStream
                | Action::Decide(..)
                | Action::OpenLookup(_)
                | Action::Lookup(..)
                | Action::CloseLookup(_)
        ) {
            if let Some(session) = self.current.get() {
                self.review_grant(session, action);
            }
            return;
        }
        self.dismiss_grant();
        if matches!(
            action,
            Action::Review | Action::Older | Action::Revoke(_) | Action::Others
        ) {
            if let Some(session) = self.current.get() {
                self.manage(session, action);
            }
            return;
        }
        if action == Action::LogoutAll && self.confirm.get() != Some(action) {
            let Some(session) = self.current.get() else {
                return;
            };
            self.confirm.set(Some(action));
            self.info.set(format!(
                "将退出 {} 上此账号的所有会话，其他站点和 Mac 配对不受影响。",
                session.origin
            ));
            return;
        }
        self.confirm.set(None);
        self.inventory.set(None);
        if let Some(session) = self.current.get() {
            if matches!(
                action,
                Action::CopyId | Action::CheckRegistration | Action::Enroll | Action::Login
            ) {
                return;
            }
            self.busy.set(true);
            self.info.set("正在联系账号服务…".into());
            self.launch(async move {
                match session.call(action).await {
                    Ok(Some(n)) if action == Action::Refresh => self.active(&session, n),
                    Ok(Some(_)) => self.clear("已退出登录"),
                    Ok(None) => self.clear("会话已失效，请重新登录"),
                    Err(_) if action == Action::Refresh => {
                        self.info.set("未能验证会话，请检查网络后重试".into())
                    }
                    Err(_) => {
                        self.clear("已清除本机会话，服务端退出未确认。请重新登录并退出所有会话。")
                    }
                }
                self.busy.set(false);
            });
        } else {
            if !matches!(
                action,
                Action::CopyId | Action::CheckRegistration | Action::Enroll | Action::Login
            ) {
                return;
            }
            let Ok(site) = origin(&self.domain.get()) else {
                self.info.set("请输入账号域名".into());
                return;
            };
            if matches!(action, Action::Login | Action::Enroll)
                && self.sites.with(|sites| {
                    sites.iter().any(|s| {
                        s.with(|session| session.as_ref().is_some_and(|s| s.origin == site))
                    })
                })
            {
                self.info.set("本站已登录，请从多站点收件箱进入。".into());
                return;
            }
            if action == Action::CopyId {
                return self.copy_id(site);
            }
            if let Some(limit) = self.cooldown.get() {
                let remaining = limit.remaining(&site, now());
                if remaining > 0 {
                    self.info
                        .set(format!("本站登录请求过多，请在 {remaining} 秒后重试。"));
                    return;
                }
            }
            self.busy.set(true);
            if action == Action::CheckRegistration {
                return self.check_registration(site);
            }
            self.info.set("正在验证本站专用密钥…".into());
            self.launch(async move {
                match start(site, action == Action::Enroll).await {
                    Ok(LoginReply::Limited(limit)) => {
                        self.cooldown.set(Some(limit));
                        self.info.set("本站登录请求过多，请在 60 秒后重试。".into());
                    }
                    Ok(LoginReply::SignedIn(session, count)) => {
                        self.active(&session, count);
                        self.current.set(Some(session));
                    }
                    Err(_) => self.info.set(
                        "未能登录，请点「检查我的注册状态」，并核对生物识别和设备时间。".into(),
                    ),
                }
                self.busy.set(false);
            });
        }
    }
    pub(super) fn view(self) -> impl IntoElement {
        let control = move |label: &'static str, action: Action| {
            button()
                .disabled(move || self.busy.get())
                .disabled_style(|s| s.opacity(0.5))
                .items_center()
                .p_3()
                .bg(move || theme().primary)
                .rounded(px(10.))
                .on_press(move || self.perform(action))
                .child(
                    text(move || {
                        if matches!(action, Action::CopyFinance(_))
                            && self.confirm.get() == Some(action)
                        {
                            "确认复制到本机"
                        } else if matches!(action, Action::WithdrawApproval(_))
                            && self.confirm.get() == Some(action)
                        {
                            "确认撤回这笔批准"
                        } else if action == Action::Others && self.confirm.get() == Some(action) {
                            "确认退出其他会话"
                        } else if action == Action::LogoutAll && self.confirm.get() == Some(action)
                        {
                            "确认退出所有会话"
                        } else {
                            label
                        }
                    })
                    .text_color(move || theme().primary_foreground),
                )
        };
        view()
            .gap_2()
            .p_3()
            .bg(move || theme().secondary)
            .rounded(px(12.))
            .child(text("独立部署账号").text_size(px(18.)))
            .child(when(move || self.current.with(Option::is_some) && self.sites.with(|sites|
                sites.iter().filter(|s| s.with(Option::is_some)).count()>1),
                move || text(move || self.current.with(|s|s.as_ref().map(|s|format!("当前账号站点 · {}",s.origin)).unwrap_or_default()))
            ))
            .child(text(move || self.readiness.get().unwrap_or_else(|| self.info.get())))
            .child(
                when(
                    move || self.current.with(Option::is_some),
                    move || when(move || self.inbox_open(),move || self.inbox_card()).otherwise(move ||
                    when(move || self.clients.with(Option::is_some),move || self.client_card()).otherwise(move || {
                        view()
                            .gap_2()
                            .child(view().flex_row().flex_wrap().gap_2()
                                .child(control("刷新会话", Action::Refresh))
                                .child(when(
                                    move || self.idle_for_browsing() && self.queue_reader().is_some(),
                                    move || self.inbox_button(),
                                )))
                            .child(when(move||self.grant.with(Option::is_some),move||self.grant_card()))
                            .child(when(move||self.invitation.with(Option::is_some),move||self.invitation_card()))
                            .child(when(move||self.last_review.with(Option::is_some),move||{
                                let epoch = self.epoch.get();
                                view().gap_2()
                                  .child(text(move||self.last_review.with(|q|q.as_ref().map(grants::Tracked::label).unwrap_or_default())))
                                  .child(when(move||self.handoff.with(Option::is_some),move||control("复制费用复核链接",Action::CopyFinance(epoch))))
                                  .child(control("查询领取状态",Action::CheckApproval(epoch)))
                                  .child(control("撤回本次批准",Action::WithdrawApproval(epoch)))
                                  .child(self.receipt_declaration(epoch))
                                  .child(text("仅在当前账号页面暂存，收起或退到后台即清除。"))
                                  .child(control("暂存回执并返回",Action::KeepApproval(epoch)))
                                  .child(control("移除本机这笔回执",Action::ForgetApproval(epoch)))
                            }))
                            .child(when(move || self.lookup.with(Option::is_some), move || {
                                let epoch = self.epoch.get();
                                let kind = self.lookup.with(|v| v.as_ref().map(|v|v.kind).unwrap_or(grants::Kind::Catalog));
                                view().gap_2()
                                    .child(text(match kind {
                                        grants::Kind::Finance => "使用成员的费用复核链接或完整编号，再输入独立保存的客户端指纹。请勿粘贴成员的生成申请链接或密码。",
                                        grants::Kind::Cosign => "仅限双人模式。请从可信渠道取得成员的完整申请编号和登记指纹。指纹只在本机比对。",
                                        grants::Kind::Pinned => "仅查模型列表。请使用登记时独立保存的客户端指纹。指纹只在本机核对，请勿输入密码或密钥。",
                                        grants::Kind::PaidLink => "仅查计费生成申请。任何人都能制作链接。批准可能产生费用，请独立核对正文、模型、上限和核对码。",
                                        grants::Kind::Link => "仅在当前账号查找模型列表授权。任何人都能制作链接。请独立核对站点、编号、客户端和核对码。",
                                        _ => "粘贴客户端显示的完整编号。仅在当前账号查找，不会自动批准。",
                                    }))
                                    .child(self.lookup_field(epoch, false, kind))
                                    .child(when(move|| kind==grants::Kind::Finance,move||self.finance_hint()))
                                    .child(when(move || matches!(kind,grants::Kind::Pinned|grants::Kind::Cosign|grants::Kind::Finance), move || view().gap_2()
                                        .child(self.lookup_field(epoch, true, kind))
                                        .child(control(if kind==grants::Kind::Finance{"核对指纹并查找费用"}else if kind==grants::Kind::Cosign{"核对指纹并查找成员申请"}else{"核对指纹并查找"}, Action::Lookup(kind, epoch)))
                                    ).otherwise(move || when(move ||kind.is_link(),
                                        move || view().gap_2()
                                            .child(self.link_summary())
                                            .child(control(if kind==grants::Kind::PaidLink{"核对链接并查找计费申请"}else{"核对链接并查找"}, Action::Lookup(kind, epoch)))
                                    ).otherwise(move || view().gap_2()
                                        .child(control("查找模型列表授权", Action::Lookup(grants::Kind::Catalog, epoch)))
                                        .child(control("查找计费生成申请", Action::Lookup(grants::Kind::Paid, epoch))))))
                                    .child(control("取消查找",Action::CloseLookup(epoch)))
                            }).otherwise(move || view().gap_2()
                                .child(control("粘贴模型列表查找链接",Action::OpenLookup(grants::Kind::Link)))
                                .child(control("粘贴计费生成查找链接",Action::OpenLookup(grants::Kind::PaidLink)))
                                .child(when(move ||self.inventory.with(Option::is_none),move||view().flex_row().gap_2()
                                    .child(control("所有者联签成员申请",Action::OpenLookup(grants::Kind::Cosign)).flex_1())
                                    .child(control("所有者复核成员费用",Action::OpenLookup(grants::Kind::Finance)).flex_1())))
                                .child(control("按编号和指纹查找",Action::OpenLookup(grants::Kind::Pinned)))
                                .child(control("按编号查找申请",Action::OpenLookup(grants::Kind::Catalog)))
                                .child(control("查看云端模型申请",Action::NextGrant))
                                .child(control("查看计费生成申请",Action::NextStream))))
                            .child(when(move|| self.can_browse_receipts(),move|| self.receipts_panel()))
                            .child(when(move||self.show_saved(),move||self.saved_panel()))
                            .child(when(move||self.invitation.with(Option::is_none),move||control("邀请新客户端",Action::Invitations)))
                            .child(when(move||self.idle_for_browsing(),move||control("管理本站云端客户端", Action::Clients(clients::Scope::Registration))))
                            .child(when(move||self.idle_for_browsing(),move||control("管理设备计费许可", Action::Clients(clients::Scope::PaidText))))
                            .child(control("查看其他会话", Action::Review))
                            .child(when(
                                move || self.inventory.with(Option::is_some),
                                move || self.rows(),
                            ))
                            .child(when(
                                move || self.inventory.with(|v| v.as_ref().and_then(manage::Page::next).is_some()),
                                move || control("查看更早的会话", Action::Older),
                            ))
                            .child(when(
                                move || self.inventory.with(|v| v.as_ref().is_some_and(|i| !i.list.others.is_empty())),
                                move || control("退出其他会话", Action::Others),
                            ))
                            .child(control("退出登录", Action::Logout))
                            .child(control("退出所有会话", Action::LogoutAll))
                    })),
                )
                .otherwise(move || {
                    when(move || self.site_draft.with(Option::is_some), move || self.site_card())
                    .otherwise(move || view()
                        .gap_2()
                        .child(when(move || self.domain.with(String::is_empty), move || self.site_entry()))
                        .child(
                            input()
                                .value(move || self.domain.get())
                                .placeholder("账号域名，如 accounts.example.com")
                                .on_change(move |s: &str| {
                                    if !self.busy.get() && self.site_draft.with(Option::is_none) {
                                        self.readiness.set(None);
                                        self.domain.set(s.trim().to_ascii_lowercase());
                                        self.info.set(
                                            "登录有效期为 15 分钟，退出应用后需重新登录。".into(),
                                        );
                                    }
                                })
                                .p_3()
                                .border_1()
                                .border_color(move || theme().input)
                                .text_color(move || theme().foreground)
                                .rounded(px(10.)),
                        )
                        .child(control("登录已有账号", Action::Login))
                        .child(control("注册并登录", Action::Enroll))
                        .child(text("若需管理员批准，请先复制本站账号 ID。首次复制会在本机创建密钥，无需联网，不会注册。"))
                        .child(control("复制本站账号 ID", Action::CopyId))
                        .child(text("检查会使用生物识别，向本站发送公钥和查询签名。首次检查会创建本站密钥，不注册、不登录。"))
                        .child(control("检查我的注册状态", Action::CheckRegistration)))
                }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> Session {
        Session {
            origin: "https://accounts.example.org".into(),
            id: "alice".into(),
            secret: Zeroizing::new("session-secret".into()),
            expires: 100,
        }
    }

    #[test]
    fn login_budget_is_site_specific_and_never_accepts_an_error_as_a_session() {
        let site = "https://accounts.example.org";
        let reply = |status| {
            login_reply(
                site.into(),
                "alice".into(),
                Zeroizing::new("private".into()),
                status,
                r#"{"account_id":"alice","expires":200,"active_sessions":1}"#,
                100,
            )
        };
        let LoginReply::Limited(limit) = reply(429).unwrap() else {
            panic!("expected a cooldown")
        };
        assert_eq!(limit.remaining(site, 100), 60);
        assert_eq!(limit.remaining(site, 159), 1);
        assert_eq!(limit.remaining(site, 160), 0);
        assert_eq!(limit.remaining("https://other.example.org", 101), 0);
        assert!(reply(503).is_err());
        assert!(reply(403).is_err());
        assert!(matches!(reply(200), Ok(LoginReply::SignedIn(_, 1))));
    }

    #[test]
    fn session_calls_pin_origin_and_reject_expiry_and_wrong_purpose() {
        let active = session();
        for (action, endpoint) in [
            (Action::Refresh, "me"),
            (Action::Logout, "logout"),
            (Action::LogoutAll, "logout-all"),
        ] {
            let req = active.request(action, 99).unwrap();
            assert!(!req.follow_redirects);
            assert_eq!(
                req.url,
                format!("https://accounts.example.org/v1/{endpoint}")
            );
            assert_eq!(
                req.headers,
                vec![(
                    "Authorization".to_owned(),
                    "Bearer session-secret".to_owned()
                )]
            );
            assert!(active.request(action, 100).is_err());
        }
        assert!(active.request(Action::Login, 99).is_err());
        assert!(active.request(Action::Enroll, 99).is_err());
        assert!(active.request(Action::CopyId, 99).is_err());
    }

    #[test]
    fn only_expected_identity_and_bounded_expiry_are_shown() {
        let state = |expires: u64, count: u64| {
            serde_json::json!({"account_id":"alice","expires":expires,"active_sessions":count})
                .to_string()
        };
        assert!(validate(&state(200, 2), "alice", 150).is_ok());
        assert!(validate(&state(200, 2), "bob", 150).is_err());
        assert!(validate(&state(200, 2), "alice", 200).is_err());
        assert!(validate(&state(200, 0), "alice", 150).is_err());
        assert!(validate(&state(10000, 1), "alice", 150).is_err());
    }

    #[component]
    fn PreviewId() -> impl IntoElement {
        let panel = Panel::new();
        panel.domain.set("TEst.example.org".into());
        panel.view()
    }

    #[test]
    fn enrollment_preview_is_local_and_site_specific() -> Result<()> {
        let site = "https://test.example.org";
        let id = enclave::enrollment_id(site)?;
        let mut config = nsh_engine::EngineConfig::new(nsh_engine::Root::of::<PreviewId>());
        let network =
            std::sync::Arc::new(nsh_testing::StubNetwork::new::<nsh_testing::StubRoute>([]));
        config.network = Some(network.clone());
        let mut app = nsh_testing::Headless::start(config).unwrap();
        app.wait_for("复制本站账号 ID").unwrap();
        app.press("复制本站账号 ID").unwrap();
        app.wait_for(&format!(
            "text:{site}\n{id}\n账号 ID 已复制，仅交给可信管理员。"
        ))
        .unwrap();
        assert_eq!(app.screen().clipboard(), Some(id.as_str()));
        assert!(network.requests().is_empty());
        assert!(app.shows("注册并登录") && !app.shows("退出登录"));
        Ok(())
    }

    #[component]
    fn SignedIn() -> impl IntoElement {
        let panel = Panel::new();
        let mut user = session();
        user.expires = now() + 300;
        panel.current.set(Some(Rc::new(user)));
        let open = signal(true);
        view()
            .child(
                button()
                    .on_press(move || open.set(!open.get()))
                    .child(text("切换面板")),
            )
            .child(when(move || open.get(), move || panel.view()))
    }

    #[test]
    fn logout_survives_panel_closure_and_times_out_without_retries() {
        use nsh_testing::{Headless, StubNetwork, StubResponse};
        for (delay, outcome) in [
            (1, "已退出登录"),
            (
                30,
                "已清除本机会话，服务端退出未确认。请重新登录并退出所有会话。",
            ),
        ] {
            let mut config = nsh_engine::EngineConfig::new(nsh_engine::Root::of::<SignedIn>());
            config.clock = nsh_core::time::Clock::manual(std::time::UNIX_EPOCH);
            let mut response = StubResponse::default();
            response.status = 200;
            response.body = br#"{"signed_out":true}"#.to_vec();
            response.delay = Duration::from_secs(delay);
            let network = std::sync::Arc::new(
                StubNetwork::new([(
                    "POST https://accounts.example.org/v1/logout".to_owned(),
                    response,
                )])
                .with_clock(config.clock.clone()),
            );
            config.network = Some(network.clone());
            let mut app = Headless::start(config).unwrap();
            app.first_render().unwrap();
            app.pause_clock().unwrap();
            app.press("退出登录").unwrap();
            app.wait_for("正在联系账号服务…").unwrap();
            app.press("切换面板").unwrap();
            assert!(!app.shows("退出登录"));
            app.fast_forward(Duration::from_secs(delay.min(21)))
                .unwrap();
            app.press("切换面板").unwrap();
            app.wait_for(outcome).unwrap();
            app.fast_forward(Duration::from_secs(35)).unwrap();
            assert!(app.shows(outcome) && app.shows("登录已有账号"));
            assert_eq!(network.requests().len(), 1);
        }
    }

    #[test]
    fn other_sessions_require_confirmation() {
        let mut app =
            nsh_testing::Headless::start(nsh_engine::EngineConfig::new(nsh_engine::Root::of::<
                SignedIn,
            >()))
            .unwrap();
        app.wait_for("退出登录").unwrap();
        app.wait_for("刷新会话").unwrap();
        app.press("退出所有会话").unwrap();
        app.wait_for("确认退出所有会话").unwrap();
        app.wait_for_gone("注册并登录", Duration::from_millis(200))
            .unwrap();
    }
}
