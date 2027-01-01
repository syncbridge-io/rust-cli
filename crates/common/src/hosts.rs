//! Which of Console's hosts is meant
use crate::error::{Exit, Failure, Result};
use crate::files::listed;
use crate::ids;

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

    fn is_named(&self, said: &str) -> bool {
        let same = |a: &str| a.to_lowercase() == said;
        same(&self.name) || same(&format!("{}/{}", self.workspace, self.name)) || same(&self.full())
    }
}

/// By its id, its name in any of its three forms, or the beginning of its id or
/// of the id's last group: its place among them. Never one of several; a whole
/// name goes before a part of an id
pub fn find(hosts: &[Named], said: &str, none: &str) -> Result<usize> {
    let low = said.trim().to_lowercase();
    if let Some(at) = hosts.iter().position(|h| h.id.to_lowercase() == low) {
        return Ok(at);
    }
    let those = |fits: &dyn Fn(&Named) -> bool| -> Vec<usize> {
        (0..hosts.len()).filter(|&i| fits(&hosts[i])).collect()
    };
    let mut fits = those(&|h| h.is_named(&low));
    if fits.is_empty() {
        fits = those(&|h| ids::begins(&h.id, &low));
    }
    match fits[..] {
        [at] => Ok(at),
        [] => Err(Failure::new(
            Exit::Failed,
            none.replace("{}", &format!("\"{said}\""))
                + &ids::meant(hosts.iter().map(Named::full), &low),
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
        assert_eq!(at("bee"), Ok(3));
        /* A whole name, though another's id is so */
        assert_eq!(at("3f9a"), Ok(2));
        assert_eq!(at("3f9a0"), Ok(0));
        /* Too short a part, one in the middle, and a part of a name */
        for none in ["be", "0002", "8000", "lab", "", "north/"] {
            assert_eq!(at(none).unwrap_err().0, Exit::Failed, "{none}");
        }
        assert_eq!(at("nope").unwrap_err().1, "no \"nope\"");
        let told = at("rout").unwrap_err().1;
        assert_eq!(told, "no \"rout\". Did you mean acme/north/Router?");
        /* Two of a name; many of a time; two ids that begin so */
        for several in ["lab-1", "019", "3f9"] {
            let (exit, told) = at(several).unwrap_err();
            assert_eq!(exit, Exit::Usage, "{several}");
            assert!(told.contains("acme/north/"), "{told}");
        }
    }
}
