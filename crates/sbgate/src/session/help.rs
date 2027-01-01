//! `help`: all the commands at a glance, and the page of one, or of an object
//! with what can be done to it
use clap::Command;
use sbcommon::help::{Page, page, parts, wrapped};
use sbcommon::look::{Look, Row};

/// Where what is done to an object is written
const COLUMN: usize = 14;

/// One of them is to be typed. A line that goes on ends with the bar
fn names<'a>(page: &mut Page, names: impl Iterator<Item = &'a str>, look: Look, column: usize) {
    let mut names: Vec<String> = names.map(|n| format!("{n} |")).collect();
    if let Some(last) = names.last_mut() {
        last.truncate(last.len() - 2);
    }
    let width = page.width.saturating_sub(column);
    let lines = wrapped(names.iter().map(String::as_str), " ", width);
    for (n, line) in lines.iter().enumerate() {
        if n > 0 {
            page.text(" ".repeat(column), Look::Plain);
        }
        for part in line.split_inclusive('|') {
            let name = part.trim_end_matches('|');
            page.text(name, look);
            page.text(&part[name.len()..], Look::Dim);
        }
        page.text("\n", Look::Plain);
    }
}

/// An object on the left, what is done to it on the right; what belongs to one
/// is under it, further in. What each does is told by its branch
pub fn overview(commands: &Command, terminal: Option<usize>) -> Row {
    fn objects(page: &mut Page, all: &[&Command], indent: usize) {
        for object in all {
            let (done, owned) = parts(object);
            let left = COLUMN - indent;
            page.text(" ".repeat(indent), Look::Plain);
            if done.is_empty() {
                page.text(object.get_name(), Look::Key);
                page.text("\n", Look::Plain);
            } else {
                page.text(format!("{:left$}", object.get_name()), Look::Key);
            }
            names(page, done.iter().map(|c| c.get_name()), Look::Plain, COLUMN);
            objects(page, &owned, indent + 2);
        }
    }
    let mut page = Page::new(terminal);
    let (alone, all) = parts(commands);
    objects(&mut page, &all, 0);
    page.text("\n", Look::Plain);
    names(&mut page, alone.iter().map(|c| c.get_name()), Look::Key, 0);
    page.end("Type \"help worker\" for a group of commands, or \"help worker start\" for one. Add \"> file.json\" to save the output of a command to a file.")
}

/// What the words name, and its path: an object alone, or a command. What comes
/// after a command is its own, and no part of its name. None if there is no such
/// command
pub fn named<'a>(commands: &'a Command, words: &[String]) -> Option<(String, &'a Command)> {
    let (mut of, mut path) = (commands, vec![]);
    for word in words.iter().take_while(|w| !w.starts_with('-')) {
        if !of.has_subcommands() {
            break;
        }
        of = of.find_subcommand(word)?;
        path.push(of.get_name());
    }
    Some((path.join(" "), of))
}

/// `help worker`, or `help worker start`
pub fn of(commands: &Command, words: &[String], terminal: Option<usize>) -> Option<Row> {
    let (path, of) = named(commands, words)?;
    if path.is_empty() {
        return Some(overview(commands, terminal));
    }
    let more = of
        .has_subcommands()
        .then(|| format!("Type \"help {path} <command>\" for the options of a command."));
    Some(page(&path, of, commands, terminal, more.as_deref()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::prompt::commands;

    fn words(said: &str) -> Vec<String> {
        said.split_whitespace().map(str::to_owned).collect()
    }

    fn told(said: &str, width: Option<usize>) -> String {
        of(&commands(), &words(said), width).unwrap().plain()
    }

    #[test]
    fn has_every_command_at_a_glance() {
        let commands = commands();
        let told = overview(&commands, None).plain();
        let lines: Vec<&str> = told.lines().collect();
        let at = |line: &str| lines.iter().position(|l| *l == line).expect(line);
        let worker = at(
            "worker        show | start | stop | restart | autostart | set | usage | apply-limits | \
             install | reinstall | update | migrate | delete",
        );
        assert_eq!(
            lines[worker + 1..][..7],
            [
                "  log         show | live | clear",
                "    channel   list | on | off | set",
                "  profile     show | set | backups | restore",
                "  dashboard   show | live",
                "    action    list | run",
                "  permission  list | allow | refuse | revoke",
                "package       list | show | contents | install | update | remove | upload | search | about | \
                 auto-update | history | retry",
            ]
        );
        /* Of two lists of commands, one sbconsole has too */
        at(
            "  version     list | show | download | switch | rollback | remove | upload | history | \
            move-workers",
        );
        at("console       show | pair | unpair");
        at("  restore     show | retry | forget");
        at("  move        keep | retry");
        at("history       clear");
        at("password | help | awake | live | login | clear | exit");
        /* Its own help tells what one takes */
        assert!(!told.contains('<'), "{told}");
        /* None is left out, and it is seen whole */
        for (path, _) in crate::session::prompt::each_of(&commands) {
            assert!(path.iter().all(|word| told.contains(word)), "{path:?}");
        }
        let rows = overview(&commands, Some(80)).plain().lines().count();
        assert!(rows <= 37, "{rows}");
    }

    /// The objects are what one looks for, so they alone have the color
    #[test]
    fn colors_what_one_looks_for() {
        let commands = commands();
        let looks = |row: &Row, text: &str| -> Vec<Look> {
            let of = row.0.iter().filter(|(t, _)| t.trim() == text);
            of.map(|(_, look)| *look).collect()
        };
        let all = overview(&commands, None);
        assert_eq!(looks(&all, "worker"), [Look::Key]);
        assert_eq!(looks(&all, "channel"), [Look::Key; 2]);
        assert_eq!(looks(&all, "exit"), [Look::Key]);
        assert_eq!(looks(&all, "autostart"), [Look::Plain]);
        assert!(looks(&all, "|").iter().all(|l| *l == Look::Dim));
        let one = of(&commands, &words("worker"), None).unwrap();
        assert_eq!(looks(&one, "log"), [Look::Key]);
        assert_eq!(looks(&one, "autostart"), [Look::Info]);
        assert_eq!(looks(&one, "Start a worker"), [Look::Plain]);
        assert_eq!(looks(&one, "Commands"), [Look::Head]);
    }

    #[test]
    fn tells_one_command() {
        assert_eq!(
            told("worker profile set", None),
            "worker profile set\n\
             \x20 Replace a worker's configuration with an edited file.\n\
             \n\
             \x20 If someone else has changed the configuration since you saved the file, the command is refused and\n\
             \x20 nothing is changed.\n\
             \n\
             Usage\n\
             \x20 worker profile set <worker> <file>\n\
             \n\
             Parameters\n\
             \x20 <worker>  Worker name or ID (the first 3 characters of the ID are enough)\n\
             \x20 <file>    Edited file from `worker profile show --save`\n\
             \n\
             Example\n\
             \x20 worker profile set hl7-router hl7.json"
        );
        /* What is given to a command is no part of its name */
        let same = told("worker profile set", None);
        assert_eq!(told("worker profile set 865 x", None), same);
        assert_eq!(told("worker profile set --help", None), same);
        let list = told("workers list", None);
        for part in [
            "\n  workers list [text]... [options]\n",
            "\nOptions\n",
            "  --sort <column>  Column to sort by. Rows without a value come last\n",
            "cpu     Highest CPU use first",
        ] {
            assert!(list.contains(part), "{part}\n{list}");
        }
        let show = told("worker log show", None);
        assert!(show.contains("(default: 100)"), "{show}");
        assert!(show.contains("One of: trace, debug"), "{show}");
        let allow = told("worker permission allow", None);
        assert!(
            allow.contains("\n  worker permission allow <worker> disk <folder> <read|write>\n"),
            "{allow}"
        );
        assert!(!list.contains("--help") && !allow.contains("unasked"));
    }

    #[test]
    fn tells_one_branch() {
        let all = told("worker log", None);
        assert!(
            all.starts_with(
                "worker log\n  Read a worker's log and manage its channels.\n\n\
                 Commands\n  show      Show recent"
            ),
            "{all}"
        );
        assert!(all.contains("\n  channel   Manage log channels"), "{all}");
        assert!(all.contains("\n    list    List log channels"), "{all}");
        assert!(
            all.ends_with("\n\nType \"help worker log <command>\" for the options of a command.")
        );
        assert!(of(&commands(), &words("nope"), None).is_none());
        assert!(of(&commands(), &words("worker nope"), None).is_none());
    }

    #[test]
    fn keeps_within_the_terminal() {
        let split = |t: &str| words(t);
        for path in [
            "",
            "workers",
            "worker",
            "system version",
            "worker log show",
            "awake",
        ] {
            for width in [100, 80, 60, 45, 38, 32] {
                let narrow = told(path, Some(width));
                assert_eq!(split(&narrow), split(&told(path, None)), "{path} {width}");
                for line in narrow.lines() {
                    let fits = line.chars().count() <= width;
                    assert!(fits, "{path} {width}: {line}");
                }
            }
        }
        /* From its column on; below the name where there is no room */
        let next = |width| {
            let all = told("system version", Some(width));
            let mut lines = all.lines().map(str::to_owned);
            lines.find(|l| l.starts_with("  move-workers")).unwrap();
            lines.next().unwrap()
        };
        assert!(next(50).starts_with(&format!("{:17}", "")), "{}", next(50));
        assert!(next(40).starts_with("      Restart "), "{}", next(40));
    }

    /// Each is read alone, in a list or on a page of its own
    #[test]
    fn tells_what_each_is_about() {
        let unclear = sbcommon::help::unclear(&commands());
        assert!(unclear.is_empty(), "{}", unclear.join("\n"));
        let wrong = sbcommon::help::wrong_examples(&commands());
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// All the pages, to be read through: `-- --ignored --nocapture reads`
    #[test]
    #[ignore = "writes every page, to be read by hand"]
    fn reads() {
        fn each(of: &Command, path: &str) {
            for c in of.get_subcommands().filter(|c| !c.is_hide_set()) {
                let path = format!("{path} {}", c.get_name());
                println!("\n\n{}", told(&path, Some(100)));
                each(c, &path);
            }
        }
        println!("{}", told("", Some(100)));
        each(&commands(), "");
    }
}
