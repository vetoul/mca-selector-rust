//! Optional access to the other script editors for a single approved run.
//! Only a pending dialog copies draft text. Live maps compare borrowed text.
use super::*;
use mca_selector::groovy::{OpenScripts, ScriptDraft, ScriptFile};
use std::fmt::Write as _;

pub(super) const WITH_DRAFTS: &str = "Run with drafts";
pub(super) const EXPLAIN: &str = "“Run with drafts” lets this script read the text and paths of the scripts below, including unsaved changes.";

impl Studio {
    fn other_script(
        &self,
        active: ScriptTarget,
        target: ScriptTarget,
    ) -> Option<(&str, Option<ScriptFile>)> {
        if target == active {
            return None;
        }
        let field = self.script_field(target);
        let body = target.body(field)?;
        let file = self.scripts.groovy_file(target, field);
        // The untouched sample expression isn't a user draft. A file with
        // that exact text still has a meaningful association.
        if file.is_none()
            && target == ScriptTarget::Overlay
            && Some(body) == Metric::Script.default_data()
        {
            return None;
        }
        Some((body, file))
    }

    pub(super) fn offer_drafts(
        &self,
        active: ScriptTarget,
        description: &mut String,
    ) -> Option<Arc<OpenScripts>> {
        let capture = |target| {
            self.other_script(active, target)
                .map(|(text, file)| ScriptDraft {
                    text: text.to_owned(),
                    file,
                })
        };
        let scripts = OpenScripts {
            filter: capture(ScriptTarget::Filter),
            change: capture(ScriptTarget::Change),
            overlay: capture(ScriptTarget::Overlay),
        };
        let mut any = false;
        for (label, draft) in [
            ("Filter chunks", &scripts.filter),
            ("Edit fields", &scripts.change),
            ("Overlay", &scripts.overlay),
        ] {
            let Some(draft) = draft else { continue };
            if !any {
                let _ = write!(description, "\n\n{}", tr(EXPLAIN));
                any = true;
            }
            let _ = write!(description, "\n{}", tr(label));
            if let Some(file) = &draft.file {
                let _ = write!(description, " · {}", file.path.display());
            }
            if !draft.file.as_ref().is_some_and(|f| f.saved) {
                let _ = write!(description, " · {}", tr("Unsaved script"));
            }
        }
        any.then(|| Arc::new(scripts))
    }

    pub(super) fn matches_script_view(&self, active: ScriptTarget, approved: &ScriptView) -> bool {
        let mut current = self.script_view(active);
        if let Some(shared) = approved.desktop.as_ref().and_then(|s| s.shared.as_ref()) {
            for (target, draft) in [
                (ScriptTarget::Filter, &shared.filter),
                (ScriptTarget::Change, &shared.change),
                (ScriptTarget::Overlay, &shared.overlay),
            ] {
                let actual = self.other_script(active, target);
                let expected = draft.as_ref().map(|d| (d.text.as_str(), &d.file));
                if actual.as_ref().map(|(text, file)| (*text, file)) != expected {
                    return false;
                }
            }
            let Some(settings) = &mut current.desktop else {
                return false;
            };
            settings.shared = Some(shared.clone());
        }
        if let Some(history) = approved.desktop.as_ref().and_then(|s| s.history.as_ref()) {
            if history.revision != crate::recent::scripts::revision() {
                return false;
            }
            let Some(settings) = &mut current.desktop else {
                return false;
            };
            settings.history = Some(history.clone());
        }
        if let Some(worlds) = approved.desktop.as_ref().and_then(|s| s.worlds.as_ref()) {
            if worlds.revision != crate::recent::worlds::revision() {
                return false;
            }
            let Some(settings) = &mut current.desktop else {
                return false;
            };
            settings.worlds = Some(worlds.clone());
        }
        current == *approved
    }
}
