use super::*;

pub(super) fn model_info(id: &str, zh: bool) -> (&'static str, &'static str, u32, u32) {
    match id {
        "qwen" => (
            "Qwen3.5 · 4B",
            tr(
                zh,
                "本地问答 · 窗口元素定位",
                "Local chat · Locate controls",
            ),
            0xedeaff,
            0x6751c3,
        ),
        "dexter" => (
            "Dexter 1 · 0.8B",
            tr(
                zh,
                "视觉定位 · 查找桌面控件",
                "Vision · Find a desktop control",
            ),
            0xe5f2ff,
            0x166cac,
        ),
        "vlx" => (
            "VLX-Decide · 2B",
            tr(
                zh,
                "视觉验证 · 判断任务是否完成",
                "Vision · Check task completion",
            ),
            0xffeeda,
            0xb95b1d,
        ),
        _ => (
            "Whisper Base",
            tr(
                zh,
                "语音识别 · 多语言离线转写",
                "Speech · Offline transcription",
            ),
            0xdcf7ee,
            0x13705d,
        ),
    }
}
fn linux_model_hint(zh: bool) -> &'static str {
    tr(
            zh,
            "Linux 可下载和校验模型。运行本地模型请连接本机 HTTP 服务。",
            "Linux supports downloads and verification. For local inference, connect a local HTTP server.",
        )
}
pub(super) fn usage(id: &str, zh: bool) -> &'static str {
    if cfg!(target_os = "linux") {
        return linux_model_hint(zh);
    }
    match id {
        "qwen" => tr(
            zh,
            "直接提问，或输入「定位搜索框」预览当前窗口。",
            "Ask a question or type “Locate the search field” for a preview.",
        ),
        "vlx" => tr(
            zh,
            "描述任务目标，在当前窗口检查完成情况。仅预览。",
            "Describe a task to check its progress in the current window. Preview only.",
        ),
        "dexter" => tr(
            zh,
            "输入控件名称，预览窗口中的位置，不会点击。",
            "Name a control to preview its position without clicking.",
        ),
        _ if cfg!(all(target_os = "macos", feature = "local-speech")) => tr(
            zh,
            "安装后下次语音输入时自动加载。",
            "Loads automatically on next voice input after installation.",
        ),
        _ => tr(
            zh,
            "当前版本使用系统语音识别。",
            "This build uses system speech recognition.",
        ),
    }
}
fn bytes(n: u64) -> String {
    if n >= 1_000_000_000 {
        format!("{:.2} GB", n as f64 / 1e9)
    } else {
        format!("{:.1} MB", n as f64 / 1e6)
    }
}
impl Ui {
    pub(super) fn library(self, zh: bool, p: Palette) -> AnyElement {
        scroll()
            .flex_1()
            .child(
                view()
                    .px(px(28.))
                    .py(px(22.))
                    .gap(px(18.))
                    .child(dynamic(move || self.hero(zh)))
                    .child(dynamic(move || self.models(zh, p))),
            )
            .into_element()
    }
    fn hero(self, zh: bool) -> View {
        let conn = self.current.get();
        let mut base = view()
            .bg(rgb(0x0c3934))
            .overflow_hidden()
            .rounded(px(18.))
            .relative()
            .px(px(26.))
            .py(px(20.))
            .gap(px(9.))
            .child(waves());
        let Some(c) = conn else {
            return base.child(bold(
                if self.pending.get() == Some(Op::Refresh) {
                    tr(zh, "读取连接…", "Reading connection…")
                } else {
                    tr(zh, "无法读取连接", "Connection unavailable")
                },
                18.,
                0xffffff,
            ));
        };
        let local = c.kind == Kind::OnDevice;
        let name = match c.kind {
            Kind::Bamboo => "Bamboo",
            Kind::Acp => "ACP",
            Kind::Local => tr(zh, "仅本机指令", "Local commands"),
            Kind::Compatible => match c.transport {
                Transport::Auto => tr(zh, "HTTP · 自动", "HTTP · Auto"),
                Transport::Sse => tr(zh, "HTTP · SSE 流式", "HTTP · SSE stream"),
                Transport::Json => "HTTP · JSON",
            },
            Kind::OnDevice => model_info(&c.model, zh).0,
        };
        let (status, bg, fg) = match c.status {
            Status::Ready => (
                if local || c.kind == Kind::Local {
                    tr(zh, "本地已启用", "Local · Enabled")
                } else {
                    tr(zh, "已连接", "Connected")
                },
                0x175745,
                0x94efc9,
            ),
            Status::Unavailable => (tr(zh, "不可用", "Unavailable"), 0x674929, 0xffdcab),
            Status::Configured => (tr(zh, "已配置", "Configured"), 0x24534c, 0xd0eae0),
        };
        base = base
            .child(
                row()
                    .gap(px(12.))
                    .child(label(
                        tr(zh, "当前连接", "Current connection"),
                        13.,
                        0xc7e1d7,
                    ))
                    .child(chip(status, bg, fg)),
            )
            .child(bold(name, 29., 0xffffff));
        let info = view().gap(px(5.)).w(percentage(78.));
        let info = match c.kind {
            Kind::Bamboo | Kind::Compatible => {
                let chat = if c.model.is_empty() {
                    tr(zh, "等待服务就绪", "Waiting for the service")
                } else {
                    short_id(&c.model)
                };
                let vision =
                    c.vision_model
                        .as_deref()
                        .map(short_id)
                        .unwrap_or(tr(zh, "未启用", "Disabled"));
                info.child(route(tr(zh, "对话模型", "Chat model"), chat))
                    .child(route(tr(zh, "视觉模型", "Vision model"), vision))
            }
            Kind::OnDevice => info
                .child(route(tr(zh, "用途", "Mode"), model_info(&c.model, zh).1))
                .child(label(
                    if c.status == Status::Ready {
                        usage(&c.model, zh)
                    } else {
                        Error::LocalUnavailable.message(zh)
                    },
                    13.,
                    0xc7e1d7,
                )),
            Kind::Local => info.child(label(
                tr(
                    zh,
                    "支持明确的浏览器指令和控件点击。",
                    "Direct browser commands and named controls.",
                ),
                14.,
                0xe5f4ef,
            )),
            Kind::Acp => info.child(label(
                tr(
                    zh,
                    "使用已配置的本机 ACP 代理。",
                    "Uses the configured ACP agent.",
                ),
                14.,
                0xe5f4ef,
            )),
        };
        let draft = c.input();
        let test = matches!(c.kind, Kind::Bamboo | Kind::Compatible);
        let mut actions = row().mt(px(6.)).gap(px(10.)).child(
            button(
                tr(zh, "切换连接", "Change connection"),
                Tone::Light,
                move || self.edit(&c),
            )
            .disabled(move || self.pending.get().is_some()),
        );
        if test {
            actions = actions.child(
                button(
                    if self.pending.get() == Some(Op::Probe) {
                        tr(zh, "测试中…", "Testing…")
                    } else {
                        tr(zh, "测试连接", "Test connection")
                    },
                    Tone::Glass,
                    move || self.submit(Op::Probe, draft.clone()),
                )
                .disabled(move || self.pending.get().is_some()),
            );
        }
        base.child(info).child(actions)
    }
    fn models(self, zh: bool, p: Palette) -> View {
        let cat = match self.catalog.get() {
            Some(Ok(cat)) => cat,
            Some(Err(e)) => return view().child(label(e.message(zh), 14., p.danger)),
            None => {
                return view().child(label(
                    tr(zh, "正在读取本地模型…", "Reading local models…"),
                    14.,
                    p.muted,
                ))
            }
        };
        let installed = cat
            .models
            .iter()
            .filter(|m| m.status == "installed")
            .count();
        let filter = self.filter.get();
        let mut header = row()
            .gap(px(10.))
            .child(bold(tr(zh, "本地模型", "Local models"), 19., p.ink))
            .child(label(
                format!(
                    "{} {installed} / {}",
                    tr(zh, "已安装", "Installed"),
                    cat.models.len()
                ),
                13.,
                p.muted,
            ))
            .child(view().flex_1());
        for (index, title) in [
            tr(zh, "全部", "All"),
            tr(zh, "视觉", "Vision"),
            tr(zh, "语音", "Speech"),
        ]
        .into_iter()
        .enumerate()
        {
            header = header.child(button(
                title,
                if index == filter {
                    Tone::Soft
                } else {
                    Tone::Quiet
                },
                move || self.filter.set(index),
            ));
        }
        let mut rows = view()
            .rounded(px(14.))
            .overflow_hidden()
            .border_1()
            .border_color(rgb(p.line))
            .bg(rgb(p.card));
        let mut first = true;
        for m in &cat.models {
            if filter != 0 && (m.id == "whisper") != (filter == 2) {
                continue;
            }
            if !first {
                rows = rows.child(view().h(px(1.)).bg(rgb(p.line)));
            }
            first = false;
            rows = rows.child(self.model_row(zh, p, &cat, m));
        }
        let path = cat.root;
        let section = view().gap(px(12.)).child(header);
        #[cfg(target_os = "linux")]
        let section = section.child(label(linux_model_hint(zh), 13., p.muted));
        section.child(rows).child(
            row()
                .gap(px(12.))
                .child(bold(tr(zh, "存储位置", "Storage"), 12., p.muted))
                .child(
                    label(&path, 12., p.muted)
                        .flex_1()
                        .truncate()
                        .selectable(true),
                )
                .child(button(
                    tr(zh, "复制路径", "Copy path"),
                    Tone::Quiet,
                    move || {
                        let reply = set_clipboard(path.clone());
                        self.run(async move {
                            if matches!(reply.await, ClipboardWrite::Failed) {
                                self.notify(tr(zh, "无法写入剪贴板。", "Clipboard unavailable."))
                            } else {
                                self.notify(tr(zh, "已复制路径。", "Path copied."))
                            }
                        })
                    },
                )),
        )
    }
    fn model_row(self, zh: bool, p: Palette, cat: &Catalog, m: &Model) -> View {
        let (title, desc, bg, fg) = model_info(&m.id, zh);
        let id = m.id.clone();
        let details = self.detail.get() == id;
        let toggle = move || {
            self.detail
                .set(if details { String::new() } else { id.clone() })
        };
        let job = cat.job.as_ref().filter(|j| j.id == m.id);
        let busy = cat
            .job
            .as_ref()
            .is_some_and(|j| j.state == JobState::Running);
        let selected = self.current.with(|current| {
            current
                .as_ref()
                .is_some_and(|c| c.kind == Kind::OnDevice && c.model == m.id && m.selectable)
        });
        let installed = m.status == "installed";
        let auto = m.id == "whisper"
            && installed
            && cfg!(all(target_os = "macos", feature = "local-speech"));
        let mut status = match m.status.as_str() {
            "installed" => tr(zh, "已安装", "Installed"),
            "partial" => tr(zh, "已暂停", "Paused"),
            "incomplete" => tr(zh, "不完整", "Incomplete"),
            _ => tr(zh, "未安装", "Not installed"),
        }
        .to_string();
        let mut subtitle = if m.status == "partial" {
            format!("{} / {}", bytes(m.downloaded), bytes(m.bytes))
        } else {
            desc.to_string()
        };
        let mut failed = false;
        let (mut action, mut title_op) = match m.status.as_str() {
            "installed" | "incomplete" => (Action::Verify, tr(zh, "校验", "Verify")),
            "partial" => (Action::Download, tr(zh, "续传", "Resume")),
            _ => (Action::Download, tr(zh, "下载", "Download")),
        };
        if let Some(job) = job {
            match job.state {
                JobState::Running => {
                    let percent = (job.bytes.saturating_mul(100) / job.total.max(1)).min(99);
                    status = format!(
                        "{} {percent}%",
                        if job.action == Action::Verify {
                            tr(zh, "校验", "Check")
                        } else {
                            tr(zh, "下载", "Save")
                        }
                    );
                    subtitle = format!("{} / {}", bytes(job.bytes), bytes(job.total));
                    action = Action::Cancel;
                    title_op = tr(zh, "取消", "Cancel");
                }
                JobState::Failed(err) => {
                    failed = true;
                    status = tr(zh, "失败", "Failed").into();
                    subtitle = err.message(zh).into();
                }
                JobState::Cancelled => {
                    status = tr(zh, "已取消", "Cancelled").into();
                }
                JobState::Done if job.action == Action::Verify => {
                    status = tr(zh, "校验通过", "Verified").into()
                }
                _ => {}
            }
        }
        let id = m.id.clone();
        let mut line = row()
            .gap(px(15.))
            .px(px(18.))
            .py(px(13.))
            .child(
                row()
                    .w(px(43.))
                    .h(px(43.))
                    .justify_center()
                    .rounded(px(12.))
                    .bg(rgb(bg))
                    .child(model_icon(&m.id, fg)),
            )
            .child(
                view()
                    .gap(px(3.))
                    .flex_1()
                    .cursor_pointer()
                    .on_press(toggle.clone())
                    .accessible(true)
                    .role(AccessibilityRole::Button)
                    .label(title)
                    .focusable(true)
                    .child(bold(title, 15., p.ink).hover(move |s| s.text_color(rgb(p.accent))))
                    .child(label(
                        subtitle,
                        12.,
                        if failed { p.danger } else { p.muted },
                    )),
            )
            .child(label(bytes(m.bytes), 13., p.muted).w(px(73.)))
            .child(row().w(px(104.)).child(chip(
                status,
                if failed {
                    p.warn
                } else if installed {
                    p.faint
                } else {
                    p.bg
                },
                if failed {
                    p.danger
                } else if installed {
                    p.accent
                } else {
                    p.muted
                },
            )))
            .child(
                button(
                    title_op,
                    if action == Action::Download {
                        Tone::Primary
                    } else {
                        Tone::Quiet
                    },
                    move || self.job(&id, action),
                )
                .label(format!("{title_op} {title}"))
                .disabled(busy && action != Action::Cancel),
            );
        let mut end = row().w(px(86.)).justify_center();
        if selected || auto {
            end = end.child(bold(
                if selected {
                    tr(zh, "使用中", "In use")
                } else {
                    tr(zh, "自动使用", "Auto")
                },
                13.,
                p.accent,
            ));
        } else if m.selectable {
            let id = m.id.clone();
            end = end.child(
                button(tr(zh, "使用", "Use"), Tone::Soft, move || {
                    self.submit(
                        Op::Save,
                        Draft {
                            kind: Kind::OnDevice,
                            model: id.clone(),
                            ..Default::default()
                        },
                    )
                })
                .label(format!("{} {title}", tr(zh, "使用", "Use")))
                .disabled(move || self.pending.get().is_some() || self.current.get().is_none()),
            );
        } else {
            end = end.child(button(tr(zh, "详情", "Details"), Tone::Quiet, toggle));
        }
        line = line.child(end);
        let mut root = view().child(line);
        if let Some(job) = job.filter(|job| job.state == JobState::Running) {
            let done = (job.bytes as f32 / job.total.max(1) as f32).clamp(0., 1.);
            root = root.child(
                view().h(px(3.)).bg(rgb(p.faint)).child(
                    view()
                        .h(px(3.))
                        .w(percentage(100. * done))
                        .bg(rgb(p.accent)),
                ),
            );
        }
        if details {
            let mut info = view().px(px(24.)).pb(px(16.)).gap(px(6.)).child(bold(
                usage(&m.id, zh),
                13.,
                p.accent,
            ));
            if !cfg!(target_os = "linux") && m.id != "whisper" {
                info=info.child(label(tr(zh,"需 Apple 芯片 Mac 和 Nova 推理环境。首次从磁盘加载可能较慢。","Requires Apple silicon and the Nova inference runtime. First load can take a while."),13.,p.muted));
            }
            for value in [&m.repo, &m.revision, &m.path] {
                info = info.child(label(value, 12., p.muted).selectable(true));
            }
            root = root.child(info);
        }
        root
    }
}
fn route(title: &str, value: &str) -> View {
    row()
        .gap(px(12.))
        .child(label(title, 13., 0xb6d2c9).w(px(90.)))
        .child(bold(value, 13., 0xf1fdf7).truncate().flex_1())
}
