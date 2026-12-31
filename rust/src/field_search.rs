//! Shared searchable lists for filters, staged changes and map overlays. Dispatch the
//! original field index or registry name even when results are reordered.
use super::*;
use mca_selector::overlay::Metric;
use mca_selector::{changes::fields::FIELDS as CHANGES, query::syntax::FIELDS as FILTERS};

#[path = "biome_picker.rs"]
mod biomes;
#[path = "name_picker.rs"]
mod names;

#[cfg(test)]
#[path = "biome_picker_tests.rs"]
mod biome_tests;

#[cfg(test)]
#[path = "name_picker_tests.rs"]
mod name_tests;

#[cfg(test)]
#[path = "field_name_tests.rs"]
mod change_tests;

#[cfg(test)]
#[path = "overlay_picker_tests.rs"]
mod overlay_tests;

#[cfg(test)]
#[path = "field_search_tests.rs"]
mod tests;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Target {
    Filter,
    Change,
    FilterBiome,
    ChangeBiome,
    FilterBlock,
    FilterEntity,
    FilterStructure,
    ChangeStructure,
    BlockSource,
    BlockDestination,
    OverlayMetric,
    OverlayBlock,
    OverlayAdd,
}

impl Target {
    pub(super) const COUNT: usize = Self::OverlayAdd as usize + 1;

    pub(super) fn overlay(self) -> bool {
        matches!(
            self,
            Self::OverlayMetric | Self::OverlayBlock | Self::OverlayAdd
        )
    }

    pub(super) fn names(field: &str) -> Option<Self> {
        match field {
            "Biome" => Some(Self::FilterBiome),
            "Palette" => Some(Self::FilterBlock),
            "Entities" => Some(Self::FilterEntity),
            "Structures" | "StructureStarts" => Some(Self::FilterStructure),
            _ => None,
        }
    }

    pub(super) fn heading(self) -> &'static str {
        match self {
            Self::Filter | Self::Change => "Find field",
            Self::FilterBiome | Self::ChangeBiome => "Choose biome",
            Self::FilterBlock | Self::OverlayBlock | Self::OverlayAdd => "Choose block",
            Self::OverlayMetric => "Choose overlay",
            Self::FilterEntity => "Choose entity",
            Self::FilterStructure | Self::ChangeStructure => "Choose structure",
            Self::BlockSource => "Block to replace",
            Self::BlockDestination => "Replace with",
        }
    }

    fn row_height(self) -> Pixels {
        px(if self == Self::FilterEntity { 41. } else { 59. })
    }

    fn block(self) -> bool {
        matches!(
            self,
            Self::FilterBlock
                | Self::BlockSource
                | Self::BlockDestination
                | Self::OverlayBlock
                | Self::OverlayAdd
        )
    }

    fn biome(self) -> bool {
        matches!(self, Self::FilterBiome | Self::ChangeBiome)
    }

    fn hits(self, text: &str) -> Vec<Hit> {
        match self {
            Self::Filter => matching(FILTERS.iter().map(|f| (f.name, title(f.name))), text),
            Self::Change => matching(CHANGES.iter().map(|f| (f.name, title(f.name))), text),
            Self::OverlayMetric => matching(
                Metric::ALL
                    .into_iter()
                    .map(|m| (m.name(), ui_language::metric_label(m))),
                text,
            ),
            Self::FilterBiome | Self::ChangeBiome => biomes::hits(text),
            Self::BlockSource | Self::BlockDestination | Self::OverlayBlock | Self::OverlayAdd => {
                names::hits(Self::FilterBlock, text)
            }
            Self::ChangeStructure => names::hits(Self::FilterStructure, text),
            Self::FilterBlock | Self::FilterEntity | Self::FilterStructure => {
                names::hits(self, text)
            }
        }
    }

    fn action(self, entry: &Entry) -> Action {
        match (self, entry) {
            (Self::Filter, Entry::Match(hit)) => {
                Action::Rules(rule_builder::Edit::Field(hit.index))
            }
            (Self::Change, Entry::Match(hit)) => Action::Fields(field_editor::Edit::Add(hit.index)),
            (
                Self::FilterBiome | Self::FilterBlock | Self::FilterEntity | Self::FilterStructure,
                Entry::Match(hit),
            ) if !hit.active => Action::Rules(rule_builder::Edit::Name(self, hit.id)),
            (Self::ChangeBiome, Entry::Match(hit)) if !hit.active => {
                Action::Fields(field_editor::Edit::Biome(hit.id))
            }
            (Self::OverlayMetric | Self::OverlayBlock | Self::OverlayAdd, _) => {
                let choice = match entry {
                    Entry::Match(hit) if !hit.active => Some(hit.id),
                    _ => None,
                };
                Action::Map(Control::PickOverlay(self, choice))
            }
            (Self::BlockSource | Self::BlockDestination | Self::ChangeStructure, _) => {
                let name = match entry {
                    Entry::Match(hit) if self == Self::BlockSource || !hit.active => Some(hit.id),
                    _ => None,
                };
                Action::Fields(field_editor::Edit::Name(self, name))
            }
            // Keep the exact draft, including its namespace, quotes and whitespace.
            (Self::ChangeBiome | Self::Change, _) => Action::Fields(field_editor::Edit::Back),
            _ => Action::Rules(rule_builder::Edit::Back),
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

// Break long resource paths at a word boundary. Keep the underscore
// visible so that both lines together show the exact identifier.
fn label_lines(label: &'static str) -> impl Iterator<Item = &'static str> {
    let split = if label.len() > 30 && label.is_ascii() && panel_width() < 300. {
        label
            .match_indices('_')
            .map(|(pos, _)| pos + 1)
            .min_by_key(|pos| pos.abs_diff(label.len() / 2))
    } else {
        None
    };
    let (first, second) = label.split_at(split.unwrap_or(label.len()));
    [first, second].into_iter().filter(|line| !line.is_empty())
}

impl Hit {
    fn label_size(self) -> Pixels {
        px(match self.label.len() {
            28.. if self.label.is_ascii() => 12.,
            _ => 13.,
        })
    }

    fn detail(self, target: Target) -> Option<&'static str> {
        if target.biome() {
            Some(biomes::detail(self))
        } else if target.block() {
            names::block_detail(self)
        } else {
            (self.id != self.label).then_some(self.id)
        }
    }

    fn detail_size(self, target: Target) -> Pixels {
        px(if target.biome() && biomes::detail(self).len() >= 30 {
            11.
        } else {
            12.
        })
    }
}

fn matching(names: impl Iterator<Item = (&'static str, &'static str)>, text: &str) -> Vec<Hit> {
    let needle = normalized(text);
    let mut hits = Vec::with_capacity(names.size_hint().0);
    let mut exact_id = None;
    let mut exact_label = None;
    for (index, (id, label)) in names.enumerate() {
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

// Some valid filter or change values have no row in the name catalog. Keep their
// display text separate so it can never be submitted as a registry name.
enum Entry {
    Match(Hit),
    Current(SharedString),
}

impl Entry {
    fn active(&self) -> bool {
        match self {
            Self::Match(hit) => hit.active,
            Self::Current(_) => true,
        }
    }
}

pub(super) struct Search {
    pub(super) text: String,
    entries: Rc<[Entry]>,
    focus: usize,
    scroll: UniformListScrollHandle,
}

impl Default for Search {
    fn default() -> Self {
        Self {
            text: String::new(),
            entries: Rc::default(),
            focus: 0,
            scroll: UniformListScrollHandle::new(),
        }
    }
}

impl Search {
    fn step(&mut self, key: &str, target: Target) {
        let n = self.entries.len();
        if n == 0 {
            return;
        }
        let distance = if matches!(key, "pageup" | "pagedown") {
            let height = self.scroll.0.borrow().base_handle.bounds().size.height;
            ((height / target.row_height()) as usize).max(1)
        } else {
            1
        };
        self.focus = if matches!(key, "down" | "pagedown") {
            (self.focus + distance).min(n - 1)
        } else {
            self.focus.saturating_sub(distance)
        };
        self.scroll
            .scroll_to_item(self.focus, ScrollStrategy::Nearest);
    }

    pub(super) fn selected(&self, target: Target) -> Option<Action> {
        self.entries
            .get(self.focus)
            .map(|entry| target.action(entry))
    }

    #[cfg(test)]
    fn focused_id(&self) -> Option<&'static str> {
        match self.entries.get(self.focus)? {
            Entry::Match(hit) => Some(hit.id),
            Entry::Current(_) => None,
        }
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
        let value = match target {
            Target::FilterBiome
            | Target::FilterBlock
            | Target::FilterEntity
            | Target::FilterStructure => self
                .builder
                .as_ref()
                .and_then(rule_builder::Builder::picked_name),
            Target::OverlayMetric => Some(self.map.overlay.metric.name()),
            Target::OverlayBlock => self.map.data.rsplit(',').next(),
            Target::Filter | Target::Change | Target::OverlayAdd => None,
            _ => self
                .changes
                .as_ref()
                .and_then(|draft| draft.picked_name(target)),
        };
        let selected = value.and_then(|value| target.existing(value));
        for hit in &mut hits {
            hit.active = match target {
                Target::Filter => current == Some(hit.id),
                Target::Change => self
                    .changes
                    .as_ref()
                    .is_some_and(|draft| draft.contains(hit.id)),
                _ => selected == Some(hit.id),
            };
        }
        let empty = search.text.trim().is_empty();
        let current = value
            .map(str::trim)
            .filter(|value| empty && !value.is_empty() && !hits.iter().any(|hit| hit.active))
            .map(|value| {
                let text = value
                    .chars()
                    .take(64)
                    .collect::<String>()
                    .replace(['\n', '\r', '\t'], " ");
                Entry::Current(text.into())
            });
        search.entries = current
            .into_iter()
            .chain(hits.into_iter().map(Entry::Match))
            .collect();
        // Opening a replacement and immediately pressing Enter must leave
        // both the comparison and its value intact.
        search.focus = if target != Target::Change && empty {
            search.entries.iter().position(Entry::active).unwrap_or(0)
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
            search.step(key, target);
        } else if !search.text.is_empty() {
            self.find_field(target);
        } else {
            let back = match target {
                Target::Change
                | Target::ChangeBiome
                | Target::ChangeStructure
                | Target::BlockSource
                | Target::BlockDestination => {
                    let Some(draft) = &self.changes else { return };
                    Action::Fields(draft.escape())
                }
                _ if target.overlay() => Action::Map(Control::PickOverlay(target, None)),
                _ => Action::Rules(rule_builder::Edit::Back),
            };
            self.act(back, win, cx);
        }
        cx.notify();
    }

    pub(super) fn field_picker(&self, target: Target, back: Action, cx: &mut Context<Self>) -> Div {
        let search = &self.field_search[target as usize];
        let entries = search.entries.clone();
        let count = entries.len();
        let focus = search.focus;
        let id = match target {
            Target::Filter => "rule-picker",
            Target::Change => "change-picker",
            Target::FilterBiome => "filter-biome-picker",
            Target::ChangeBiome => "change-biome-picker",
            Target::FilterBlock => "filter-block-picker",
            Target::FilterEntity => "filter-entity-picker",
            Target::FilterStructure => "filter-structure-picker",
            Target::ChangeStructure => "change-structure-picker",
            Target::BlockSource => "block-source-picker",
            Target::BlockDestination => "block-target-picker",
            Target::OverlayMetric => "overlay-metric-picker",
            Target::OverlayBlock => "overlay-block-picker",
            Target::OverlayAdd => "overlay-add-picker",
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
                    .child(label(target.heading()))
                    .child(div().flex_1())
                    .child(button(
                        cx,
                        if cancel { "Cancel" } else { "Back" },
                        back,
                        false,
                    )),
            )
            .when_some(
                self.changes
                    .as_ref()
                    .filter(|_| target == Target::BlockDestination)
                    .and_then(field_editor::Draft::replacement_source),
                |d, source| {
                    d.child(
                        div()
                            .flex_none()
                            .flex()
                            .flex_col()
                            .text_color(rgb(ACCENT))
                            .text_size(px(13.))
                            .children(label_lines(source).map(|line| div().child(line))),
                    )
                },
            )
            .when(target.biome() || target.block(), |d| {
                d.child(label("Name or numeric ID"))
            })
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
        if entries.is_empty() {
            return panel.child(
                div()
                    .pt_4()
                    .text_size(px(13.))
                    .text_color(rgb(MUTED))
                    .child(tr(match target {
                        Target::Filter | Target::Change => "No matching fields",
                        Target::FilterBiome | Target::ChangeBiome => "No matching biomes",
                        _ => "No matching names",
                    })),
            );
        }
        let choose = Rc::new(
            cx.listener(move |studio, &action: &Action, win, cx| studio.act(action, win, cx)),
        );
        let list = uniform_list(id, count, move |range, _, _| {
            range
                .map(|i| {
                    let entry = &entries[i];
                    let (key, label, size, detail, detail_size) = match entry {
                        Entry::Current(value) => (
                            0,
                            tr("Current value"),
                            px(13.),
                            Some(value.clone()),
                            px(12.),
                        ),
                        Entry::Match(hit) => {
                            let detail = hit.detail(target).map(SharedString::from);
                            (
                                hit.index + 1,
                                hit.label,
                                hit.label_size(),
                                detail,
                                hit.detail_size(target),
                            )
                        }
                    };
                    let action = target.action(entry);
                    let choose = choose.clone();
                    let selected = focus == i;
                    div().h(target.row_height()).pb_1().child(
                        row()
                            .id((id, key))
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
                                    .children(label_lines(label).map(|line| {
                                        div()
                                            .truncate()
                                            .text_size(size)
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(if selected { ACCENT } else { FG }))
                                            .child(line)
                                    }))
                                    .when_some(detail, |d, detail| {
                                        d.child(
                                            div()
                                                .truncate()
                                                .font_family("Consolas")
                                                .text_size(detail_size)
                                                .text_color(rgb(MUTED))
                                                .child(detail),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .text_color(rgb(if entry.active() { ACCENT } else { MUTED }))
                                    .child(if entry.active() { "✓" } else { "›" }),
                            )
                            .on_click(move |_, win, cx| choose(&action, win, cx)),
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
