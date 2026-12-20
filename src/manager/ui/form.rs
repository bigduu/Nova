use super::*;
#[derive(Clone, Copy)]
pub(super) struct Form {
    pub list: Signal<Vec<String>>,
    pub offset: Signal<usize>,
    draft: Stored<Draft>,
    kind: Signal<Kind>,
    url: Signal<String>,
    model: Signal<String>,
    key: Signal<String>,
    endpoint: Signal<bool>,
    transport: Signal<Transport>,
    vision: Signal<bool>,
}
impl Form {
    pub fn new() -> Self {
        Self {
            list: signal(vec![]),
            offset: signal(0),
            draft: stored(Draft::default()),
            kind: signal(Kind::Bamboo),
            url: signal(String::new()),
            model: signal(String::new()),
            key: signal(String::new()),
            endpoint: signal(false),
            transport: signal(Transport::Auto),
            vision: signal(false),
        }
    }
    pub fn reset(self, draft: Draft) {
        self.kind.set(draft.kind);
        self.url.set(draft.base_url.clone());
        self.model.set(draft.model.clone());
        self.key.set(String::new());
        self.endpoint.set(draft.endpoint);
        self.transport.set(draft.transport);
        self.vision.set(draft.vision);
        self.list.set(vec![]);
        self.draft.replace(draft);
    }
}

use library::{model_info, usage};
use nsh_core::element::input;

impl Form {
    fn auth(self) -> Auth {
        let url = self.url.get();
        let endpoint = self.endpoint.get();
        self.draft.with(|orig| {
            if orig.kind == Kind::Compatible
                && orig.endpoint == endpoint
                && (if endpoint {
                    orig.base_url == url.trim()
                } else {
                    orig.base_url.trim_end_matches('/') == url.trim().trim_end_matches('/')
                })
            {
                orig.auth
            } else {
                Auth::None
            }
        })
    }
    fn read(self) -> Draft {
        Draft {
            kind: self.kind.get_untracked(),
            base_url: self.url.get_untracked(),
            model: self.model.get_untracked(),
            key: self.key.get_untracked(),
            endpoint: self.endpoint.get_untracked(),
            transport: self.transport.get_untracked(),
            vision: self.vision.get_untracked(),
            auth: self.auth(),
        }
    }
    fn address(self, url: &str) {
        self.url.set(url.into());
        self.key.set(String::new());
        self.model.set(String::new());
        self.vision.set(false);
        self.list.set(vec![]);
    }
}
fn source(kind: Kind, zh: bool) -> &'static str {
    match kind {
        Kind::Bamboo => "Bamboo",
        Kind::OnDevice => tr(zh, "本地模型", "Local model"),
        Kind::Compatible => tr(zh, "HTTP 兼容接口", "HTTP API"),
        Kind::Local => tr(zh, "仅本机指令", "Commands only"),
        Kind::Acp => "ACP",
    }
}

impl Ui {
    fn choice(self, s: &str, selected: bool, f: impl Fn() + 'static) -> View {
        button(
            s,
            if selected { Tone::Soft } else { Tone::Quiet },
            move || {
                self.note.set(None);
                f()
            },
        )
        .disabled(move || self.pending.get().is_some())
    }
    fn field(
        self,
        name: &'static str,
        value: Signal<String>,
        hint: &'static str,
        secret: bool,
        limit: u32,
        on_change: impl Fn(&str) + 'static,
    ) -> Input {
        let p = Palette::get();
        input()
            .value(value)
            .placeholder(hint)
            .masked(secret)
            .max_length(limit)
            .auto_correct(false)
            .label(name)
            .text_size(px(14.))
            .text_color(rgb(p.ink))
            .h(px(38.))
            .px(px(11.))
            .bg(rgb(p.bg))
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(p.line))
            .readonly(move || self.pending.get().is_some())
            .on_change(move |s: &str| {
                self.note.set(None);
                on_change(s)
            })
    }
    pub(super) fn editor(self, zh: bool, p: Palette) -> AnyElement {
        let f = self.form;
        let current = self.current.get_untracked().unwrap_or_default();
        let navigation = dynamic(move || {
            let active = f.kind.get();
            let mut column = view()
                .w(px(183.))
                .gap(px(6.))
                .child(bold(tr(zh, "连接方式", "Connection"), 17., p.ink).mb(px(9.)));
            for kind in [
                Kind::Bamboo,
                Kind::OnDevice,
                Kind::Compatible,
                Kind::Local,
                Kind::Acp,
            ] {
                if (kind == Kind::Acp && !current.acp_available)
                    || (kind == Kind::OnDevice && cfg!(target_os = "linux"))
                {
                    continue;
                }
                let draft = if current.kind == kind {
                    current.input()
                } else {
                    Draft {
                        kind,
                        ..Default::default()
                    }
                };
                column = column.child(
                    self.choice(source(kind, zh), active == kind, move || {
                        if active != kind {
                            f.reset(draft.clone())
                        }
                    })
                    .justify_start()
                    .h(px(40.)),
                );
            }
            column
        });
        let body = dynamic(move || {
            let kind = f.kind.get();
            let mut body = view().gap(px(14.)).p(px(22.)).child(bold(
                if kind == Kind::Compatible {
                    "HTTP · OpenAI Chat Completions"
                } else {
                    source(kind, zh)
                },
                19.,
                p.ink,
            ));
            match kind {
                Kind::Local | Kind::Acp => {
                    body=body.child(label(if kind==Kind::Local{
                        tr(zh,"只执行明确的浏览器指令和控件点击，关闭模型问答。","Run direct browser commands and click named controls. Model chat will be off.")
                    }else{
                        tr(zh,"使用已在配置文件中设置的 ACP 代理。","Use the existing ACP agent in your config file.")
                    },14.,p.muted));
                }
                Kind::Bamboo => {
                    body=body.child(label(tr(zh,"留空跟随 Bamboo 的默认对话模型。视觉模型由 Bamboo 单独管理。","Leave the ID blank to follow Bamboo’s default. Bamboo manages vision separately."),14.,p.muted))
                        .child(self.model_picker(zh,p,true))
                        .child(self.choice(tr(zh,"跟随默认模型","Use default"),false,move||{
                            f.model.set(String::new());f.list.set(vec![]);
                        }));
                }
                Kind::OnDevice => body = body.child(self.local_options(zh, p)),
                Kind::Compatible => body = body.child(self.http(zh, p)),
            }
            scroll().flex_1().child(body)
        });
        let footer = dynamic(move || {
            let kind = f.kind.get();
            let pending = self.pending.get();
            let mut bar = row()
                .gap(px(12.))
                .p(px(16.))
                .border_t_1()
                .border_color(rgb(p.line))
                .child(
                    button(tr(zh, "返回", "Back"), Tone::Quiet, move || self.back())
                        .disabled(pending.is_some()),
                );
            if matches!(kind, Kind::Bamboo | Kind::Compatible) {
                bar = bar.child(
                    button(
                        if pending == Some(Op::Test) {
                            tr(zh, "测试中…", "Testing…")
                        } else {
                            tr(zh, "测试连接", "Test connection")
                        },
                        Tone::Soft,
                        move || self.submit(Op::Test, f.read()),
                    )
                    .disabled(pending.is_some()),
                );
            }
            bar.child(view().flex_1()).child(
                button(
                    if pending == Some(Op::Save) {
                        tr(zh, "保存中…", "Saving…")
                    } else {
                        tr(zh, "保存并使用", "Save and use")
                    },
                    Tone::Primary,
                    move || self.submit(Op::Save, f.read()),
                )
                .disabled(move || {
                    self.pending.get().is_some()
                        || (kind == Kind::OnDevice
                            && (cfg!(target_os = "linux") || f.model.get().is_empty()))
                }),
            )
        });
        view()
            .flex_1()
            .flex_row()
            .p(px(24.))
            .gap(px(20.))
            .child(navigation)
            .child(
                view()
                    .flex_1()
                    .rounded(px(15.))
                    .overflow_hidden()
                    .border_1()
                    .border_color(rgb(p.line))
                    .bg(rgb(p.card))
                    .child(body)
                    .child(footer),
            )
            .into_element()
    }

    fn local_options(self, zh: bool, p: Palette) -> AnyElement {
        dynamic(move || {
            let mut choices = view().gap(px(9.));
            let model = self.form.model.get();
            let cat = self.catalog.get();
            let Some(Ok(cat)) = cat else {
                return choices.child(label(
                    match cat {
                        Some(Err(e)) => e.message(zh),
                        _ => tr(zh, "读取本地模型…", "Reading models…"),
                    },
                    14.,
                    p.muted,
                ));
            };
            let mut count = 0;
            for item in cat.models.iter().filter(|m| m.selectable) {
                count += 1;
                let name = model_info(&item.id, zh).0;
                let id = item.id.clone();
                choices = choices
                    .child(
                        self.choice(name, id == model, move || self.form.model.set(id.clone()))
                            .justify_start()
                            .h(px(40.)),
                    )
                    .child(label(usage(&item.id, zh), 13., p.muted).mb(px(6.)));
            }
            choices.child(label(if count==0{
                tr(zh,"本地推理需要 Apple 芯片 Mac、Nova 推理环境及已安装的模型。也可通过 HTTP 连接本机服务。","On-device inference requires Apple silicon, the Nova runtime and an installed model. You can also use a local HTTP server.")
            }else{
                tr(zh,"选中后在本机加载，不连接 Bamboo。Whisper 单独用于语音输入。","Runs locally without Bamboo. Whisper is separate and handles voice input.")
            },13.,p.muted))
        })
    }
    fn http(self, zh: bool, p: Palette) -> View {
        let f = self.form;
        let url = tr(zh, "接口地址", "API URL");
        let key = tr(zh, "API 密钥", "API key");
        let response = dynamic(move || {
            let mut group = row()
                .gap(px(6.))
                .child(bold(tr(zh, "响应方式", "Response"), 13., p.ink).w(px(85.)));
            for (transport, name) in [
                (Transport::Auto, tr(zh, "自动", "Auto")),
                (Transport::Sse, tr(zh, "SSE 流式", "SSE stream")),
                (Transport::Json, "JSON"),
            ] {
                group = group.child(self.choice(name, f.transport.get() == transport, move || {
                    f.transport.set(transport)
                }));
            }
            group
        });
        let mode = dynamic(move || {
            let mut group = row()
                .gap(px(6.))
                .child(bold(tr(zh, "地址类型", "Address"), 13., p.ink).w(px(85.)));
            for (endpoint, name) in [
                (false, tr(zh, "基础地址", "Base URL")),
                (true, tr(zh, "完整 POST 地址", "Full POST URL")),
            ] {
                group = group.child(self.choice(name, f.endpoint.get() == endpoint, move || {
                    if f.endpoint.get_untracked() != endpoint {
                        f.endpoint.set(endpoint);
                        f.address(&f.url.get_untracked());
                    }
                }));
            }
            group
        });
        let address = dynamic(move || {
            let endpoint = f.endpoint.get();
            let mut fields = view().gap(px(6.)).child(self.field(
                url,
                f.url,
                if endpoint {
                    "https://api.example.com/v1/chat/completions"
                } else {
                    "https://api.example.com/v1"
                },
                false,
                2048,
                move |s| f.address(s),
            ));
            if endpoint {
                fields = fields.child(label(
                    tr(
                        zh,
                        "直接 POST 到此地址。远程服务须使用 HTTPS。",
                        "POST directly to this URL. Remote hosts require HTTPS.",
                    ),
                    12.,
                    p.muted,
                ));
            } else {
                let mut presets = row().gap(px(5.));
                for (name, url) in [
                    ("Bamboo", "http://127.0.0.1:9562/openai/v1"),
                    ("Ollama", "http://127.0.0.1:11434/v1"),
                    ("LM Studio", "http://127.0.0.1:1234/v1"),
                ] {
                    presets = presets.child(self.choice(name, false, move || f.address(url)));
                }
                fields = fields
                    .child(label(
                        tr(
                            zh,
                            "自动追加 /chat/completions，远程服务须使用 HTTPS。",
                            "Adds /chat/completions. Remote hosts require HTTPS.",
                        ),
                        12.,
                        p.muted,
                    ))
                    .child(presets);
            }
            fields
        });
        let auth = dynamic(move || {
            label(
                if f.auth() == Auth::None && cfg!(target_os = "linux") {
                    tr(
                        zh,
                        "密钥可选。保存密钥需要 secret-tool 和已解锁的系统密钥环。",
                        "Optional. Saving keys requires secret-tool and an unlocked keyring.",
                    )
                } else if f.auth() == Auth::None {
                    tr(
                        zh,
                        "密钥可选。新密钥只存入系统凭据库。",
                        "Optional. New keys are saved in the OS credential store.",
                    )
                } else {
                    tr(
                        zh,
                        "留空沿用现有密钥。切换地址会清空输入。",
                        "Leave blank to reuse the key. Changing the URL clears your input.",
                    )
                },
                12.,
                p.muted,
            )
        });
        let vision = dynamic(move || {
            let enabled = f.vision.get();
            self.choice(
                if enabled {
                    tr(zh, "✓ 允许发送窗口图像", "✓ Allow window images")
                } else {
                    tr(zh, "○ 允许发送窗口图像", "○ Allow window images")
                },
                enabled,
                move || f.vision.set(!enabled),
            )
        });
        view()
            .gap(px(10.))
            .child(response)
            .child(mode)
            .child(address)
            .child(self.field(key, f.key, key, true, 8192, move |s| {
                f.key.set(s.into());
                f.list.set(vec![]);
            }))
            .child(auth)
            .child(self.model_picker(zh, p, false))
            .child(row().gap(px(10.)).child(vision).child(label(
                tr(zh, "测试仅发送文字。", "Tests send text only."),
                12.,
                p.muted,
            )))
    }
    fn model_picker(self, zh: bool, p: Palette, bamboo: bool) -> View {
        let f = self.form;
        let name = tr(zh, "模型 ID", "Model ID");
        let mut field = row().gap(px(8.)).child(
            self.field(
                name,
                f.model,
                if bamboo {
                    tr(zh, "跟随 Bamboo 默认模型", "Follow Bamboo default")
                } else {
                    name
                },
                false,
                512,
                move |s| f.model.set(s.into()),
            )
            .flex_1(),
        );
        field = field.child(dynamic(move || {
            (!f.endpoint.get() || bamboo).then(|| {
                button(
                    if self.pending.get() == Some(Op::List) {
                        tr(zh, "读取中…", "Loading…")
                    } else {
                        tr(zh, "获取列表", "Fetch models")
                    },
                    Tone::Soft,
                    move || self.submit(Op::List, f.read()),
                )
                .disabled(move || self.pending.get().is_some())
            })
        }));
        view().gap(px(6.)).child(field).child(dynamic(move || {
            const PAGE_SIZE: usize = 12;
            let start = f.offset.get();
            let (total, ids) = f.list.with(|items| {
                let page = items
                    .iter()
                    .skip(start)
                    .take(PAGE_SIZE)
                    .cloned()
                    .collect::<Vec<_>>();
                (items.len(), page)
            });
            if ids.is_empty() {
                return None;
            }
            let current = f.model.get();
            let mut choices = view().gap(px(3.)).child(
                row()
                    .justify_between()
                    .child(label(
                        format!(
                            "{}–{} / {} {}",
                            start + 1,
                            start + ids.len(),
                            total,
                            tr(zh, "个模型", "models")
                        ),
                        12.,
                        p.muted,
                    ))
                    .child(self.choice(tr(zh, "收起", "Hide"), false, move || f.list.set(vec![]))),
            );
            if total > PAGE_SIZE {
                choices = choices.child(
                    row()
                        .gap(px(8.))
                        .child(
                            self.choice(tr(zh, "上一页", "Previous"), false, move || {
                                f.offset.set(start.saturating_sub(PAGE_SIZE))
                            })
                            .disabled(start == 0),
                        )
                        .child(
                            self.choice(tr(zh, "下一页", "Next"), false, move || {
                                f.offset.set(start + PAGE_SIZE)
                            })
                            .disabled(start + PAGE_SIZE >= total),
                        ),
                );
            }
            for id in ids {
                let selected = current == id;
                let shown = if bamboo && short_id(&id) != id {
                    format!("{} · {}", short_id(&id), &id[..8])
                } else {
                    id.clone()
                };
                choices = choices.child(
                    row()
                        .gap(px(10.))
                        .child(label(shown, 13., p.ink).flex_1())
                        .child(self.choice(
                            if selected {
                                tr(zh, "已选", "Selected")
                            } else {
                                tr(zh, "选择", "Choose")
                            },
                            selected,
                            move || {
                                f.model.set(id.clone());
                                f.list.set(vec![]);
                            },
                        )),
                );
            }
            Some(choices)
        }))
    }
}
