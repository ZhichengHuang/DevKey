//! Multiple actionable requests must be selected explicitly. Never index or
//! identify one by a short code, a display string, or its position on screen.
use super::Entry;
use nsh_base::{button, theme};
use nsh_core::prelude::*;

fn summary(entry: &Entry) -> String {
    let scope = &entry.scope;
    let state = match entry.state.as_str() {
        "waiting" => "等待审批",
        "active" => "已批准",
        "applied" => "网络测试中",
        _ => "请刷新",
    };
    format!(
        "{} · {state}\n{} · {}\n申请 {}",
        scope.check_code(),
        scope.project,
        scope.operation,
        scope.id
    )
}

pub(super) fn picker(
    rows: Signal<Vec<Entry>>,
    choosing: Signal<bool>,
    busy: Signal<bool>,
) -> impl IntoElement {
    view()
        .gap_2()
        .child(text("选择要核对的申请").font_weight(FontWeight::SEMIBOLD))
        .child(
            text("按核对码找到任务，点开查看详情。选中不会批准申请。")
                .text_color(move || theme().muted_foreground),
        )
        .child(dynamic(move || {
            let mut list = view().gap_2();
            for entry in rows.get() {
                let label = summary(&entry);
                list = list.child(
                    button()
                        .p_3()
                        .rounded(px(12.))
                        .bg(move || theme().secondary)
                        .on_press(move || {
                            if busy.get() || !choosing.get() {
                                return;
                            }
                            let mut current = rows.get();
                            if let Some(index) = current.iter().position(|row| row == &entry) {
                                current.rotate_left(index);
                                rows.set(current);
                                choosing.set(false);
                            }
                        })
                        .child(text(label)),
                );
            }
            list
        }))
}
