//! The site account's device roster is separate from both the Mac bridge
//! and the target-scoped invitation history. Never sign from a list row.
use super::*;
pub(super) use devkey_cloud::grants::clients::Scope;
use devkey_cloud::grants::{
    client_fingerprint,
    clients::{Kind, Reply, Request, Revocation, TextAccess},
};
use nsh_core::{platform::Lifecycle, time::Instant};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Step {
    First,
    Next,
    Select(usize),
    Revoke,
    DisableText,
    Close,
}

#[derive(Clone, PartialEq)]
pub(super) struct Screen {
    reply: Reply,
    started: Instant,
    at: u64,
}
impl Screen {
    fn fresh(&self) -> bool {
        let clock = nsh_core::time::now();
        let wall = now();
        clock >= self.started
            && clock.duration_since(self.started) < Duration::from_secs(60)
            && wall >= self.at
            && wall - self.at < 60
    }
    fn bound(&self, s: &Session) -> bool {
        self.fresh()
            && s.expires > now()
            && s.id == self.reply.owner
            && invitations::label(s).is_ok_and(|v| v == self.reply.session_id)
    }
    fn may_change(&self, step: Step) -> bool {
        self.reply.kind == Kind::Inspect
            && self.reply.clients.len() == 1
            && !self.reply.clients[0].revoked
            && match (self.reply.scope, step) {
                (Scope::Registration, Step::Revoke) => true,
                (Scope::PaidText, Step::DisableText) => {
                    self.reply.clients[0].text_access == Some(TextAccess::Enabled)
                }
                _ => false,
            }
    }
}

fn query(s: &Session, prior: Option<&Screen>, step: Step) -> Result<Request> {
    let nonce = invitations::secret()?.to_string();
    if step == Step::First {
        return Ok(Request::List {
            after: String::new(),
            nonce,
        });
    }
    let view = prior.filter(|v| v.bound(s)).context("stale client view")?;
    let p = &view.reply;
    match step {
        Step::Next if p.kind == Kind::List && p.more => Ok(Request::List {
            after: p.clients.last().context("missing anchor")?.device.clone(),
            nonce,
        }),
        Step::Select(i) if p.kind == Kind::List => Ok(Request::Inspect {
            device: p.clients.get(i).context("missing client")?.device.clone(),
            nonce,
        }),
        Step::Revoke | Step::DisableText if view.may_change(step) => {
            let mut command = Revocation {
                owner: s.id.clone(),
                session_id: p.session_id.clone(),
                resource: p.resource.clone(),
                device: p.clients[0].device.clone(),
                nonce,
                issued: now(),
                signature: String::new(),
            };
            enclave::account_client_revocation(&s.origin, p.scope, &mut command)?;
            ensure!(view.bound(s), "expired during confirmation");
            Ok(match p.scope {
                Scope::Registration => Request::Revoke(command),
                Scope::PaidText => Request::DisableText(command),
            })
        }
        _ => anyhow::bail!("unexpected client action"),
    }
}

async fn exchange(s: &Session, scope: Scope, q: &Request) -> Result<Reply> {
    let req = HttpRequest::post(
        format!("{}{}", s.origin, scope.path()),
        serde_json::to_vec(q)?,
    )
    .header("Authorization", format!("Bearer {}", s.secret.as_str()));
    let (status, body) = send(req).await?;
    ensure!(status == 200 && body.starts_with('{'), "unavailable");
    let reply: Reply = serde_json::from_str(&body)?;
    ensure!(
        reply.matches(q, &s.id, &invitations::label(s)?, scope),
        "wrong reply"
    );
    Ok(reply)
}

async fn manage(s: &Session, prior: Option<&Screen>, q: Request, scope: Scope) -> Result<Screen> {
    let started = nsh_core::time::now();
    let at = now();
    ensure!(
        s.expires > at && prior.is_none_or(|v| v.bound(s)),
        "expired"
    );
    ensure!(
        prior.is_none_or(|v| v.reply.scope == scope),
        "changed scope"
    );
    let reply = exchange(s, scope, &q).await?;
    if let Some(old) = prior {
        ensure!(
            old.bound(s) && old.reply.resource == reply.resource,
            "changed site"
        );
        if let Request::Inspect { .. } = q {
            ensure!(
                old.reply.clients.contains(&reply.clients[0]),
                "registration changed"
            );
        }
    }
    if let Request::DisableText(c) = q {
        // A lost reply, mismatching registration or failed readback leaves
        // the result unconfirmed. Never repeat the signed mutation.
        ensure!(
            prior.is_some_and(|v| v.bound(s)) && lifecycle() == Lifecycle::Active,
            "stale"
        );
        let readback = exchange(
            s,
            scope,
            &Request::Inspect {
                device: c.device,
                nonce: invitations::secret()?.to_string(),
            },
        )
        .await?;
        ensure!(
            readback.resource == reply.resource
                && readback.clients == reply.clients
                && prior.is_some_and(|v| v.bound(s)),
            "unconfirmed"
        );
    }
    let view = Screen { reply, started, at };
    ensure!(view.bound(s), "stale response");
    Ok(view)
}

impl Panel {
    pub(super) fn idle_for_browsing(self) -> bool {
        self.clients.with(Option::is_none)
            && self.invitation.with(Option::is_none)
            && self.grant.with(Option::is_none)
            && self.lookup.with(Option::is_none)
            && self.last_review.with(Option::is_none)
            && self.unclaimed.with(Option::is_none)
            && self.inventory.with(Option::is_none)
            && self.confirm.with(Option::is_none)
            && self.saved.with(grants::Saved::empty)
    }

    pub(super) fn expire_clients(self) {
        if self
            .clients
            .with(|c| c.as_ref().is_some_and(|v| !v.fresh()))
        {
            self.dismiss_grant();
            self.info.set("设备信息已过期，请重新核对。".into());
        }
    }
    pub(super) fn manage_clients(self, s: Rc<Session>, action: Action) {
        if self.busy.get() || lifecycle() != Lifecycle::Active || s.expires <= now() {
            return;
        }
        let prior = self.clients.get();
        let epoch = self.epoch.get();
        let (step, scope) = match (action, prior.as_ref()) {
            (Action::Clients(scope), None) if self.idle_for_browsing() => (Step::First, scope),
            (Action::Client(step, e), Some(view)) if epoch == e => (step, view.reply.scope),
            _ => return,
        };
        if step == Step::Close {
            self.dismiss_grant();
            return;
        }
        if matches!(step, Step::Revoke | Step::DisableText) && self.confirm.get() != Some(action) {
            if prior
                .as_ref()
                .is_some_and(|v| v.bound(&s) && v.may_change(step))
            {
                self.confirm.set(Some(action));
                let warning = if step == Step::DisableText {
                    "仅停用本账号下此设备的计费文本生成。保留登记和登录，重新开通需新密钥。已提交的请求仍可能计费。请核对完整编号，确认后需生物识别。"
                } else {
                    "撤销将停用本账号下该客户端的全部路由，无法恢复同一密钥。请核对完整编号和指纹，确认后需生物识别。"
                };
                self.info.set(warning.into());
            }
            return;
        }
        self.confirm.set(None);
        let Ok(q) = query(&s, prior.as_ref(), step) else {
            self.dismiss_grant();
            self.info.set("未提交，请重新核对设备和签名。".into());
            return;
        };
        if self.epoch.get() != epoch || s.expires <= now() || lifecycle() != Lifecycle::Active {
            return;
        }
        self.dismiss_grant();
        let active = self.epoch.get();
        self.info.set(
            if step == Step::DisableText {
                "正在停用计费许可并复查，若中断请重新查询。"
            } else if step == Step::Revoke {
                "正在提交撤销。若中断请重新查看设备状态。"
            } else {
                "正在核对本站客户端…"
            }
            .into(),
        );
        self.busy.set(true);
        self.launch(async move {
            let result = manage(&s, prior.as_ref(), q, scope).await;
            self.busy.set(false);
            if self.epoch.get() != active
                || lifecycle() != Lifecycle::Active
                || !self
                    .current
                    .with(|v| v.as_ref().is_some_and(|x| Rc::ptr_eq(x, &s)))
            {
                return;
            }
            if let Ok(screen) = result {
                self.info.set(
                    if step == Step::DisableText {
                        "已复查，计费许可已停用。客户端登记和登录会话保留，已提交的请求仍可能计费。"
                    } else if step == Step::Revoke {
                        "已确认撤销。请另行核对已发令牌，快照网关可能仍可用至过期。"
                    } else {
                        "仅管理当前账号的云端客户端。登录会话和 Mac 配对不受影响。"
                    }
                    .into(),
                );
                self.clients.set(Some(screen));
            } else {
                self.info.set(
                    if step == Step::DisableText {
                        "计费许可停用结果未确认，请重新查询，勿直接重试。"
                    } else if step == Step::Revoke {
                        "撤销结果未确认，请重新查询设备状态，勿直接重试。"
                    } else {
                        "无法核对设备，请检查站点是否开放管理、登录状态和网络。"
                    }
                    .into(),
                );
            }
        });
    }
    pub(super) fn client_card(self) -> impl IntoElement {
        let epoch = self.epoch.get();
        let mut card = view().gap_2();
        let (Some(v), Some(s)) = (self.clients.get(), self.current.get()) else {
            return card;
        };
        let control = move |step: Step, label: &'static str| {
            let action = Action::Client(step, epoch);
            button()
                .p_3()
                .rounded(px(10.))
                .bg(move || theme().background)
                .disabled(move || self.busy.get() || lifecycle() != Lifecycle::Active)
                .on_press(move || self.perform(action))
                .child(text(move || {
                    if step == Step::DisableText && self.confirm.get() == Some(action) {
                        "确认签名停用计费"
                    } else if step == Step::Revoke && self.confirm.get() == Some(action) {
                        "确认签名撤销此客户端"
                    } else {
                        label
                    }
                }))
        };
        let p = &v.reply;
        let title = match p.scope {
            Scope::PaidText => "设备计费许可 · 文本生成",
            Scope::Registration => "本站全部云端客户端",
        };
        card = card.child(text(format!(
            "{title}\n{}\n账号 {}\n含手工登记及已归档邀请。信息保留一分钟。",
            s.origin, p.owner
        )));
        if p.kind == Kind::List {
            if p.clients.is_empty() {
                card = card.child(text("没有云端客户端登记。"));
            }
            for (i, c) in p.clients.iter().enumerate() {
                let status = client_status(c);
                card = card.child(
                    button()
                        .p_3()
                        .rounded(px(10.))
                        .bg(move || theme().background)
                        .disabled(move || self.busy.get() || lifecycle() != Lifecycle::Active)
                        .on_press(move || self.perform(Action::Client(Step::Select(i), epoch)))
                        .child(text(format!(
                            "核对客户端 {} · {status}\n{}",
                            i + 1,
                            c.device
                        ))),
                );
            }
            if p.more {
                card = card.child(control(Step::Next, "下一页客户端"));
            }
        } else {
            let c = &p.clients[0];
            let pin = client_fingerprint(&p.resource, &p.owner, &c.device).unwrap_or_default();
            let status = client_status(c);
            card=card.child(text(format!("设备编号 · {status}\n{}\n本站当前路由的客户端指纹\n{pin}\n请与独立保存的原编号核对。此指纹仅用于对照当前路由。",c.device)));
            if v.may_change(Step::DisableText) {
                card = card.child(control(Step::DisableText, "仅停用计费文本生成"));
            }
            if v.may_change(Step::Revoke) {
                card = card.child(control(Step::Revoke, "撤销本站客户端"));
            }
        }
        card.child(control(Step::First, "重新查看第一页"))
            .child(control(Step::Close, "关闭客户端管理"))
    }
}

fn client_status(c: &devkey_cloud::grants::clients::Client) -> String {
    let registration = if c.revoked { "已撤销" } else { "未撤销" };
    let paid = match c.text_access {
        Some(TextAccess::Enabled) => "计费许可开启",
        Some(TextAccess::Disabled) => "计费许可已停用",
        Some(TextAccess::NotGranted) => "未开通计费",
        None => return registration.into(),
    };
    format!("{registration} · {paid}")
}
