//! Minecraft accepts both `name` and `:name` as short forms of
//! `minecraft:name` in saved registry IDs. Compare without rewriting the NBT.

/// Strip only the default namespace. Modded keys keep their prefix so they
/// cannot match a vanilla field with the same path.
pub(crate) fn vanilla_path(id: &str) -> &str {
    id.strip_prefix("minecraft:")
        .or_else(|| id.strip_prefix(':'))
        .unwrap_or(id)
}

/// Dimension IDs can also come from legacy player records and DIM folders.
/// Keep numeric selectors and legacy folder names separate from registry keys.
pub(crate) fn same_dimension(saved: &str, expected: &str) -> bool {
    if saved == expected {
        return true;
    }
    let path = vanilla_path(expected);
    !path.contains(':')
        && path == vanilla_path(saved)
        && crate::world::legacy_number(path).is_none()
        && expected.parse::<i32>().is_err()
}
