//! MonoEdgeIndicator.tsx: the pill at the project rail's top edge for busy
//! Monos that have scrolled above it.
use super::*;
use gpui::{AvailableSpace, Hsla, canvas, linear_color_stop, linear_gradient};

const VEIL_HEIGHT: f32 = 48.;
// Tailwind amber-500, as on a collapsed Others.
const AMBER: u32 = 0xf59e0b;

impl Shell {
    /// Goes after the rail's list. The list can move its own scroll position
    /// while it lays out, as when the window grows or projects go away, so the
    /// pill is built from where the list ended up, in the same frame.
    pub(super) fn offscreen_monos_edge(&self, cx: &mut Context<Self>) -> AnyElement {
        let owner = cx.weak_entity();
        canvas(
            move |bounds, window, cx| {
                let mut edge = owner
                    .update(cx, |this, cx| this.offscreen_monos_pill(cx))
                    .ok()
                    .flatten()?;
                edge.prepaint_as_root(
                    bounds.origin,
                    bounds.size.map(AvailableSpace::Definite),
                    window,
                    cx,
                );
                Some(edge)
            },
            |_, edge: Option<AnyElement>, window, cx| {
                if let Some(mut edge) = edge {
                    edge.paint(window, cx);
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .into_any_element()
    }
    fn offscreen_monos_pill(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let scrolled = self.project_rail_list.monos_scrolled()?;
        let found = self
            .monos
            .as_ref()?
            .read(cx)
            .offscreen_monos(scrolled, cx)?;
        let label = found.label();
        let bottom = found.bottom;
        let mut surface = shell_fill();
        // Glass is too clear to hide the rows passing under the pill.
        surface.a = surface.a.max(0.85);
        let tint: Hsla = rgb(found.working_color.unwrap_or(AMBER)).into();
        let surface = surface.blend(tint.opacity(0.12));
        let dot = |color: u32| {
            div()
                .size(px(6.))
                .flex_shrink_0()
                .rounded_full()
                .bg(rgb(color))
        };
        let pill = div()
            .id("rail-offscreen-monos")
            .debug_selector(|| "rail-offscreen-monos".into())
            .role(Role::Button)
            .aria_label(format!("{label}, scroll up to show"))
            // Rows under the pill must not take its clicks; the wheel still
            // scrolls them.
            .block_mouse_except_scroll()
            .cursor_pointer()
            .h(px(24.))
            .max_w_full()
            .px_2()
            .rounded_full()
            .border_1()
            .border_color(content(0.1))
            .bg(floating_fill())
            .shadow_sm()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(11.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(content(0.7))
            .hover(|s| s.text_color(content(1.)).border_color(content(0.2)))
            .child(icon("chevron-up", 12.).text_color(content(0.45)))
            .children(found.working_color.map(|color| {
                crate::pulse::looping(
                    "rail-offscreen-monos-pulse",
                    std::time::Duration::from_secs(2),
                    crate::pulse::Rate::Half,
                    move |phase| {
                        // The Working card's pulse; reduced motion holds it at 1.
                        dot(color)
                            .debug_selector(|| "rail-offscreen-monos-working".into())
                            .opacity(0.725 + 0.275 * (phase * std::f32::consts::TAU).cos())
                    },
                )
            }))
            .when(found.needs_you > 0, |d| {
                d.child(dot(AMBER).debug_selector(|| "rail-offscreen-monos-needs-you".into()))
            })
            .child(div().min_w_0().truncate().child(label))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.project_rail_list.reveal_monos(bottom);
                this.projects_frame.update(cx, |_, cx| cx.notify());
            }));
        Some(
            div()
                .w_full()
                .h(px(VEIL_HEIGHT))
                .px_2()
                .pt_1()
                .flex()
                .items_start()
                .justify_center()
                .bg(linear_gradient(
                    180.,
                    linear_color_stop(surface, 0.),
                    linear_color_stop(surface.opacity(0.), 1.),
                ))
                .child(pill)
                .into_any_element(),
        )
    }
}
