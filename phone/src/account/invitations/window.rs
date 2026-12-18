use super::*;
use devkey_cloud::grants::windows::{DURATION, Inspect};

pub(super) fn summary(info: &Info) -> String {
    let state = if info.opened == 0 {
        "当前未开启。".to_string()
    } else {
        format!(
            "查询时剩余约 {} 秒，已签发 {} / 2 次。请刷新核对。",
            (info.opened + DURATION).saturating_sub(now()),
            info.uses
        )
    };
    format!(
        "\n环境授权 · {state}\n仅此设备、此环境的测试模型列表。五分钟内最多签发两枚令牌，间隔约三分钟，每枚可重复读取最多 60 秒。无付费生成或 Mac 权限。关闭页面不会停止授权。"
    )
}

fn checked_window(
    s: &Session,
    current: &Screen,
    command: Option<&Command>,
    body: &str,
    at: u64,
) -> Result<Info> {
    ensure!(body.starts_with('{') && s.expires > at, "unavailable");
    let info: Info = serde_json::from_str(body)?;
    let row = current
        .overview
        .current
        .as_ref()
        .context("missing device")?;
    ensure!(
        info.owner == s.id
            && info.session_id == label(s)?
            && info.resource == current.overview.target.resource(&s.origin)
            && row.state == State::Used
            && info.invite == row.invite
            && info.device == row.device
            && info.valid_at(at),
        "mismatched window"
    );
    if let Some(c) = command {
        ensure!(
            match c.change {
                Change::Open => info.opened == c.issued,
                Change::Stop(_) => info.opened == 0,
                _ => false,
            },
            "unexpected approval"
        );
    }
    Ok(info)
}

impl Panel {
    pub(super) fn manage_window(self, s: Rc<Session>, mut current: Screen, step: Step, epoch: u64) {
        let action = Action::Invite(step, epoch);
        let Some(row) = current
            .overview
            .current
            .as_ref()
            .filter(|r| r.state == State::Used)
        else {
            return;
        };
        if current.code.is_some() || current.history.is_some() || !current.permit(step) {
            return;
        }
        if step == Step::OpenWindow && s.expires.saturating_sub(now()) < DURATION {
            self.confirm.set(None);
            self.info
                .set("会话剩余不足五分钟，请重新登录后再授权。".into());
            return;
        }
        if step != Step::InspectWindow && self.confirm.get() != Some(action) {
            self.confirm.set(Some(action));
            self.info.set(if step==Step::OpenWindow{
                "请核对设备指纹和目标。签名后该设备在五分钟内可请求两枚模型列表令牌，无需逐次确认。"
            }else{
                "请核对设备。结束当前时段并撤回该时段最近一枚令牌。快照网关仍需等待过期，已开始的读取无法追回。"
            }.into());
            return;
        }
        self.confirm.set(None);
        let q = Inspect {
            window_for: row.invite.clone(),
            device: row.device.clone(),
        };
        let change = match step {
            Step::InspectWindow => None,
            Step::OpenWindow => Some(Change::Open),
            Step::EndWindow => current.window.as_ref().map(|v| Change::Stop(v.opened)),
            _ => return,
        };
        let cmd = if let Some(change) = change {
            let Ok(cmd) = sign_command(
                &s,
                &current.overview,
                change,
                row.invite.clone(),
                row.device.clone(),
            ) else {
                self.info.set("未签名，请重新核对环境授权。".into());
                return;
            };
            Some(cmd)
        } else {
            None
        };
        if self.epoch.get() != epoch || lifecycle() != Lifecycle::Active || s.expires <= now() {
            return;
        }
        self.busy.set(true);
        self.info.set("正在核对设备和授权时段…".into());
        self.launch(async move {
            let result = async {
                let body = if let Some(c) = cmd.as_ref() {
                    serde_json::to_vec(c)?
                } else {
                    serde_json::to_vec(&q)?
                };
                let request = HttpRequest::post(format!("{}/v1/grants/invite", s.origin), body)
                    .header("Authorization", format!("Bearer {}", s.secret.as_str()));
                let (status, body) = send(request).await?;
                ensure!(status == 200, "unavailable");
                checked_window(&s, &current, cmd.as_ref(), &body, now())
            }
            .await;
            self.busy.set(false);
            if self.epoch.get() != epoch || lifecycle() != Lifecycle::Active {
                return;
            }
            match result {
                Ok(info) => {
                    current.window = Some(info);
                    self.invitation.set(Some(current));
                    self.info.set(
                        match step {
                            Step::OpenWindow => "已确认开启本次环境授权。",
                            Step::EndWindow => "已确认结束本次环境授权。",
                            _ => "请核对设备和授权时段。",
                        }
                        .into(),
                    );
                }
                Err(_) => {
                    self.dismiss_grant();
                    self.info.set(
                        "未确认环境授权状态。请检查站点开关和设备后重新查询，不会自动重试。".into(),
                    );
                }
            }
        });
    }
}
