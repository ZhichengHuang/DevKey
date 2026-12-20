//! Optional local matching against an independently saved dc1- fingerprint.
//! Neither the draft nor the comparison value is part of a Worker request.
use super::*;
use catalog::invitations::Record;

#[derive(Clone, PartialEq)]
pub(super) enum Filter {
    Editing(String),
    Active(String),
}

pub(super) fn fingerprint(site: &str, overview: &Overview, row: &Record) -> Option<String> {
    catalog::client_fingerprint(
        &overview.target.resource(site),
        &overview.owner,
        &row.device,
    )
}

impl Screen {
    pub(super) fn visible(&self, site: &str, row: &Record) -> bool {
        match &self.filter {
            None => true,
            Some(Filter::Editing(_)) => false,
            Some(Filter::Active(expected)) => {
                fingerprint(site, &self.overview, row).as_ref() == Some(expected)
            }
        }
    }

    // Recompute against the selected device on every transition to a
    // detail view or signed action. Never fall back to the newest device.
    pub(super) fn bound(&self, s: &Session) -> bool {
        if self.filter.is_none() {
            return true;
        }
        let o = &self.overview;
        o.owner == s.id
            && label(s).is_ok_and(|session| session == o.session_id)
            && o.target.valid(&s.origin)
            && (self.history.is_some()
                || o.current
                    .as_ref()
                    .is_some_and(|row| self.visible(&s.origin, row)))
    }

    pub(super) fn filter_note(&self, page: &Page, site: &str) -> &'static str {
        match &self.filter {
            Some(Filter::Editing(_)) => {
                "仅输入此前独立保存的完整客户端指纹。不要粘贴登记码或密钥。比对在手机上完成。"
            }
            Some(Filter::Active(_)) if page.devices.iter().any(|r| self.visible(site, r)) => {
                "本页有指纹匹配的设备。选择后会重新核对状态。"
            }
            Some(Filter::Active(_)) if page.more => "本页没有匹配的设备。可继续查看更早的设备。",
            Some(Filter::Active(_)) => "本页没有匹配的设备，已到末页。可刷新回到最新一页。",
            None if page.devices.is_empty() => "暂无通过邀请登记的设备。",
            None => "按邀请签发时间从新到旧。选择设备后会重新核对状态。",
        }
    }
}

impl Panel {
    pub(super) fn edit_filter(self, mut screen: Screen, step: Step) {
        self.confirm.set(None);
        let (value, note) = match step {
            Step::FindDevice => (
                Some(Filter::Editing(String::new())),
                "请核对此前保存的客户端指纹。",
            ),
            Step::ApplyFilter => {
                let Some(Filter::Editing(draft)) = &screen.filter else {
                    return;
                };
                let pin = draft.trim();
                if !pin.strip_prefix("dc1-").is_some_and(catalog::id) {
                    self.info.set("请填写以 dc1- 开头的完整客户端指纹。".into());
                    return;
                }
                (
                    Some(Filter::Active(pin.into())),
                    "仅显示与原指纹匹配的记录。翻页时保留筛选。",
                )
            }
            Step::ClearFilter => (None, "已取消指纹筛选，显示本页全部登记记录。"),
            _ => return,
        };
        screen.filter = value;
        self.invitation.set(Some(screen));
        self.info.set(note.into());
    }

    pub(super) fn filter_field(self, epoch: u64) -> impl IntoElement {
        when(
            move || {
                self.invitation.with(|s| {
                    matches!(
                        s.as_ref().and_then(|s| s.filter.as_ref()),
                        Some(Filter::Editing(_))
                    )
                })
            },
            move || {
                input()
                    .value(move || {
                        self.invitation
                            .with(|s| match s.as_ref().and_then(|s| s.filter.as_ref()) {
                                Some(Filter::Editing(value)) => value.clone(),
                                _ => String::new(),
                            })
                    })
                    .placeholder("原客户端指纹 dc1-…")
                    .on_change(move |value: &str| {
                        if self.busy.get()
                            || self.epoch.get() != epoch
                            || lifecycle() != Lifecycle::Active
                        {
                            return;
                        }
                        self.invitation.update(|s| {
                            if let Some(Filter::Editing(draft)) =
                                s.as_mut().and_then(|s| s.filter.as_mut())
                            {
                                *draft = if value.len() <= 64 {
                                    value.into()
                                } else {
                                    String::new()
                                };
                            }
                        });
                    })
                    .p_3()
                    .border_1()
                    .border_color(move || theme().input)
                    .text_color(move || theme().foreground)
                    .rounded(px(10.))
            },
        )
    }
}
