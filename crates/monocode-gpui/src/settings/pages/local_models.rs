//! Settings → Providers → Local models: OpenAI-compatible servers on this
//! computer or the tailnet, offered to Pi and omp.
use crate::{
    input::{self, Input},
    settings::{
        Section, SettingsView,
        widgets::{note, red, secondary_button},
    },
    theme::*,
};
use gpui::{AnyElement, Context, Role, SharedString, Task, Window, div, prelude::*, px, rgb};
use monocode_core::local_models::{self, Config};

const URL: &str = "local-model-url";
const KEY: &str = "local-model-key";

#[derive(Default)]
pub(in crate::settings) struct LocalModelsState {
    loaded: bool,
    config: Config,
    scanning: bool,
    adding: bool,
    busy: bool,
    error: Option<String>,
    task: Option<Task<()>>,
}

impl SettingsView {
    fn local_agent_installed(&self) -> bool {
        self.discovery
            .binaries
            .iter()
            .any(|(kind, path)| kind.is_pi() && path.is_some())
    }

    fn local_agent_notice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.discovery.binaries.is_empty() {
            return None;
        }
        if self.local_agent_installed() {
            let hidden = self.prefs.hidden_for(&self.provider_scope);
            if self.discovery.binaries.iter().any(|(kind, path)| {
                kind.is_pi() && path.is_some() && !hidden.iter().any(|id| id == kind.id())
            }) {
                return None;
            }
            return Some(note(
                "Local models need a visible agent. In Agent CLIs, add Pi or omp and turn on Show in picker.",
            ));
        }
        let guides = [
            ("pi-setup", "Pi setup", "https://pi.dev/"),
            ("omp-setup", "omp setup", "https://omp.sh/"),
        ];
        let actions = div()
            .flex()
            .flex_wrap()
            .gap_2()
            .children(guides.map(|(id, label, url)| {
                secondary_button(id, label, false, false)
                    .child(label)
                    .child(icon("external-link", 13.))
                    .on_click(move |_, _, cx| cx.open_url(url))
            }))
            .child(self.refresh_button("local-agent-refresh", "Check again", cx));
        Some(
            div()
                .id("local-agent-setup")
                .debug_selector(|| "local-agent-setup".into())
                .px_4()
                .py_3()
                .border_t_1()
                .border_color(content(0.05))
                .flex()
                .flex_col()
                .gap_2()
                .text_size(px(13.))
                .child("Install Pi or omp to use local models")
                .child(div().text_size(px(12.)).text_color(content(0.65))
                    .child("You can still scan and enable servers. Follow either setup guide, then return here to check for the agent."))
                .child(actions)
                .into_any_element(),
        )
    }

    fn local_models_load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.local_models.loaded {
            return;
        }
        self.local_models.loaded = true;
        self._subscriptions
            .push(cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active()
                    && this.section == Section::Providers
                    && !this.discovery_loading
                    && !this.local_agent_installed()
                {
                    this.refresh(cx);
                }
            }));
        self.local_models.config = local_models::load();
        for (key, placeholder, secret) in [
            (URL, "http://gpu-box:11434 or host:port", false),
            (KEY, "Optional", true),
        ] {
            let input = cx.new(|cx| {
                let mut input = Input::field(key, placeholder, content(0.35), cx);
                input.set_font_size(13.);
                input.set_secret(secret);
                input
            });
            self._subscriptions
                .push(cx.subscribe(&input, |_, _, _: &input::Changed, cx| cx.notify()));
            self._subscriptions
                .push(cx.subscribe(&input, |this, _, _: &input::Submitted, cx| {
                    this.add_local_model(cx)
                }));
            self.fields.insert(key, input);
        }
        self.scan_local_models(cx);
    }

    fn save_local_models(&mut self, cx: &mut Context<Self>) {
        self.local_models.error = local_models::save(&self.local_models.config).err();
        if self.local_models.error.is_none() {
            self.provider_catalogs.retain(|kind, _| !kind.is_pi());
        }
        cx.notify();
    }

    fn scan_local_models(&mut self, cx: &mut Context<Self>) {
        if self.local_models.scanning {
            return;
        }
        self.local_models.scanning = true;
        let tailnet = self.local_models.config.tailnet;
        let work = cx
            .background_executor()
            .spawn(async move { local_models::discover(tailnet) });
        self.local_models.task = Some(cx.spawn(async move |this, cx| {
            let found = work.await;
            let _ = this.update(cx, |this, cx| {
                this.local_models.scanning = false;
                let before = this.local_models.config.clone();
                local_models::merge(&mut this.local_models.config, found);
                if this.local_models.config != before {
                    this.save_local_models(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn add_local_model(&mut self, cx: &mut Context<Self>) {
        if self.local_models.busy {
            return;
        }
        let value = |this: &Self, key| {
            this.fields
                .get(key)
                .map(|input| input.read(cx).content.to_string())
                .unwrap_or_default()
        };
        let url = value(self, URL);
        let key = Some(value(self, KEY));
        let mut config = self.local_models.config.clone();
        self.local_models.busy = true;
        self.local_models.error = None;
        let work = cx.background_executor().spawn(async move {
            local_models::add_manual(&mut config, &url, key).map(|()| config)
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.local_models.busy = false;
                match result {
                    Ok(config) => {
                        // Only the new server comes back: switches flipped
                        // while the address was being checked are kept.
                        let added = config.endpoints.last().cloned();
                        this.local_models.config.endpoints.extend(added);
                        this.local_models.adding = false;
                        for key in [URL, KEY] {
                            if let Some(input) = this.fields.get(key) {
                                input.update(cx, |input, cx| input.set_text(String::new(), cx));
                            }
                        }
                        this.save_local_models(cx);
                    }
                    Err(error) => this.local_models.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn local_model_field(&self, key: &'static str, label: &'static str) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .min_w(px(180.))
            .flex_1()
            .text_size(px(12.))
            .text_color(content(0.65))
            .child(label)
            .child(
                div()
                    .h(px(36.))
                    .min_w_0()
                    .rounded_lg()
                    .border_1()
                    .border_color(content(0.15))
                    .bg(content(0.03))
                    .px_3()
                    .flex()
                    .items_center()
                    .child(self.fields[key].clone()),
            )
            .into_any_element()
    }

    pub(super) fn local_models_group(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.local_models_load(window, cx);
        let state = &self.local_models;
        let scanning = state.scanning;
        let action = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                secondary_button("scan-local-models", "Scan for servers", false, scanning)
                    .child(icon("refresh-cw", 14.))
                    .child(if scanning { "Scanning…" } else { "Scan" })
                    .when(!scanning, |d| {
                        d.on_click(cx.listener(|this, _, _, cx| this.scan_local_models(cx)))
                    }),
            )
            .child(
                secondary_button("add-local-model", "Add server", false, false)
                    .child(icon("plus", 14.))
                    .child("Add server")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.local_models.adding = !this.local_models.adding;
                        cx.notify();
                    })),
            )
            .into_any_element();

        let mut rows = vec![self.row(
            Some("local-models-tailnet"),
            true,
            "Search my tailnet",
            Some("Check other computers on your tailnet.".into()),
            vec![self.toggle(
                "local-models-tailnet",
                "Search my tailnet",
                state.config.tailnet,
                false,
                cx,
                |this, on, cx| {
                    this.local_models.config.tailnet = on;
                    this.save_local_models(cx);
                    if on {
                        this.scan_local_models(cx);
                    }
                },
            )],
        )];

        rows.extend(self.local_agent_notice(cx));
        if state.adding {
            let busy = state.busy;
            rows.push(
                div()
                    .px_4()
                    .py(px(14.))
                    .border_t_1()
                    .border_color(content(0.05))
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .gap_3()
                    .child(self.local_model_field(URL, "Server address"))
                    .child(self.local_model_field(KEY, "API key"))
                    .child(
                        secondary_button("save-local-model", "Check and add server", false, busy)
                            .child(if busy { "Checking…" } else { "Add" })
                            .when(!busy, |d| {
                                d.on_click(cx.listener(|this, _, _, cx| this.add_local_model(cx)))
                            }),
                    )
                    .into_any_element(),
            );
        }

        if let Some(error) = &state.error {
            rows.push(
                div()
                    .id("local-models-error")
                    .role(Role::Alert)
                    .px_4()
                    .py_2()
                    .text_size(px(12.))
                    .text_color(red(1.))
                    .child(error.clone())
                    .into_any_element(),
            );
        }

        let endpoints = state.config.endpoints.clone();
        if endpoints.is_empty() {
            rows.push(note(if scanning {
                "Looking for model servers…"
            } else {
                "No servers found."
            }));
        }
        let mut ids = local_models::enabled_provider_ids(&state.config);
        for (ix, endpoint) in endpoints.into_iter().enumerate() {
            let target = endpoint
                .enabled
                .then(|| ids.next())
                .flatten()
                .map(crate::model_labels::Target::Server);
            let alias = target.as_ref().and_then(|t| t.get(&self.prefs.aliases));
            let on = endpoint.enabled;
            let count = match endpoint.models.len() {
                1 => "1 model discovered.".to_owned(),
                n => format!("{n} models discovered."),
            };
            rows.push(
                div()
                    .id(SharedString::from(format!("local-model-{ix}")))
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py(px(14.))
                    .border_t_1()
                    .border_color(content(0.05))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .truncate()
                                    .child(alias.unwrap_or(&endpoint.label).to_owned()),
                            )
                            .child(
                                div()
                                    .mt_1()
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(content(0.45))
                                    .child(if alias.is_some() {
                                        format!("{} · {count}", endpoint.label)
                                    } else {
                                        count
                                    }),
                            ),
                    )
                    .children(target.clone().map(|t| self.alias_button(t, cx)))
                    .child(
                        secondary_button(
                            SharedString::from(format!("local-model-remove-{ix}")),
                            format!("Remove {}", endpoint.label),
                            false,
                            false,
                        )
                        .child("Remove")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if ix < this.local_models.config.endpoints.len() {
                                this.local_models.config.endpoints.remove(ix);
                                this.save_local_models(cx);
                            }
                        })),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("local-model-toggle-{ix}")))
                            .role(Role::Switch)
                            .aria_label(format!("Enable {} for local models", endpoint.label))
                            .aria_toggled(if on {
                                gpui::Toggled::True
                            } else {
                                gpui::Toggled::False
                            })
                            .relative()
                            .h(px(20.))
                            .w(px(36.))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(if on { accent_color() } else { content(0.2) })
                            .cursor_pointer()
                            .child(
                                div()
                                    .absolute()
                                    .top(px(2.))
                                    .left(px(if on { 18. } else { 2. }))
                                    .size(px(16.))
                                    .rounded_full()
                                    .bg(rgb(0xffffff)),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(endpoint) =
                                    this.local_models.config.endpoints.get_mut(ix)
                                {
                                    endpoint.enabled = !endpoint.enabled;
                                    this.save_local_models(cx);
                                }
                            })),
                    )
                    .into_any_element(),
            );
            if let Some(editor) = self
                .alias_editor
                .as_ref()
                .filter(|e| Some(&e.target) == target.as_ref())
            {
                rows.push(editor.render(cx));
            }
        }

        self.group(
            Some("local-models"),
            false,
            "Local models",
            Some(
                "Enable an OpenAI-compatible server, then choose Local in the model picker.".into(),
            ),
            Some(action),
            rows,
        )
    }
}
