//! Inline display-name editing shared by provider settings and both model pickers.
use crate::{
    input::{self, Input},
    model_labels::{Target, safe_detail},
    settings::widgets::{primary_button, secondary_button},
    theme::*,
};
use gpui::{AnyElement, Context, Entity, Focusable, Subscription, Window, div, prelude::*, px};

pub(crate) struct Editor {
    pub target: Target,
    input: Entity<Input>,
    _submit: Subscription,
    _changed: Subscription,
}

pub(crate) trait EditAliases: Sized + 'static {
    fn finish_edit(&mut self, value: Option<String>, window: &mut Window, cx: &mut Context<Self>);
}

impl Editor {
    pub fn new<T: EditAliases>(
        target: Target,
        current: String,
        window: &mut Window,
        cx: &mut Context<T>,
    ) -> Self {
        let input = cx.new(|cx| {
            let mut input = Input::field("Display name", "Display name", content(0.45), cx);
            input.set_max_chars(48);
            input.set_text(current, cx);
            input
        });
        let submit = cx.subscribe_in(
            &input,
            window,
            |this, input, _: &input::Submitted, window, cx| {
                let text = input.read(cx).content.trim().to_owned();
                if safe_detail(&text) && !text.is_empty() {
                    this.finish_edit(Some(text), window, cx);
                }
            },
        );
        let changed = cx.subscribe(&input, |_, _, _: &input::Changed, cx| cx.notify());
        window.focus(&input.focus_handle(cx), cx);
        Self {
            target,
            input,
            _submit: submit,
            _changed: changed,
        }
    }

    pub fn render<T: EditAliases>(&self, cx: &mut Context<T>) -> AnyElement {
        let input = self.input.clone();
        let id = self.target.id().to_owned();
        let text = input.read(cx).content.trim();
        let invalid = !safe_detail(text);
        let disabled = invalid || text.is_empty();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .w_full()
            .min_w_0()
            .text_size(px(13.))
            .text_color(content(1.))
            .child(div().truncate().text_color(content(0.65)).child(id.clone()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(32.))
                    .px_2()
                    .border_1()
                    .border_color(content(0.2))
                    .rounded_md()
                    .child(input.clone()),
            )
            .when(invalid, |d| {
                d.child(
                    div()
                        .text_size(px(12.))
                        .child("Use a short name without links or account details."),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .when(matches!(self.target, Target::Model(..)), |d| {
                        d.child(
                            secondary_button("alias-copy", "Copy model ID", false, false)
                                .child("Copy ID")
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                        id.clone(),
                                    ))
                                }),
                        )
                    })
                    .child(
                        secondary_button("alias-reset", "Reset display name", false, false)
                            .child("Reset")
                            .on_click(cx.listener(|this, _, w, cx| {
                                this.finish_edit(Some(String::new()), w, cx)
                            })),
                    )
                    .child(
                        secondary_button("alias-cancel", "Cancel", false, false)
                            .child("Cancel")
                            .on_click(cx.listener(|this, _, w, cx| this.finish_edit(None, w, cx))),
                    )
                    .child(
                        primary_button("alias-save", "Save display name", disabled)
                            .child("Save")
                            .on_click(cx.listener(move |this, _, w, cx| {
                                let text = input.read(cx).content.trim().to_owned();
                                if !text.is_empty() && safe_detail(&text) {
                                    this.finish_edit(Some(text), w, cx);
                                }
                            })),
                    ),
            )
            .into_any_element()
    }
}
