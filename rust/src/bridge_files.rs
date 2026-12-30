//! One adapter definition for precompiled and source-mode workers.
pub(super) const SOURCE: &str = concat!(
    include_str!("bridge.groovy"),
    "\n",
    include_str!("bridge_path.groovy"),
    "\n",
    include_str!("web_color.groovy"),
);

pub(super) const CLASS_FILES: [&str; 5] = [
    "McaSelectorBridge.class",
    "McaSelectorColors.class",
    "McaSelectorPath.class",
    "McaSelectorScriptLoader.class",
    "McaSelectorWebColor.class",
];
