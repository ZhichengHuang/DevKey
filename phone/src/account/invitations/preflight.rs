//! Bind creation to the live device set from retained invitations for this target.
//! Never infer identity or a replacement from the count.
use super::*;
use catalog::invitations::{DeviceReview, DeviceSet, InspectDevices};
use nsh_core::time::Instant;

#[derive(Clone, PartialEq)]
pub(super) struct Preview {
    resource: String,
    review: DeviceReview,
    owner: String,
    session: String,
    at: u64,
    started: Instant,
}

impl Preview {
    pub(super) fn live(&self) -> bool {
        let clock = nsh_core::time::now();
        let wall = now();
        clock >= self.started
            && clock.duration_since(self.started) < Duration::from_secs(60)
            && wall >= self.at
            && wall - self.at < 60
    }

    pub(super) fn reviewed(&self, s: &Session, o: &Overview) -> Result<DeviceReview> {
        ensure!(
            self.live()
                && self.review.valid()
                && self.owner == o.owner
                && self.session == o.session_id
                && self.resource == o.target.resource(&s.origin)
                && s.id == o.owner
                && label(s)? == o.session_id
                && s.expires > now(),
            "stale review"
        );
        Ok(self.review.clone())
    }

    pub(super) fn note(&self) -> String {
        let guidance = if self.review.active == 0 {
            "未发现仍有效的邀请登记。手工添加或已归档的设备不计入。"
        } else {
            "同一目标已有设备。如果只是重建环境，请先返回设备列表，按原指纹查找。新增登记不会替换或撤销旧设备。"
        };
        format!(
            "此账号和目标下仍有效的邀请登记设备 · {} 台\n{guidance}\n持码者可登记一台长期使用的客户端。请在一分钟内确认。发码时设备清单有变将停止创建。",
            self.review.active
        )
    }
}

async fn read(s: &Session, o: &Overview) -> Result<Preview> {
    let started = nsh_core::time::now();
    let at = now();
    ensure!(
        o.owner == s.id && o.session_id == label(s)? && o.target.valid(&s.origin) && s.expires > at,
        "stale session"
    );
    let q = InspectDevices {
        review_for: o.target.resource(&s.origin),
        nonce: secret()?.to_string(),
    };
    let request = HttpRequest::post(
        format!("{}/v1/grants/invite", s.origin),
        serde_json::to_vec(&q)?,
    )
    .header("Authorization", format!("Bearer {}", s.secret.as_str()));
    let (status, body) = send(request).await?;
    ensure!(status == 200 && body.starts_with('{'), "unavailable");
    let response: DeviceSet = serde_json::from_str(&body)?;
    ensure!(
        response.owner == s.id
            && response.session_id == o.session_id
            && response.resource == q.review_for
            && response.review.nonce == q.nonce,
        "wrong response"
    );
    let preview = Preview {
        resource: q.review_for,
        review: response.review,
        owner: response.owner,
        session: response.session_id,
        started,
        at,
    };
    preview.reviewed(s, o)?;
    Ok(preview)
}

impl Panel {
    pub(super) fn inspect_active(self, s: Rc<Session>, mut current: Screen, epoch: u64) {
        self.confirm.set(None);
        self.busy.set(true);
        self.info.set("正在核实已有的邀请登记设备…".into());
        self.launch(async move {
            let result = read(&s, &current.overview).await;
            self.busy.set(false);
            if self.epoch.get() != epoch
                || lifecycle() != Lifecycle::Active
                || !self
                    .current
                    .with(|active| active.as_ref().is_some_and(|active| Rc::ptr_eq(active, &s)))
            {
                return;
            }
            if let Ok(preview) = result {
                current.window = None;
                current.preview = Some(preview);
                self.invitation.set(Some(current));
                self.info
                    .set("请核对站点和已有设备数量。尚未创建登记码。".into());
            } else {
                self.info.set(
                    "无法核对已有设备。请检查网络、账号和站点版本。未签名或创建登记码。".into(),
                );
            }
        });
    }
}
