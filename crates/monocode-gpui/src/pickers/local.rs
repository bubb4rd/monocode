//! Local is a view over an installed agent's catalog, never a provider ID.
use super::*;
use monocode_core::local_models;

#[derive(Default)]
pub(super) struct LocalPicker {
    // None until discovery finishes or when no server is configured. Never keep keys here.
    pub servers: Option<Vec<String>>,
    pub preferred: Option<Kind>,
}

impl LocalPicker {
    pub fn servers(config: &local_models::Config) -> Option<Vec<String>> {
        (!config.endpoints.is_empty()).then(|| local_models::enabled_provider_ids(config).collect())
    }
}

impl ModelList {
    pub(super) fn local_tab(&self) -> Option<ModelTab> {
        (self.remote_project.is_none() && self.local.servers.is_some()).then_some(ModelTab::Local)
    }

    fn local_agents(&self) -> impl Iterator<Item = Kind> + '_ {
        [Kind::Omp, Kind::Pi]
            .into_iter()
            .filter(|kind| self.enabled(*kind) && !self.hidden.iter().any(|id| id == kind.id()))
    }

    fn local_runner(&self) -> Option<Kind> {
        if self.remote_project.is_some() || self.local.servers.as_ref()?.is_empty() {
            return None;
        }
        self.local
            .preferred
            .filter(|kind| self.local_agents().any(|k| k == *kind))
            .or_else(|| self.local_agents().find(|kind| *kind == self.provider))
            .or_else(|| self.local_agents().next())
    }

    pub(super) fn tab_runner(&self) -> Option<Kind> {
        match self.tab {
            ModelTab::Local => self.local_runner(),
            ModelTab::Harness(kind) => Some(kind),
            ModelTab::Favorites => None,
        }
    }

    pub(super) fn load_selected_catalog(&mut self, cx: &mut Context<Self>) {
        if let Some(kind) = self.tab_runner()
            && !self.catalogs.iter().any(|(k, _)| *k == kind)
            && !self.errors.iter().any(|(k, _)| *k == kind)
            && !self.missing.contains(&kind)
        {
            self.discover(kind, cx);
        }
    }

    pub(super) fn local_entries(&self, query: &str) -> Vec<ModelEntry> {
        let Some(kind) = self.local_runner() else {
            return Vec::new();
        };
        let Some((_, models)) = self.catalogs.iter().find(|(k, _)| *k == kind) else {
            return Vec::new();
        };
        let mut rows = Vec::new();
        for server in self.local.servers.iter().flatten() {
            for model in models {
                let Some((provider, name)) = model.id.split_once('/') else {
                    continue;
                };
                if provider != server || name.to_ascii_lowercase().contains("embed") {
                    continue;
                }
                let row = ModelEntry {
                    kind,
                    id: Some(model.id.clone()),
                    name: model_display_name(kind, &model.id, &model.name),
                    enabled: true,
                };
                if row.matches(query) {
                    rows.push(row);
                }
            }
        }
        rows
    }

    pub(super) fn local_empty(&self, query: bool) -> Option<&'static str> {
        let Some(servers) = &self.local.servers else {
            return Some("Checking local servers…");
        };
        if servers.is_empty() {
            return Some("Enable a server in Settings → Providers → Local models.");
        }
        let Some(kind) = self.local_runner() else {
            return Some(
                if [Kind::Omp, Kind::Pi]
                    .iter()
                    .all(|k| self.missing.contains(k))
                {
                    "Install Pi or omp to use these servers. See Settings → Providers → Local models."
                } else if !self.switch_allowed && !self.provider.is_pi() {
                    "Wait for the current turn to finish before switching agents."
                } else {
                    "Show Pi or omp in the picker under Settings → Providers → Agent CLIs."
                },
            );
        };
        if self.loading.contains(&kind) || self.errors.iter().any(|(k, _)| *k == kind) {
            return None;
        }
        Some(if query {
            "No matching models"
        } else {
            "No local chat models found. Check your servers in Settings → Providers."
        })
    }

    fn choose_runner(&mut self, kind: Kind, cx: &mut Context<Self>) {
        if !self.local_agents().any(|k| k == kind) {
            return;
        }
        self.local.preferred = Some(kind);
        if cx.has_global::<crate::settings::Preferences>() {
            cx.update_global::<crate::settings::Preferences, _>(|prefs, _| {
                prefs.local_model_runner = Some(kind.id().into());
            });
        }
        self.load_selected_catalog(cx);
        self.highlighted = self.current_index(cx);
        cx.notify();
    }

    pub(super) fn local_controls(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.tab != ModelTab::Local {
            return None;
        }
        let runner = self.local_runner();
        Some(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap_1()
                .px_3()
                .h(px(34.))
                .border_b_1()
                .border_color(content(0.07))
                .text_size(px(12.))
                .text_color(content(0.65))
                .child("Local")
                .when_some(runner, |d, selected| {
                    d.child(div().ml_auto().mr_1().child("Run with")).children(
                        self.local_agents().map(|kind| {
                            div()
                                .id(SharedString::from(format!("local-agent-{}", kind.id())))
                                .debug_selector(move || format!("local-agent-{}", kind.id()))
                                .role(Role::Button)
                                .aria_label(format!("Run with {}", kind.label()))
                                .aria_selected(selected == kind)
                                .cursor_pointer()
                                .px_2()
                                .py_1()
                                .rounded_md()
                                .child(kind.label())
                                .when(selected == kind, |d| {
                                    d.bg(content(0.1)).text_color(content(1.))
                                })
                                .hover(|s| s.bg(content(0.08)))
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.choose_runner(kind, cx)),
                                )
                        }),
                    )
                })
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn local_tab_routes_through_the_selected_installed_agent(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(crate::settings::Preferences::default()));
        let id = "local-workstation/qwen3:14b";
        let (window, picks, _events) = super::super::model_label_tests::rendered_picker(
            cx,
            Kind::Pi,
            "/project",
            &[
                id,
                "local-workstation/nomic-embed:latest",
                "local-disabled/qwen3:14b",
                "cloud/gpt-6",
            ],
        );
        window
            .update(cx, |list, window, cx| {
                list.local.servers = Some(vec!["local-workstation".into()]);
                list.catalogs.push((Kind::Omp, list.catalogs[0].1.clone()));
                list.select_tab(ModelTab::Local, window, cx);
                list.missing = vec![Kind::Pi, Kind::Omp];
                assert!(list.entries(cx).is_empty());
                assert!(list.local_empty(false).unwrap().contains("Install"));
                list.pick(0, cx);
                list.missing = vec![Kind::Omp];
                let rows = list.entries(cx);
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].kind, Kind::Pi);
                assert_eq!(rows[0].id.as_deref(), Some(id));
                list.missing = vec![Kind::Pi];
                assert_eq!(list.entries(cx)[0].kind, Kind::Omp);
                list.missing.clear();
                list.choose_runner(Kind::Omp, cx);
                assert_eq!(
                    cx.global::<crate::settings::Preferences>()
                        .local_model_runner
                        .as_deref(),
                    Some("omp")
                );
                assert_eq!(list.entries(cx)[0].kind, Kind::Omp);
                list.switch_allowed = false;
                assert_eq!(list.entries(cx)[0].kind, Kind::Pi);
                list.switch_allowed = true;
                list.hidden = vec!["omp".into()];
                assert_eq!(list.entries(cx)[0].kind, Kind::Pi);
                list.hidden.clear();
                list.pick(0, cx);
            })
            .unwrap();
        assert_eq!(*picks.borrow(), vec![("omp", Some(id.into()))]);
    }

    #[gpui::test]
    fn both_pickers_show_local_agents_and_route_keyboard_selection(cx: &mut TestAppContext) {
        cx.update(input::bind);
        for quick in [false, true] {
            cx.update(|cx| cx.set_global(crate::settings::Preferences::default()));
            let id = "local-office/qwen:latest";
            let (window, picks, _events) =
                super::super::model_label_tests::rendered_picker(cx, Kind::Pi, "/project", &[id]);
            window
                .update(cx, |list, _, cx| {
                    list.quick = quick;
                    list.local.servers = Some(vec!["local-office".into()]);
                    list.catalogs.push((Kind::Omp, list.catalogs[0].1.clone()));
                    cx.notify();
                })
                .unwrap();
            let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
            visual.refresh().unwrap();
            for selector in ["local-model-tab", "local-agent-omp"] {
                let bounds = visual.debug_bounds(selector).unwrap();
                visual.simulate_click(bounds.center(), Default::default());
                visual.run_until_parked();
            }
            assert!(picks.borrow().is_empty());
            visual.simulate_keystrokes("enter");
            visual.run_until_parked();
            assert_eq!(*picks.borrow(), vec![("omp", Some(id.into()))]);
        }
    }

    #[gpui::test]
    fn local_tab_respects_disabled_servers_and_remote_projects(cx: &mut TestAppContext) {
        let mut config = local_models::Config::default();
        assert_eq!(LocalPicker::servers(&config), None);
        config.endpoints.push(local_models::Endpoint {
            base_url: "https://workstation.invalid/v1".into(),
            label: "Workstation".into(),
            source: local_models::Source::Tailnet,
            api_key: None,
            models: vec!["qwen3".into()],
            enabled: false,
        });
        cx.update(|cx| {
            cx.set_global(crate::settings::Preferences {
                model_picker_tab: Some("local".into()),
                ..Default::default()
            });
            let list = cx.new(|cx| {
                ModelList::new_for(Kind::Codex, None, "/project", Default::default(), cx)
            });
            list.update(cx, |list, cx| {
                list.local.servers = LocalPicker::servers(&config);
                assert_eq!(list.local_tab(), Some(ModelTab::Local));
                assert!(list.entries(cx).is_empty());
                assert!(list.local_empty(false).unwrap().contains("Enable"));
            });
            config.endpoints[0].enabled = true;
            let remote = cx.new(|cx| {
                ModelList::new_for(
                    Kind::Codex,
                    None,
                    "remote://env/project",
                    Default::default(),
                    cx,
                )
            });
            remote.update(cx, |list, _| {
                list.local.servers = LocalPicker::servers(&config);
                assert!(list.local_tab().is_none());
                assert!(matches!(list.tab, ModelTab::Harness(Kind::Codex)));
                assert!(list.local_runner().is_none());
            });
        });
    }
}
