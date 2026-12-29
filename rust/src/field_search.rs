//! Shared searchable lists for filters and staged changes. Dispatch the
//! original field index or biome name even when results are reordered.
use super::*;
use mca_selector::{changes::fields::FIELDS as CHANGES, query::syntax::FIELDS as FILTERS};

#[path = "biome_picker.rs"]
pub(super) mod biomes;

#[cfg(test)]
#[path = "biome_picker_tests.rs"]
mod biome_tests;

#[cfg(test)]
#[path = "field_search_tests.rs"]
mod tests;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Target {
    Filter,
    Change,
    FilterBiome,
    ChangeBiome,
}

impl Target {
    fn biome(self) -> bool {
        matches!(self, Self::FilterBiome | Self::ChangeBiome)
    }

    fn hits(self, text: &str) -> Vec<Hit> {
        match self {
            Self::Filter => matching(FILTERS.iter().map(|field| field.name), text),
            Self::Change => matching(CHANGES.iter().map(|field| field.name), text),
            Self::FilterBiome | Self::ChangeBiome => biomes::hits(text),
        }
    }

    fn action(self, hit: Hit) -> Action {
        match self {
            Self::Filter => Action::Rules(rule_builder::Edit::Field(hit.index)),
            Self::Change => Action::Fields(field_editor::Edit::Add(hit.index)),
            Self::FilterBiome => Action::Rules(rule_builder::Edit::Biome(hit.id)),
            Self::ChangeBiome => Action::Fields(field_editor::Edit::Biome(hit.id)),
        }
    }
}

fn title(id: &'static str) -> &'static str {
    tr(match id {
        "InhabitedTime" => "Time inhabited",
        "LastUpdate" => "Last update",
        "DataVersion" => "Data version",
        "Timestamp" => "Timestamp",
        "Compression" => "Compression type",
        "xPos" => "Chunk X",
        "yPos" => "Section Y",
        "zPos" => "Chunk Z",
        "Circle" => "Circular area",
        "Rectangle" => "Rectangular area",
        "Border" => "Missing neighbors",
        "Biome" => "Biome",
        "Palette" => "Block palette",
        "Status" => "Generation stage",
        "LightPopulated" => "Light populated",
        "Entities" => "Entity types",
        "#Entities" => "Entity count",
        "#ProtoEntities" => "Proto-entity count",
        "#TileEntities" => "Block entity count",
        "Structures" => "Structure references",
        "StructureStarts" => "Structure starts",
        "PlayerLocation" => "Player location",
        "PlayerSpawn" => "Player spawn",
        "Selection" => "CSV selection",
        "Custom" => "Custom script",
        "ReplaceBlocks" => "Replace blocks",
        "DeleteSections" => "Delete sections",
        "DeleteStructureReference" => "Remove structure links",
        "RemoveLightingInfo" => "Remove lighting data",
        "DeleteEntities" => "Delete entities",
        "FixStatus" => "Repair generation stage",
        "FixHeightmaps" => "Rebuild heightmaps",
        "FixStructureReferences" => "Repair structure links",
        "PreventRetrogen" => "Prevent retrogen",
        "ForceBlend" => "Force terrain blending",
        "TerrainPopulated" => "Terrain populated",
        "isLightOn" => "Lighting enabled",
        "CustomEntities" => "Entity script",
        "CustomPOI" => "POI script",
        _ => return id,
    })
}

fn normalized(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .filter(|c| !c.is_whitespace() && !matches!(c, '-' | '_' | '\u{307}'))
        .collect()
}

#[derive(Clone, Copy)]
struct Hit {
    index: usize,
    id: &'static str,
    label: &'static str,
    active: bool,
}

impl Hit {
    fn label_size(self) -> Pixels {
        px(if self.label.len() >= 28 && self.label.is_ascii() {
            12.
        } else {
            13.
        })
    }

    fn detail_size(self, target: Target) -> Pixels {
        px(if target.biome() && biomes::detail(self).len() >= 30 {
            11.
        } else {
            12.
        })
    }
}

fn matching(names: impl Iterator<Item = &'static str>, text: &str) -> Vec<Hit> {
    let needle = normalized(text);
    let mut hits = Vec::with_capacity(names.size_hint().0);
    let mut exact_id = None;
    let mut exact_label = None;
    for (index, id) in names.enumerate() {
        let label = title(id);
        let hit = Hit {
            index,
            id,
            label,
            active: false,
        };
        if needle.is_empty() {
            hits.push(hit);
            continue;
        }
        let code = normalized(id);
        let name = normalized(label);
        if code.contains(&needle) || name.contains(&needle) {
            if code == needle {
                exact_id = Some(hits.len());
            } else if name == needle {
                exact_label = Some(hits.len());
            }
            hits.push(hit);
        }
    }
    // Prefer an exact parser identifier, then an exact translated label.
    // Keep all remaining matches in parser order.
    if let Some(best) = exact_id.or(exact_label) {
        hits[..=best].rotate_right(1);
    }
    hits
}

pub(super) struct Search {
    pub(super) text: String,
    hits: Rc<[Hit]>,
    focus: usize,
    scroll: UniformListScrollHandle,
}

impl Default for Search {
    fn default() -> Self {
        Self {
            text: String::new(),
            hits: Rc::default(),
            focus: 0,
            scroll: UniformListScrollHandle::new(),
        }
    }
}

impl Search {
    fn step(&mut self, down: bool) {
        let n = self.hits.len();
        if n == 0 {
            return;
        }
        self.focus = if down {
            (self.focus + 1).min(n - 1)
        } else {
            self.focus.saturating_sub(1)
        };
        self.scroll
            .scroll_to_item(self.focus, ScrollStrategy::Nearest);
    }

    pub(super) fn selected(&self, target: Target) -> Option<Action> {
        self.hits.get(self.focus).map(|&hit| target.action(hit))
    }
}

impl Studio {
    // Match once per input or locale change, never per map frame.
    pub(super) fn refresh_fields(&mut self, target: Target) {
        let search = &mut self.field_search[target as usize];
        let mut hits = target.hits(&search.text);
        let current = self
            .builder
            .as_ref()
            .and_then(rule_builder::Builder::replacing);
        let biome = match target {
            Target::FilterBiome => self
                .builder
                .as_ref()
                .and_then(rule_builder::Builder::picked_biome),
            Target::ChangeBiome => self
                .changes
                .as_ref()
                .and_then(field_editor::Draft::picked_biome),
            _ => None,
        }
        .map(biomes::short);
        for hit in &mut hits {
            hit.active = match target {
                Target::Filter => current == Some(hit.id),
                Target::FilterBiome | Target::ChangeBiome => biome == Some(hit.id),
                Target::Change => self
                    .changes
                    .as_ref()
                    .is_some_and(|draft| draft.contains(hit.id)),
            };
        }
        search.hits = hits.into();
        // Opening a replacement and immediately pressing Enter must leave
        // both the comparison and its value intact.
        search.focus = if target != Target::Change && search.text.is_empty() {
            search.hits.iter().position(|hit| hit.active).unwrap_or(0)
        } else {
            0
        };
        search
            .scroll
            .scroll_to_item(search.focus, ScrollStrategy::Center);
    }

    pub(super) fn find_field(&mut self, target: Target) {
        self.field_search[target as usize].text.clear();
        self.refresh_fields(target);
        self.edit(Field::Find(target));
    }

    pub(super) fn field_key(
        &mut self,
        target: Target,
        key: &str,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let search = &mut self.field_search[target as usize];
        if key != "escape" {
            search.step(key == "down");
        } else if !search.text.is_empty() {
            self.find_field(target);
        } else {
            let back = match target {
                Target::Filter | Target::FilterBiome => Action::Rules(rule_builder::Edit::Back),
                Target::Change | Target::ChangeBiome => {
                    let Some(draft) = &self.changes else { return };
                    Action::Fields(draft.escape())
                }
            };
            self.act(back, win, cx);
        }
        cx.notify();
    }

    pub(super) fn field_picker(&self, target: Target, back: Action, cx: &mut Context<Self>) -> Div {
        let search = &self.field_search[target as usize];
        let hits = search.hits.clone();
        let count = hits.len();
        let focus = search.focus;
        let id = match target {
            Target::Filter => "rule-picker",
            Target::Change => "change-picker",
            Target::FilterBiome => "filter-biome-picker",
            Target::ChangeBiome => "change-biome-picker",
        };
        let cancel = matches!(back, Action::Fields(field_editor::Edit::Cancel));
        let panel = div()
            .w(px(panel_width()))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .p_4()
            .gap_2()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(EDGE))
            .child(
                row()
                    .flex_wrap()
                    .child(label(if target.biome() {
                        "Choose biome"
                    } else {
                        "Find field"
                    }))
                    .child(div().flex_1())
                    .child(button(
                        cx,
                        if cancel { "Cancel" } else { "Back" },
                        back,
                        false,
                    )),
            )
            .when(target.biome(), |d| d.child(label("Name or numeric ID")))
            .child(self.entry(cx, Field::Find(target)))
            .child(
                row()
                    .text_size(px(12.))
                    .text_color(rgb(MUTED))
                    .child(format!(
                        "{} / {}",
                        if count == 0 { 0 } else { focus + 1 },
                        count
                    ))
                    .child(div().flex_1())
                    .child("↑  ↓    ·    Enter"),
            );
        if hits.is_empty() {
            return panel.child(
                div()
                    .pt_4()
                    .text_size(px(13.))
                    .text_color(rgb(MUTED))
                    .child(tr(if target.biome() {
                        "No matching biomes"
                    } else {
                        "No matching fields"
                    })),
            );
        }
        let choose =
            Rc::new(cx.listener(move |studio, &hit: &Hit, win, cx| {
                studio.act(target.action(hit), win, cx)
            }));
        let list = uniform_list(id, count, move |range, _, _| {
            range
                .map(|i| {
                    let hit = hits[i];
                    let choose = choose.clone();
                    let selected = focus == i;
                    div().h(px(59.)).pb_1().child(
                        row()
                            .id((id, hit.index))
                            .size_full()
                            .px_2()
                            .rounded_md()
                            .bg(rgb(if selected { 0x1e4648 } else { 0x222f3d }))
                            .border_1()
                            .border_color(rgb(if selected { ACCENT } else { EDGE }))
                            .cursor_pointer()
                            .hover(|d| d.bg(rgb(0x314352)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(hit.label_size())
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(if selected { ACCENT } else { FG }))
                                            .child(hit.label),
                                    )
                                    .when(target.biome() || hit.label != hit.id, |d| {
                                        d.child(
                                            div()
                                                .truncate()
                                                .font_family("Consolas")
                                                .text_size(hit.detail_size(target))
                                                .text_color(rgb(MUTED))
                                                .child(if target.biome() {
                                                    biomes::detail(hit)
                                                } else {
                                                    hit.id
                                                }),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .text_color(rgb(if hit.active { ACCENT } else { MUTED }))
                                    .child(if hit.active { "✓" } else { "›" }),
                            )
                            .on_click(move |_, win, cx| choose(&hit, win, cx)),
                    )
                })
                .collect()
        });
        panel.child(
            list.track_scroll(&search.scroll)
                .flex_1()
                .min_h_0()
                .w_full(),
        )
    }
}
