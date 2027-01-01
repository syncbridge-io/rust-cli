//! The lines typed at the prompt, kept in a file for the next time: one for
//! all hosts, which that user alone reads
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::keep::{Keep, variable};

use super::prompt;

const FILE: &str = "history";
/// So many of the newest are taken, and left in the file as it is opened
const MOST: usize = 1000;
/// The file is made shorter only once it is this much longer
const OVER: usize = 500;

/// None of it is kept where `SBGATE_HISTORY` is `off`, or no file can be: one
/// goes on typing without it
pub struct History(Option<Keep>);

impl History {
    pub fn open() -> Self {
        let off = variable("SBGATE_HISTORY").is_some_and(|v| v.eq_ignore_ascii_case("off"));
        Self(if off { None } else { Keep::open("sbgate").ok() })
    }

    /// The oldest first
    pub fn lines(&self) -> Vec<String> {
        let Some(keep) = &self.0 else {
            return vec![];
        };
        let mut lines = keep.lines(FILE);
        /* It may have been changed by hand: none reaches the terminal as more
         * than its text */
        lines.retain(|l| !l.trim().is_empty() && !l.contains(char::is_control));
        let over = lines.len().saturating_sub(MOST);
        lines.drain(..over);
        if over > OVER {
            let _ = keep.put_lines(FILE, &lines);
        }
        lines
    }

    /// Added at the end: another sbgate may add to it too
    pub fn add(&self, line: &str, exit: Exit) {
        if let Some(keep) = &self.0
            && is_kept(line, exit)
        {
            let _ = keep.add_line(FILE, line);
        }
    }
}

pub fn clear() -> Result<()> {
    Keep::open("sbgate")?
        .remove(FILE)
        .map_err(|e| Failure::failed(format!("The history was not cleared: {e}")))
}

/// A file outlives what was typed: what may hold a secret is not in it, nor what
/// is no command, as a secret may stand where it was not looked for. A line
/// that begins with a space is left out by who types it
fn is_kept(line: &str, exit: Exit) -> bool {
    if line.starts_with(char::is_whitespace) || line.contains(char::is_control) {
        return false;
    }
    let Ok(words) = prompt::split(prompt::command_of(line)) else {
        return false;
    };
    let fills_in = |w: &String| w == "--set" || w.starts_with("--set=");
    /* Which setting is a secret the engine alone tells, and only when asked */
    let sets = words.len() > 3 && words[0] == "setting" && words[1] == "set";
    /* It would always be the first to come back */
    let leaves = words.first().is_some_and(|w| w == "exit" || w == "quit");
    !leaves
        && !words.iter().any(fills_in)
        && !(sets && exit != Exit::Done)
        && !prompt::tells_a_secret(&words)
        && prompt::is_a_command(&words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_what_holds_no_secret() {
        for line in [
            "workers list --state unhealthy",
            "workers list > a.json",
            "worker show \"lab sender\"",
            "variable set LAB_ADDRESS 10.0.0.4",
            "secret set LAB_PASSWORD",
            "setting set logs.level debug",
        ] {
            assert!(is_kept(line, Exit::Done), "{line}");
        }
        for line in [
            " workers list",
            "secret set LAB_PASSWORD made-up",
            "secert set LAB_PASSWORD made-up",
            "password made-up",
            "user set ada --password made-up",
            "console pair made-up",
            "plugin action run oracle from-file --set key=made-up",
            "plugin action run oracle from-file --set=key=made-up",
            "plugin answer oracle accept --set company=made-up",
            "worker show \"lab",
            "nothing of ours",
            "exit",
        ] {
            assert!(!is_kept(line, Exit::Done), "{line}");
        }
        /* The key was mistyped: whether it is a secret was not told */
        assert!(!is_kept("setting set audit.pasword made-up", Exit::Failed));
        assert!(is_kept("worker start nope", Exit::Failed));
    }

    #[test]
    fn is_there_the_next_time() {
        let dir = tempfile::tempdir().unwrap();
        let open = || History(Some(Keep::at("sbgate", dir.path().join("new"))));
        assert!(open().lines().is_empty());
        let (one, other) = (open(), open());
        one.add("workers list", Exit::Done);
        other.add("package list", Exit::Done);
        one.add("system show", Exit::Done);
        one.add("secret set A made-up", Exit::Failed);
        assert_eq!(
            open().lines(),
            ["workers list", "package list", "system show"]
        );
        let file = dir.path().join("new").join(FILE);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        /* The newest stay, and nothing that a terminal would obey */
        let many: Vec<_> = (0..MOST + OVER + 5).map(|n| format!("help {n}")).collect();
        let text = format!("{}\nclear\u{1b}[2J\n\n", many.join("\n"));
        std::fs::write(&file, text).unwrap();
        let lines = open().lines();
        assert_eq!(lines, many[OVER + 5..]);
        let left = std::fs::read_to_string(&file).unwrap();
        assert_eq!(left.lines().count(), MOST);

        open().0.unwrap().remove(FILE).unwrap();
        open().0.unwrap().remove(FILE).unwrap();
        assert!(!file.exists() && open().lines().is_empty());
        /* Not kept is no error */
        History(None).add("workers list", Exit::Done);
        assert!(History(None).lines().is_empty());
    }
}
