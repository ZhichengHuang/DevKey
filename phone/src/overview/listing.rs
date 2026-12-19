//! The summary stores no tickets until the user requests one queue.
//! A row is only a locator. Opening it always requires a fresh account read.
use super::*;
use devkey_cloud::grants::summary::{Entry, PAGE_SIZE};
use nsh_core::time::Instant;

#[derive(Clone, PartialEq)]
struct Binding {
    reader: account::Reader,
    original: Book,
    expires: Instant,
    queues: Vec<Queue>,
}

#[derive(Clone, Copy)]
pub(super) struct Listing {
    binding: Signal<Option<Binding>>,
    rows: Signal<Vec<(Queue, Entry)>>,
    pending: Signal<bool>,
    note: Signal<String>,
    task: Stored<Option<Spawned<()>>>,
}

impl Listing {
    pub(super) fn new() -> Self {
        Self {
            binding: signal(None),
            rows: signal(vec![]),
            pending: signal(false),
            note: signal(String::new()),
            task: stored(None),
        }
    }
    pub(super) fn bind(
        self,
        reader: account::Reader,
        original: Book,
        expires: Instant,
        queues: Vec<Queue>,
    ) {
        self.binding.set(Some(Binding {
            reader,
            original,
            expires,
            queues,
        }));
    }
    fn close(self) {
        if let Some(task) = self.task.replace(None) {
            task.cancel()
        }
        self.pending.set(false);
        self.rows.set(vec![]);
        self.note.set(String::new());
    }
    pub(super) fn reset(self) {
        self.close();
        self.binding.set(None);
    }
    fn available(self, queue: Queue) -> bool {
        self.binding
            .with(|b| b.as_ref().is_some_and(|b| b.queues.contains(&queue)))
    }
    fn checked(self, overview: Overview, queue: Queue) -> Option<Binding> {
        self.binding.get().filter(|b| {
            b.queues.contains(&queue)
                && now() < b.expires
                && b.reader.current(overview.account)
                && overview.combined.get()
                && !overview.running.get()
                && wait::interruption().is_none()
                && overview.book.with(|book| book == &b.original)
                && Book::load().is_ok_and(|book| book == b.original)
        })
    }
    fn load(self, overview: Overview, queue: Queue) {
        if self.pending.get() {
            return;
        }
        let Some(binding) = self.checked(overview, queue) else {
            overview.clear();
            return;
        };
        self.close();
        self.pending.set(true);
        self.note.set("正在读取申请编号…".into());
        let until = (now() + PER_SITE).min(binding.expires);
        let task = overview.owner.run(|| {
            spawn(async move {
                let result = wait::bounded(binding.reader.list(queue), until).await;
                if self.checked(overview, queue).as_ref() != Some(&binding) {
                    self.pending.set(false);
                    self.rows.set(vec![]);
                    self.note.set("连接或会话已变化，请重新汇总。".into());
                    return;
                }
                self.pending.set(false);
                if let Some(Ok(entries)) = result.filter(|_| now() < until) {
                    self.note.set(format!(
                        "本次列出 {} 笔，按发起时间排序。点选一笔重新读取详情。",
                        entries.len()
                    ));
                    self.rows
                        .set(entries.into_iter().map(|entry| (queue, entry)).collect());
                } else {
                    self.note
                        .set("未能核实列表，申请可能已变化。请重新汇总。".into());
                }
            })
        });
        self.task.replace(Some(task));
    }
    fn open(self, overview: Overview, accounts: Signal<bool>, i: usize, row: &(Queue, Entry)) {
        if self.pending.get() || accounts.get() || !self.rows.with(|rows| rows.get(i) == Some(row))
        {
            return;
        }
        let Some(binding) = self.checked(overview, row.0) else {
            overview.clear();
            return;
        };
        if !row.1.current(crate::now()) {
            self.close();
            self.note.set("所选申请已过期，请重新汇总。".into());
            return;
        }
        overview.clear();
        accounts.set(true);
        binding.reader.open(overview.account, row.0, row.1.clone());
    }
    pub(super) fn view(self, overview: Overview, accounts: Signal<bool>) -> impl IntoElement {
        let mut panel = view().gap_2();
        for (queue, label) in [
            (Queue::Catalog, "列出模型列表申请"),
            (Queue::Paid, "列出计费生成申请"),
        ] {
            panel = panel.child(when(
                move || self.available(queue) && !self.pending.get(),
                move || {
                    button()
                        .p_3()
                        .rounded(px(10.))
                        .bg(move || theme().background)
                        .on_press(move || self.load(overview, queue))
                        .child(text(label))
                },
            ));
        }
        panel = panel.child(when(
            move || !self.note.with(String::is_empty),
            move || {
                view().gap_2().child(text(move || self.note.get())).child(
                    button()
                        .p_2()
                        .on_press(move || self.close())
                        .child(text("关闭申请列表")),
                )
            },
        ));
        for i in 0..PAGE_SIZE {
            panel = panel.child(when(
                move || self.rows.with(|rows| i < rows.len()),
                move || {
                    let row = self.rows.with(|rows| rows.get(i).cloned());
                    let label = row
                        .as_ref()
                        .map(|(q, e)| {
                            let kind = match q {
                                Queue::Catalog => "模型列表 · cg-",
                                Queue::Paid => "计费生成 · ",
                            };
                            format!("{kind}{}\n客户端 {}", e.ticket, e.device)
                        })
                        .unwrap_or_default();
                    button()
                        .p_3()
                        .rounded(px(10.))
                        .bg(move || theme().background)
                        .on_press(move || {
                            if let Some(row) = &row {
                                self.open(overview, accounts, i, row)
                            }
                        })
                        .child(text(label))
                },
            ));
        }
        panel
    }
}
