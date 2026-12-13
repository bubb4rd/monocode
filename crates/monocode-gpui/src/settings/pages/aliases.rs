use crate::{
    alias_editor::{EditAliases, Editor},
    input::{self, Input},
    model_labels::{Target, menu_label, safe_detail},
    settings::{
        SettingsView,
        widgets::{note, secondary_button},
    },
    theme::*,
};
use gpui::{AnyElement, Context, SharedString, Window, div, prelude::*, px};
use monocode_core::provider::Kind;

const SEARCH: &str = "model-alias-search";

impl EditAliases for SettingsView {
    fn finish_edit(&mut self, value: Option<String>, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.alias_editor.take()
            && let Some(value) = value
        {
            self.update(cx, |prefs| editor.target.set(&mut prefs.aliases, &value));
        }
        cx.notify();
    }
}

impl SettingsView {
    pub(super) fn alias_button(&self, target: Target, cx: &mut Context<Self>) -> AnyElement {
        let id = SharedString::from(format!("alias-{target:?}"));
        let name = if target.get(&self.prefs.aliases).is_some() {
            "Edit alias"
        } else {
            "Rename"
        };
        secondary_button(id, format!("{name} {}", target.id()), false, false)
            .child(name)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.alias_editor = Some(Editor::new(
                    target.clone(),
                    target
                        .get(&this.prefs.aliases)
                        .unwrap_or_default()
                        .to_owned(),
                    window,
                    cx,
                ));
                cx.notify();
            }))
            .into_any_element()
    }

    pub(super) fn aliases_group(&mut self, cx: &mut Context<Self>) -> AnyElement {
        if !self.fields.contains_key(SEARCH) {
            let field = cx.new(|cx| {
                Input::field(
                    "Search model aliases",
                    "Search by name, model ID or provider",
                    content(0.45),
                    cx,
                )
            });
            self._subscriptions
                .push(cx.subscribe(&field, |_, _, _: &input::Changed, cx| cx.notify()));
            self.fields.insert(SEARCH, field);
        }
        let field = &self.fields[SEARCH];
        let query = field.read(cx).content.trim().to_lowercase();
        let mut rows = vec![
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_4()
                .h(px(42.))
                .child(icon("search", 14.))
                .child(field.clone())
                .into_any_element(),
        ];
        let mut choices = Vec::new();
        for kind in Kind::ALL {
            let models = self
                .provider_catalogs
                .get(&kind)
                .map(|c| c.models.as_slice())
                .unwrap_or_default();
            let saved = self.prefs.aliases.models.get(kind.id());
            for model in models {
                if !safe_detail(&model.id) {
                    continue;
                }
                let label = menu_label(kind, model);
                if query.is_empty() && !saved.is_some_and(|m| m.contains_key(&model.id)) {
                    continue;
                }
                if !query.is_empty()
                    && !format!("{} {label} {} {}", kind.label(), model.id, model.name)
                        .to_lowercase()
                        .contains(&query)
                {
                    continue;
                }
                choices.push((kind, model.id.clone(), label));
            }
            if let Some(saved) = saved {
                for (id, name) in saved {
                    if safe_detail(id)
                        && safe_detail(name)
                        && !models.iter().any(|m| &m.id == id)
                        && format!("{} {name} {id}", kind.label())
                            .to_lowercase()
                            .contains(&query)
                    {
                        choices.push((kind, id.clone(), name.clone().into()));
                    }
                }
            }
        }
        if choices.is_empty() {
            rows.push(note(if query.is_empty() {
                "Search for a model to rename it, or right-click it in the picker."
            } else {
                "No matching models."
            }));
        }
        for (kind, id, label) in choices {
            let target = Target::Model(kind, id.clone());
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_4()
                    .py_2()
                    .border_t_1()
                    .border_color(content(0.05))
                    .child(provider_icon(kind.id(), 14.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().text_size(px(13.)).child(label))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(content(0.55))
                                    .child(format!("{} · {id}", kind.label())),
                            ),
                    )
                    .child(self.alias_button(target.clone(), cx))
                    .into_any_element(),
            );
            if let Some(editor) = self.alias_editor.as_ref().filter(|e| e.target == target) {
                rows.push(editor.render(cx));
            }
        }
        self.group(
            Some("model-aliases"),
            false,
            "Model aliases",
            Some("Display names are shared across projects. Model IDs stay unchanged.".into()),
            None,
            rows,
        )
    }
}
