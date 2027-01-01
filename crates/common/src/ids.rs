//! An id told by a part of it, wherever one is asked for
/// Less than this is more likely mistyped
const LEAST: usize = 3;

/// The id's last group. An id of Console's begins with the time it was made, so
/// those of one day begin alike: this part tells them apart, and lists show it
pub fn short(id: &str) -> &str {
    id.rsplit('-').next().unwrap_or_default()
}

/// Said by its beginning, or by the beginning of its last group
pub fn begins(id: &str, said: &str) -> bool {
    let said = said.to_lowercase();
    let so = |part: &str| part.to_lowercase().starts_with(&said);
    said.chars().count() >= LEAST && (so(id) || so(short(id)))
}

/// How many names are told at most
const TOLD: usize = 5;

/// What one who typed a part of a name may have meant. It is told and never
/// taken: the one it was may be gone, and another begin alike
pub fn meant(names: impl Iterator<Item = String>, said: &str) -> String {
    let said = said.trim().to_lowercase();
    if said.chars().count() < 2 {
        return String::new();
    }
    let mut near: Vec<_> = names
        .filter_map(|name| Some((name.to_lowercase().find(&said)?, name)))
        .collect();
    near.sort();
    near.dedup();
    let more = match near.len().saturating_sub(TOLD) {
        0 => String::new(),
        n => format!(", or {n} more"),
    };
    let near: Vec<_> = near.into_iter().take(TOLD).map(|(_, name)| name).collect();
    if near.is_empty() {
        String::new()
    } else {
        format!(". Did you mean {}{more}?", near.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_the_names_near_a_part_of_one() {
        let of = |names: &[&str], said| meant(names.iter().map(ToString::to_string), said);
        let some = ["lab-hl7", "hl7-router", "sender"];
        /* First those that begin so */
        assert_eq!(of(&some, "HL7"), ". Did you mean hl7-router, lab-hl7?");
        assert_eq!(of(&some, "send"), ". Did you mean sender?");
        for none in ["", "s", "nope", "sender-2"] {
            assert_eq!(of(&some, none), "", "{none}");
        }
        let many = ["w1", "w1a", "w1b", "w1c", "w1d", "w1e", "w1f"];
        assert!(of(&many, "w1").ends_with("w1d, or 2 more?"));
    }
}
