//! Which of Console's hosts is meant
use crate::error::{Exit, Failure, Result};
use crate::files::listed;

/// A part of an id shorter than this is more likely a name mistyped
const LEAST: usize = 4;

/// A host as one may name it
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Named {
    pub id: String,
    pub owner: String,
    pub workspace: String,
    pub name: String,
}

impl Named {
    /// owner/workspace/name
    pub fn full(&self) -> String {
        format!("{}/{}/{}", self.owner, self.workspace, self.name)
    }

    /// The id's last group. An id begins with the time it was made, so those
    /// of one day begin alike: this part tells them apart
    pub fn short_id(&self) -> &str {
        self.id.rsplit('-').next().unwrap_or_default()
    }

    fn is_named(&self, said: &str) -> bool {
        let same = |a: &str| a.to_lowercase() == said;
        same(&self.name) || same(&format!("{}/{}", self.workspace, self.name)) || same(&self.full())
    }

    fn id_begins(&self, said: &str) -> bool {
        said.len() >= LEAST
            && (self.id.to_lowercase().starts_with(said)
                || self.short_id().to_lowercase().starts_with(said))
    }
}

/// By its id, the beginning of it or of its last group, or its name in any of
/// its three forms: its place among them. Never one of several
pub fn find(hosts: &[Named], said: &str, none: &str) -> Result<usize> {
    let low = said.trim().to_lowercase();
    if let Some(at) = hosts.iter().position(|h| h.id.to_lowercase() == low) {
        return Ok(at);
    }
    let fits: Vec<usize> = (0..hosts.len())
        .filter(|&i| hosts[i].is_named(&low) || hosts[i].id_begins(&low))
        .collect();
    match fits[..] {
        [at] => Ok(at),
        [] => Err(Failure::new(
            Exit::Failed,
            none.replace("{}", &format!("\"{said}\"")),
        )),
        _ => Err(Failure::usage(format!(
            "{} hosts fit \"{said}\". Give one of:{}",
            fits.len(),
            listed(&fits, |&i| format!("{}  {}", hosts[i].full(), hosts[i].id))
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(id: &str, workspace: &str, name: &str) -> Named {
        Named {
            id: id.into(),
            owner: "acme".into(),
            workspace: workspace.into(),
            name: name.into(),
        }
    }

    #[test]
    fn finds_one_and_never_one_of_several() {
        let hosts = [
            host("019b1c2d-0001-7000-8000-3f9a00000001", "north", "lab-1"),
            host("019b1c2d-0002-7000-8000-3f9b00000002", "south", "lab-1"),
            host("019b1c2e-0003-7000-8000-c0de00000003", "north", "3f9a"),
            host("019b1c2e-0004-7000-8000-beef00000004", "north", "Router"),
        ];
        let at = |said: &str| find(&hosts, said, "no {}").map_err(|e| (e.exit, e.message));
        assert_eq!(at("019B1C2D-0001-7000-8000-3f9a00000001"), Ok(0));
        assert_eq!(at("north/LAB-1"), Ok(0));
        assert_eq!(at("acme/south/lab-1"), Ok(1));
        assert_eq!(at("router"), Ok(3));
        assert_eq!(at("beef"), Ok(3));
        assert_eq!(at("019b1c2d-0002"), Ok(1));
        assert_eq!(at("3f9b"), Ok(1));
        /* Too short a part, one in the middle, and a part of a name */
        for none in ["bee", "0002", "8000", "lab", "", "north/"] {
            assert_eq!(at(none).unwrap_err().0, Exit::Failed, "{none}");
        }
        assert_eq!(at("nope").unwrap_err().1, "no \"nope\"");
        /* Two of a name; many of a time; one's name that is another's id */
        for several in ["lab-1", "019b", "3f9a"] {
            let (exit, told) = at(several).unwrap_err();
            assert_eq!(exit, Exit::Usage, "{several}");
            assert!(told.contains("acme/north/"), "{told}");
        }
    }
}
