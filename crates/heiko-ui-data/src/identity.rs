//! The color and the shape that a name always gets: an app's glyph and an
//! agent's face (ADR 0093).

use crate::theme::Color;
pub use crate::theme::identity::{COLORS, INK};

/// How many shapes a face can have.
pub const FACES: usize = 10;

fn hash(name: &str) -> usize {
    let mut hash = 0x811c_9dc5_u32;
    for byte in name.trim().to_lowercase().bytes() {
        hash = (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193);
    }
    // The low bits of short names are much alike.
    (hash ^ (hash >> 15)) as usize
}

pub fn color(name: &str) -> Color {
    COLORS[hash(name) % COLORS.len()]
}

pub fn face(name: &str) -> usize {
    hash(name) / COLORS.len() % FACES
}

/// The letter on an app's glyph.
pub fn letter(name: &str) -> String {
    name.trim()
        .chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_keeps_its_look_in_any_case() {
        assert_eq!(color("Customers"), color(" customers "));
        assert_eq!(face("Milo"), face("milo"));
        assert_eq!(letter(" (crm)"), "C");
        assert_eq!(letter("—"), "");
    }

    #[test]
    fn a_team_gets_many_looks() {
        let team = [
            "ceo",
            "chief-of-staff",
            "tech-lead",
            "frontend",
            "backend",
            "qa-testing",
            "devops-security",
            "milo",
            "sales",
            "docbert",
        ];
        let looks: std::collections::BTreeSet<_> = team
            .iter()
            .map(|name| (color(name).hex(), face(name)))
            .collect();
        assert_eq!(looks.len(), team.len());
    }
}
