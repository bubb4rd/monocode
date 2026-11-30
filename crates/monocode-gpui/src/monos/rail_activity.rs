//! The busy Monos the original project rail has scrolled past its top edge.
use super::*;
use gpui::Pixels;

// The section's rows are painted at these sizes, so a row's place is known
// even while the virtualized rail is not painting the section.
pub(super) const HEADING_HEIGHT: f32 = 30.;
pub(super) const ROW_HEIGHT: f32 = 32.;
pub(super) const ROW_GAP: f32 = 1.;
pub(super) const OTHERS_HEIGHT: f32 = 28.;
pub(super) const OTHERS_MARGIN: f32 = 2.;

/// Working and waiting Monos above the rail's top edge.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct OffscreenMonos {
    pub working: usize,
    pub needs_you: usize,
    /// The first working Mono's color.
    pub working_color: Option<u32>,
    /// The Mono's name, when it is the only one.
    pub name: Option<String>,
    /// Where the lowest of them ends, from the top of the section.
    pub bottom: Pixels,
}
impl OffscreenMonos {
    /// MonoEdgeIndicator.tsx's offscreenMonosLabel.
    pub(crate) fn label(&self) -> String {
        if let Some(name) = &self.name {
            let status = if self.working > 0 {
                "working"
            } else {
                "needs you"
            };
            return format!("{name} {status}");
        }
        let mut parts = Vec::new();
        if self.working > 0 {
            parts.push(format!("{} working", self.working));
        }
        if self.needs_you > 0 {
            let verb = if self.needs_you == 1 { "needs" } else { "need" };
            parts.push(format!("{} {verb} you", self.needs_you));
        }
        parts.join(" · ")
    }
}

/// Where each of a run of rows starting at `top` ends.
fn stacked(monos: Vec<&Mono>, top: f32) -> impl Iterator<Item = (&Mono, f32)> {
    monos.into_iter().enumerate().map(move |(ix, mono)| {
        let above = ix as f32 * (ROW_HEIGHT + ROW_GAP);
        (mono, top + above + ROW_HEIGHT)
    })
}

impl Monos {
    /// Every Mono with where its row ends, from the top of the section. Those
    /// in a collapsed Others share its row.
    pub(super) fn rail_row_bottoms(&self) -> Vec<(&Mono, f32)> {
        let (pinned, others) = self.roster.visible_for(None);
        let mut rows: Vec<_> = stacked(pinned, HEADING_HEIGHT).collect();
        let others_top = rows
            .last()
            .map_or(HEADING_HEIGHT, |(_, bottom)| bottom + OTHERS_MARGIN);
        let others_bottom = others_top + OTHERS_HEIGHT;
        if self.roster.others_collapsed {
            rows.extend(others.into_iter().map(|mono| (mono, others_bottom)));
        } else {
            rows.extend(stacked(others, others_bottom + ROW_GAP));
        }
        rows
    }
    /// The busy Monos whose rows are wholly within the first `scrolled`
    /// pixels of the section, which are above the rail's top edge.
    pub(crate) fn offscreen_monos(&self, scrolled: Pixels, cx: &App) -> Option<OffscreenMonos> {
        if !self.prefs.monos {
            return None;
        }
        let mut found: Option<OffscreenMonos> = None;
        for (mono, bottom) in self.rail_row_bottoms() {
            let bottom = px(bottom);
            if bottom > scrolled {
                continue;
            }
            let working = match self.mono_rail_state(&mono.id, cx) {
                "working" => true,
                "needs-you" => false,
                _ => continue,
            };
            let only = found.is_none();
            let found = found.get_or_insert(OffscreenMonos {
                working: 0,
                needs_you: 0,
                working_color: None,
                name: None,
                bottom,
            });
            found.name = only.then(|| mono.label());
            found.bottom = found.bottom.max(bottom);
            if working {
                found.working += 1;
                found.working_color.get_or_insert(mono.color);
            } else {
                found.needs_you += 1;
            }
        }
        found
    }
}

#[cfg(test)]
mod label_tests {
    use super::*;

    #[test]
    fn labels_name_one_mono_and_count_several() {
        let label = |working, needs_you, name: Option<&str>| {
            OffscreenMonos {
                working,
                needs_you,
                working_color: None,
                name: name.map(str::to_owned),
                bottom: px(0.),
            }
            .label()
        };
        assert_eq!(label(1, 0, Some("Robot")), "Robot working");
        assert_eq!(label(0, 1, Some("Robot")), "Robot needs you");
        assert_eq!(label(2, 0, None), "2 working");
        assert_eq!(label(0, 2, None), "2 need you");
        assert_eq!(label(2, 1, None), "2 working · 1 needs you");
    }
}
