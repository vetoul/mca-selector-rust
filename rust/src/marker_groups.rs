//! Display groups from the Java 2.9 structure menu. They only affect markers.
//! Keep query, import and deletion identities independent of icon aliases.
use serde::Deserialize;
use std::{collections::HashMap, sync::LazyLock};

#[derive(Deserialize)]
struct Group {
    name: String,
    display: String,
    #[serde(default)]
    alt: Vec<String>,
}

struct Registry {
    groups: Vec<Group>,
    // A legacy start can belong to multiple menu entries. In particular,
    // Village predates the five biome-specific village types.
    parents: HashMap<String, u64>,
}

static REGISTRY: LazyLock<Registry> = LazyLock::new(|| {
    let mut groups: Vec<Group> = serde_json::from_str(include_str!("../data/structures.json"))
        .expect("embedded structure registry");
    groups.sort_by(|a, b| a.display.cmp(&b.display));
    assert!(groups.len() <= u64::BITS as usize);
    let mut parents = HashMap::new();
    for (index, group) in groups.iter_mut().enumerate() {
        let bit = 1_u64 << index;
        parents.insert(group.name.clone(), bit);
        for alias in std::mem::take(&mut group.alt) {
            *parents.entry(super::canonical(&alias)).or_default() |= bit;
        }
    }
    Registry { groups, parents }
});

/// Compact during rendering and when comparing live Groovy settings. Both
/// saved views and the Groovy protocol use names, never registry positions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HiddenGroups(u64);

impl HiddenGroups {
    fn bit(name: &str) -> u64 {
        REGISTRY
            .groups
            .iter()
            .position(|g| g.name == name)
            .map_or(0, |i| 1 << i)
    }

    pub fn from_names(names: &[String]) -> Self {
        let mut hidden = Self::default();
        for name in names {
            hidden.0 |= Self::bit(name);
        }
        hidden
    }

    pub fn toggle(&mut self, name: &str) {
        self.0 ^= Self::bit(name);
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Input is the canonical ID returned by starts(). Unknown structures,
    /// including namespaced mods, retain the editor's per-type controls.
    pub fn hides(self, id: &str) -> bool {
        !self.is_empty()
            && REGISTRY
                .parents
                .get(id)
                .is_some_and(|&mask| self.0 & mask == mask)
    }

    /// Group ID, menu label and visibility, in menu order.
    pub fn entries(self) -> impl ExactSizeIterator<Item = (&'static str, &'static str, bool)> {
        REGISTRY
            .groups
            .iter()
            .enumerate()
            .map(move |(i, g)| (g.name.as_str(), g.display.as_str(), self.0 & (1 << i) == 0))
    }

    pub fn names(self) -> Vec<String> {
        if self.is_empty() {
            return Vec::new();
        }
        self.entries()
            .filter(|&(_, _, visible)| !visible)
            .map(|(id, _, _)| id.to_owned())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires the Java 2.9 reference JAR, JavaFX modules and a JDK"]
    fn compare_structure_icon_visibility() -> anyhow::Result<()> {
        use std::{env, path::Path, process::Command};

        let tmp = tempfile::tempdir()?;
        let jar = std::fs::canonicalize(env::var("MCA_SELECTOR_REFERENCE_JAR")?)?;
        let helper = Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/StructureOracle.java");
        let output = Command::new("java")
            .current_dir(tmp.path())
            .arg(format!("-Duser.home={}", tmp.path().display()))
            .args([
                "--module-path",
                &env::var("MCA_SELECTOR_JAVAFX_PATH")?,
                "--add-modules",
                "javafx.controls,javafx.swing",
                "-cp",
            ])
            .arg(jar)
            .arg(helper)
            .output()?;
        anyhow::ensure!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8(output.stdout)?;
        let all = HiddenGroups::default();
        let names: Vec<_> = all.entries().map(|(id, _, _)| id).collect();
        let keys: Vec<_> = names.iter().map(|id| format!("minecraft:{id}")).collect();
        let menu = text.lines().find_map(|line| line.strip_prefix("GROUPS "));
        assert_eq!(menu, Some(keys.join(" ").as_str()));

        let mut none = all;
        for &name in &names {
            none.toggle(name);
        }
        let mut views = Vec::new();
        for base in [all, none] {
            views.push(base);
            for &name in &names {
                let mut single = base;
                single.toggle(name);
                views.push(single);
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        for row in text.lines().filter_map(|s| s.strip_prefix("ICON ")) {
            let (id, expected) = row.split_once(' ').unwrap();
            assert!(seen.insert(id));
            let canonical = super::super::canonical(id);
            let actual: String = views
                .iter()
                .map(|g| if g.hides(&canonical) { '0' } else { '1' })
                .collect();
            assert_eq!(actual, expected, "{id}");
        }
        assert_eq!(seen.len(), 74);
        println!(
            "{} visibility decisions matched Java 2.9",
            seen.len() * views.len()
        );
        Ok(())
    }

    #[test]
    fn registry_matches_querz_2_9_and_round_trips_by_name() {
        let all = HiddenGroups::default();
        assert_eq!(all.entries().len(), 26);
        for (name, label, visible) in all.entries() {
            assert!(visible && !label.is_empty());
            let mut hidden = all;
            hidden.toggle(name);
            assert!(hidden.hides(name));
            assert_eq!(hidden.names(), [name]);
            assert_eq!(HiddenGroups::from_names(&hidden.names()), hidden);
            hidden.toggle(name);
            assert_eq!(hidden, all);
        }
        let unknown = ["mod:monument".to_owned()];
        assert!(HiddenGroups::from_names(&unknown).is_empty());
    }

    #[test]
    fn variants_follow_their_parent_without_affecting_mods() {
        let mut groups = HiddenGroups::default();
        for (parent, variant) in [
            ("shipwreck", "shipwreck_beached"),
            ("end_city", "endcity"),
            ("ruined_portal", "ruined_portal_swamp"),
            ("ocean_ruin_warm", "ocean_ruin_cold"),
            ("abandoned_camp_forest", "abandoned_camp_meadow"),
            ("mineshaft", "mineshaft_mesa"),
        ] {
            assert!(!groups.hides(variant));
            groups.toggle(parent);
            assert!(groups.hides(variant));
            assert!(!groups.hides(&format!("mod:{variant}")));
        }
    }

    #[test]
    fn legacy_village_stays_visible_until_all_five_groups_are_off() {
        let mut groups = HiddenGroups::default();
        for name in ["desert", "savanna", "snowy", "taiga", "plains"] {
            assert!(!groups.hides("village"));
            let variant = format!("village_{name}");
            groups.toggle(&variant);
            assert!(groups.hides(&variant));
        }
        assert!(groups.hides("village"));
        groups.toggle("village_taiga");
        assert!(!groups.hides("village"));
        assert!(groups.hides("village_plains"));
    }
}
