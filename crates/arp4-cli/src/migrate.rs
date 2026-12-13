//! What reads what earlier builds left in a project, to bring it in step with
//! this build (`arp4 upgrade`). Nothing else reads an earlier format; see
//! the compatibility policy in AGENTS.md.

/// The record of installed skills before `.arp/skills.json`, from the
/// project root: removed when the skills are brought in step.
pub(crate) const OLD_SKILL_RECORD: &str = ".arp/installed-skills.json";
