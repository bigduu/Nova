//! The UI thread owns all signals. Work on the runtime only gets owned
//! requests. Bind tasks to the window, not to a button that may be replaced.
mod form;
mod library;
mod style;

use super::controller::{
    Action, Auth, Catalog, Connection, Controller, Error, Input as Draft, JobState, Kind, Model,
    Status, Transport,
};
use nsh_core::prelude::*;
use std::time::{Duration, Instant};
use style::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Library,
    Settings,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Op {
    Save,
    Probe,
    Test,
    List,
    Refresh,
}

#[derive(Clone, Copy)]
struct Ui {
    root: Owner,
    service: Stored<Controller>,
    zh: Signal<bool>,
    page: Signal<Page>,
    current: Signal<Option<Connection>>,
    catalog: Signal<Option<Result<Catalog, Error>>>,
    pending: Signal<Option<Op>>,
    note: Signal<Option<(String, bool)>>,
    scan: Stored<u64>,
    filter: Signal<usize>,
    detail: Signal<String>,
    form: form::Form,
}

pub(super) fn center(service: Controller, zh: Signal<bool>) -> impl IntoElement {
    let ui = Ui {
        root: Owner::current(),
        service: stored(service),
        zh,
        page: signal(Page::Library),
        current: signal(None),
        catalog: signal(None),
        pending: signal(None),
        note: signal(None),
        scan: stored(0),
        filter: signal(0),
        detail: signal(String::new()),
        form: form::Form::new(),
    };
    ui.refresh();
    view().flex_1().child(dynamic(move || {
        let page = ui.page.get();
        let zh = ui.zh.get();
        let p = Palette::get();
        let mut header = row()
            .h(px(64.))
            .px(px(26.))
            .bg(rgb(p.card))
            .border_b_1()
            .border_color(rgb(p.line))
            .gap(px(12.))
            .child(logo())
            .child(bold("Nova", 21., p.ink))
            .child(view().w(px(1.)).h(px(20.)).bg(rgb(p.line)))
            .child(label(tr(zh, "模型中心", "Model Center"), 15., p.muted))
            .child(view().flex_1());
        if page == Page::Library {
            header = header.child(
                button(tr(zh, "刷新", "Refresh"), Tone::Quiet, move || {
                    ui.refresh()
                })
                .disabled(move || ui.pending.get().is_some()),
            );
        }
        let header = header.child(button(tr(zh, "EN", "中文"), Tone::Soft, move || {
            ui.note.set(None);
            ui.zh.set(!zh);
        }));
        let main = match page {
            Page::Library => ui.library(zh, p),
            Page::Settings => ui.editor(zh, p),
        };
        view()
            .flex_1()
            .bg(rgb(p.bg))
            .child(header)
            .child(dynamic(move || {
                ui.note.get().map(|(msg, bad)| {
                    row()
                        .bg(rgb(if bad { p.warn } else { p.faint }))
                        .px(px(28.))
                        .py(px(6.))
                        .gap(px(12.))
                        .child(label(msg, 13., if bad { p.danger } else { p.accent }).flex_1())
                        .child(button(
                            tr(zh, "关闭", "Dismiss"),
                            Tone::Quiet,
                            move || ui.note.set(None),
                        ))
                })
            }))
            .child(main)
    }))
}

impl Ui {
    fn run(self, future: impl std::future::Future<Output = ()> + 'static) {
        self.root.run(|| drop(spawn(future)));
    }
    fn notify(self, msg: impl Into<String>) {
        self.note.set(Some((msg.into(), false)))
    }
    fn fail(self, error: Error) {
        self.note
            .set(Some((error.message(self.zh.get_untracked()).into(), true)))
    }
    fn refresh(self) {
        self.load_catalog();
        self.submit(Op::Refresh, Draft::default());
    }
    fn load_catalog(self) {
        let seq = self.scan.with(|v| {
            *v += 1;
            *v
        });
        let service = self.service.get();
        self.run(async move {
            // Do not rescan the external drive just to update a progress bar.
            // Poll counters in memory until completion, then reread the files.
            while let Some(job) = service.progress().filter(|j| j.state == JobState::Running) {
                if self.scan.get() != seq {
                    return;
                }
                self.catalog.update(|snapshot| {
                    if let Some(Ok(catalog)) = snapshot {
                        catalog.job = Some(job);
                    }
                });
                timer(Duration::from_millis(500)).await;
            }
            if self.scan.get() == seq {
                let result = service
                    .spawn(service.catalog())
                    .await
                    .unwrap_or(Err(Error::Storage));
                if self.scan.get() != seq {
                    return;
                }
                self.catalog.set(Some(result));
            }
        });
    }
    fn job(self, id: &str, action: Action) {
        self.note.set(None);
        match self.service.get().job(id, action) {
            Ok(()) => self.load_catalog(),
            Err(e) => self.fail(e),
        }
    }
    fn submit(self, op: Op, draft: Draft) {
        if self.pending.get_untracked().is_some() {
            return;
        }
        self.note.set(None);
        self.pending.set(Some(op));
        let service = self.service.get();
        let start = Instant::now();
        self.run(async move {
            let zh = self.zh.get_untracked();
            let result = match op {
                Op::List => {
                    let result = service
                        .spawn(service.list(draft))
                        .await
                        .unwrap_or(Err(Error::Connection));
                    self.pending.set(None);
                    match result {
                        Ok(ids) if ids.is_empty() => self.notify(tr(
                            zh,
                            "没有可用模型，请手动填写 ID。",
                            "No models returned. Enter the ID manually.",
                        )),
                        Ok(ids) => {
                            self.form.offset.set(0);
                            self.form.list.set(ids);
                        }
                        Err(e) => self.fail(e),
                    }
                    return;
                }
                Op::Save => service.spawn(service.save(draft)).await,
                Op::Refresh => service.spawn(service.current()).await,
                Op::Probe | Op::Test => service.spawn(service.test(draft)).await,
            }
            .unwrap_or(Err(Error::Connection));
            self.pending.set(None);
            match result {
                Ok(conn) if op == Op::Test || op == Op::Probe => {
                    if op == Op::Probe {
                        self.current.update(|c| {
                            if let Some(c) = c {
                                c.status = Status::Ready
                            }
                        });
                    }
                    self.notify(format!(
                        "{} · {} · {} ms",
                        tr(zh, "连接成功", "Connected"),
                        short_id(&conn.model),
                        start.elapsed().as_millis()
                    ));
                }
                Ok(conn) => {
                    self.current.set(Some(conn));
                    if op == Op::Save {
                        self.back();
                        self.notify(tr(
                            zh,
                            "已保存，下次输入时生效。",
                            "Saved. Changes apply on your next request.",
                        ));
                    }
                }
                Err(error) => {
                    if op == Op::Probe {
                        self.current.update(|c| {
                            if let Some(c) = c {
                                c.status = Status::Unavailable
                            }
                        });
                    }
                    if op == Op::Refresh {
                        self.current.set(None);
                    }
                    self.fail(error)
                }
            }
        });
    }
    fn back(self) {
        self.form.reset(Draft::default());
        self.note.set(None);
        self.page.set(Page::Library);
    }
    fn edit(self, connection: &Connection) {
        self.note.set(None);
        self.form.reset(connection.input());
        self.page.set(Page::Settings);
    }
}

fn short_id(id: &str) -> &str {
    match id.split_once('/') {
        Some((account, model))
            if account.len() == 36
                && account.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') =>
        {
            model
        }
        _ => id,
    }
}
