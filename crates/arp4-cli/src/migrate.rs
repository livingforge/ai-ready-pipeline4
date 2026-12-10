//! What reads what earlier builds left in a project, to bring it in step with
//! this build (`arp4 upgrade`). Nothing else reads an earlier format; see
//! the compatibility policy in AGENTS.md.
use std::sync::OnceLock;

/// The contents of the skills and agents that builds bundled while users
/// copied the folders of a checkout over their projects, as the first 16 hex
/// digits of `skills::skill_hash`: every content Git history held at a path
/// an installation writes, up to the build that began recording what it
/// installs. Fixed; removed at 1.0.0.
pub(crate) const SHIPPED_SKILLS: &str = include_str!("migrate/shipped_skills.txt");

/// Whether `prefix`, the first 16 hex digits of a file's hash, is of a
/// content in [`SHIPPED_SKILLS`].
pub(crate) fn shipped_skill(prefix: &str) -> bool {
    static LIST: OnceLock<Vec<&'static str>> = OnceLock::new();
    LIST.get_or_init(|| SHIPPED_SKILLS.lines().collect())
        .binary_search(&prefix)
        .is_ok()
}
