//! The summary stores no tickets until the user requests one queue.
//! A row is only a locator. Opening it always requires a fresh account read.
use super::*;
use devkey_cloud::grants::summary::{Entry, PAGE_SIZE, Position, Window};
use nsh_core::time::Instant;

// A cloud-only view neither loads nor authenticates against the Mac book.
// The existing combined view must still validate its exact original book.
#[derive(Clone, Copy)]
pub(crate) enum Host {
    Combined(Overview, Signal<bool>),
    Account(account::Panel),
    Multi(account::Accounts, usize),
}

impl Host {
    fn panel(self) -> account::Panel {
        match self {
            Self::Combined(overview, _) => overview.account.active(),
            Self::Account(panel) => panel,
            Self::Multi(hub, i) => hub.panel(i),
        }
    }
    fn current(self, original: Option<&Book>) -> bool {
        match (self, original) {
            (Self::Combined(overview, accounts), Some(original)) => {
                !accounts.get()
                    && overview.combined.get()
                    && !overview.running.get()
                    && overview.book.with(|book| book == original)
                    && Book::load().is_ok_and(|book| &book == original)
            }
            (Self::Account(panel), None) => panel.inbox_open(),
            (Self::Multi(hub, _), None) => hub.fresh(),
            _ => false,
        }
    }
    fn label(self, label: &str) -> String {
        if let Self::Multi(hub, i) = self
            && let Some(reader) = hub.panel(i).queue_reader()
            && let Ok(site) = reader.site()
        {
            return format!("站点 · {site}\n{label}");
        }
        label.to_owned()
    }

    fn clear(self) {
        match self {
            Self::Combined(overview, _) => overview.clear(),
            Self::Account(panel) => panel.close_inbox(),
            Self::Multi(hub, _) => hub.close(),
        }
    }
}

pub(crate) async fn counts(
    reader: &account::Reader,
    expires: Instant,
    message: Signal<String>,
    current: impl Fn() -> bool,
) -> Result<(String, Vec<Queue>)> {
    let mut lines = vec![reader.site()?];
    let mut available = Vec::new();
    for (queue, label) in [
        (Queue::Catalog, "模型列表待审批"),
        (Queue::Paid, "计费生成待核对"),
    ] {
        ensure!(current() && now() < expires);
        message.set(format!("正在查询云端 · {label}"));
        let until = (now() + PER_SITE).min(expires);
        let reply = wait::bounded(reader.read(queue), until).await;
        ensure!(current() && now() < expires);
        let reply = reply.filter(|_| now() < until);
        if matches!(reply, Some(Ok(1..))) {
            available.push(queue);
        }
        let value = match reply {
            Some(Ok(LIMIT)) => format!("{LIMIT}+ 条"),
            Some(Ok(count)) => format!("{count} 条"),
            _ => "未核实".into(),
        };
        lines.push(format!("{label} {value}"));
    }
    Ok((lines.join("\n"), available))
}

#[derive(Clone, PartialEq)]
struct Binding {
    reader: account::Reader,
    original: Option<Book>,
    expires: Instant,
    queues: Vec<Queue>,
}

#[derive(Clone, PartialEq)]
struct Links {
    queue: Queue,
    previous: Option<Position>,
    next: Option<Position>,
}

impl Links {
    // Keep only two boundaries. Going back also performs a fresh read.
    fn from_window(window: &Window) -> Self {
        let (earlier, later) = match window.position {
            Position::Before { .. } => (window.more, true),
            Position::After { .. } => (true, window.more),
            _ => (false, window.more),
        };
        let entries = &window.page.entries;
        let previous = entries
            .first()
            .filter(|_| earlier)
            .map(|e| Position::Before {
                issued: e.issued,
                device: e.device.clone(),
            });
        let next = entries.last().filter(|_| later).map(|e| Position::After {
            issued: e.issued,
            device: e.device.clone(),
        });
        Self {
            queue: window.page.queue,
            previous,
            next,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Listing {
    owner: Owner,
    binding: Signal<Option<Binding>>,
    rows: Signal<Vec<(Queue, Entry)>>,
    links: Signal<Option<Links>>,
    pending: Signal<bool>,
    note: Signal<String>,
    task: Stored<Option<Spawned<()>>>,
}

impl Listing {
    pub(crate) fn new() -> Self {
        Self {
            owner: Owner::current(),
            binding: signal(None),
            rows: signal(vec![]),
            links: signal(None),
            pending: signal(false),
            note: signal(String::new()),
            task: stored(None),
        }
    }
    pub(crate) fn bind(
        self,
        reader: account::Reader,
        original: Option<Book>,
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
        self.links.set(None);
        self.pending.set(false);
        self.rows.set(vec![]);
        self.note.set(String::new());
    }
    pub(crate) fn reset(self) {
        self.close();
        self.binding.set(None);
    }
    fn available(self, queue: Queue) -> bool {
        self.binding
            .with(|b| b.as_ref().is_some_and(|b| b.queues.contains(&queue)))
    }
    // A slot can be reused for a different site after logout. Even a
    // matching ticket tuple must have been rendered for this same login.
    fn login(self) -> Option<account::Reader> {
        self.binding.with(|b| b.as_ref().map(|b| b.reader.clone()))
    }
    fn checked(self, host: Host, queue: Queue) -> Option<Binding> {
        self.binding.get().filter(|b| {
            b.queues.contains(&queue)
                && now() < b.expires
                && b.reader.current(host.panel())
                && wait::interruption().is_none()
                && host.current(b.original.as_ref())
        })
    }
    fn load(self, host: Host, queue: Queue, position: Position) {
        if self.pending.get() {
            return;
        }
        let Some(binding) = self.checked(host, queue) else {
            host.clear();
            return;
        };
        self.close();
        self.pending.set(true);
        self.note.set("正在读取申请编号…".into());
        let until = (now() + PER_SITE).min(binding.expires);
        let task = self.owner.run(|| {
            spawn(async move {
                let result = wait::bounded(binding.reader.list(queue, position), until).await;
                if self.checked(host, queue).as_ref() != Some(&binding) {
                    self.pending.set(false);
                    self.rows.set(vec![]);
                    self.note
                        .set("连接或会话已变化，请重新查看待审申请。".into());
                    return;
                }
                self.pending.set(false);
                if let Some(Ok(window)) = result.filter(|_| now() < until) {
                    self.links.set(Some(Links::from_window(&window)));
                    let entries = window.page.entries;
                    self.note.set(format!(
                        "本页 {} 笔，按发起时间排序。翻页会重新查询，点选一笔读取详情。",
                        entries.len()
                    ));
                    self.rows
                        .set(entries.into_iter().map(|entry| (queue, entry)).collect());
                } else {
                    self.note
                        .set("未能核实列表，申请可能已变化。请重新查看待审申请。".into());
                }
            })
        });
        self.task.replace(Some(task));
    }
    fn open(self, host: Host, i: usize, row: &(Queue, Entry)) {
        if self.pending.get() || !self.rows.with(|rows| rows.get(i) == Some(row)) {
            return;
        }
        let Some(binding) = self.checked(host, row.0) else {
            host.clear();
            return;
        };
        if !row.1.current(crate::now()) {
            self.close();
            self.note.set("所选申请已过期，请重新查看待审申请。".into());
            return;
        }
        if let Host::Multi(hub, i) = host {
            if !hub.select(i, &binding.reader) {
                return;
            }
        } else {
            host.clear();
            if let Host::Combined(_, accounts) = host {
                accounts.set(true);
            }
        }
        binding.reader.open(host.panel(), row.0, row.1.clone());
    }
    pub(crate) fn view(self, host: Host) -> impl IntoElement {
        let mut panel = view().gap_2();
        for (queue, label) in [
            (Queue::Catalog, "列出模型列表申请"),
            (Queue::Paid, "列出计费生成申请"),
        ] {
            panel = panel.child(when(
                move || self.available(queue) && !self.pending.get(),
                move || {
                    let shown = self.login();
                    button()
                        .p_3()
                        .rounded(px(10.))
                        .bg(move || theme().background)
                        .on_press(move || {
                            if shown.is_some() && shown == self.login() {
                                self.load(host, queue, Position::First {});
                            }
                        })
                        .child(text(host.label(label)))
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
                        .child(text(host.label("关闭申请列表"))),
                )
            },
        ));
        for i in 0..PAGE_SIZE {
            panel = panel.child(when(
                move || self.rows.with(|rows| i < rows.len()),
                move || {
                    let login = self.login();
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
                            if let Some(row) = &row
                                && login.is_some()
                                && login == self.login()
                            {
                                self.open(host, i, row)
                            }
                        })
                        .child(text(host.label(&label)))
                },
            ));
        }
        for (previous, label) in [(true, "上一页申请"), (false, "下一页申请")] {
            let target = move || {
                self.links.with(|links| {
                    let links = links.as_ref()?;
                    let position = if previous {
                        links.previous.clone()
                    } else {
                        links.next.clone()
                    }?;
                    Some((links.queue, position))
                })
            };
            panel = panel.child(when(
                move || target().is_some(),
                move || {
                    let shown = target();
                    let login = self.login();
                    button()
                        .p_3()
                        .rounded(px(10.))
                        .bg(move || theme().background)
                        .on_press(move || {
                            if let Some((queue, ref position)) = shown
                                && login.is_some()
                                && login == self.login()
                                && target() == shown
                            {
                                self.load(host, queue, position.clone());
                            }
                        })
                        .child(text(host.label(label)))
                },
            ));
        }
        panel
    }
}
