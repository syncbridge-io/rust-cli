//! What a command's help looks like, in both programs: its name, what it does,
//! then its parts under heads of their own. It is read from the commands'
//! definitions, as clap has them
use std::io::Write;

use clap::error::ErrorKind;
use clap::{Arg, ArgAction, Command};

use crate::look::{self, Look, Row};

/// The least that a text is written in beside a name; else it goes below it
const BESIDE: usize = 28;
/// A name longer than this has its text below it, for the others to stay near
const NAME: usize = 30;
/// Longer lines are hard to follow
const MOST: usize = 100;

/// Broken between words, so that none is cut at the edge
pub fn wrapped<'a>(words: impl Iterator<Item = &'a str>, gap: &str, width: usize) -> Vec<String> {
    let mut lines: Vec<String> = vec![];
    for word in words {
        match lines.last_mut() {
            Some(line) if line.chars().count() + gap.len() + word.chars().count() <= width => {
                line.push_str(gap);
                line.push_str(word);
            }
            _ => lines.push(word.to_owned()),
        }
    }
    lines
}

pub struct Page {
    pub width: usize,
    pub row: Row,
}

impl Page {
    /// Not in a terminal, as wide as it takes
    pub fn new(terminal: Option<usize>) -> Self {
        Self {
            width: terminal.unwrap_or(usize::MAX),
            row: Row::default(),
        }
    }

    pub fn text(&mut self, text: impl AsRef<str>, look: Look) {
        self.row = std::mem::take(&mut self.row).lines(text, look);
    }

    /// Each line of it from the same column, which the first has come to
    fn block(&mut self, lines: &[String], column: usize, look: Look) {
        for (n, line) in lines.iter().enumerate() {
            if n > 0 {
                self.text(" ".repeat(column), Look::Plain);
            }
            self.text(line, look);
            self.text("\n", Look::Plain);
        }
        if lines.is_empty() {
            self.text("\n", Look::Plain);
        }
    }

    /// A name, and beside it or below it what it does
    fn named(&mut self, indent: usize, name: &str, look: Look, column: usize, about: &str) {
        self.text(" ".repeat(indent), Look::Plain);
        self.text(name, look);
        let taken = indent + name.chars().count();
        let beside = self.width.saturating_sub(column) >= BESIDE && taken < column;
        let at = if beside { column } else { indent + 4 };
        let left = if beside {
            " ".repeat(column - taken)
        } else {
            format!("\n{}", " ".repeat(at))
        };
        let lines = wrapped(about.split_whitespace(), " ", self.width.saturating_sub(at));
        if !lines.is_empty() {
            self.text(left, Look::Plain);
        }
        self.block(&lines, at, Look::Plain);
    }

    /// Paragraphs, two spaces in
    fn paragraphs(&mut self, text: &str) {
        for (n, paragraph) in text.split("\n\n").enumerate() {
            if n > 0 {
                self.text("\n", Look::Plain);
            }
            let width = self.width.saturating_sub(2);
            let lines = wrapped(paragraph.split_whitespace(), " ", width);
            self.text("  ", Look::Plain);
            self.block(&lines, 2, Look::Plain);
        }
    }

    fn head(&mut self, head: &str) {
        self.text("\n", Look::Plain);
        self.text(head, Look::Head);
        self.text("\n", Look::Plain);
    }

    /// The last line: where more is told
    pub fn end(mut self, more: &str) -> Row {
        let lines = wrapped(more.split_whitespace(), " ", self.width);
        self.text(format!("\n{}", lines.join("\n")), Look::Dim);
        self.row
    }
}

/// As a sentence, where it stands alone
fn sentence(text: &str) -> String {
    let text = text.trim();
    if text.is_empty() || text.ends_with(['.', '?', '!', ':']) {
        return text.to_owned();
    }
    format!("{text}.")
}

fn about(command: &Command) -> String {
    let about = command.get_about().map(ToString::to_string);
    about.unwrap_or_default()
}

/// What it does in a line, then the rest of what is to be known of it
fn whole(command: &Command) -> String {
    let long = command.get_long_about().map(ToString::to_string);
    let long = long.unwrap_or_else(|| about(command));
    let (first, rest) = long.split_once("\n\n").unwrap_or((&long, ""));
    format!("{}\n\n{rest}", sentence(first)).trim().to_owned()
}

/// First what is done to it, then what belongs to it
pub fn parts(of: &Command) -> (Vec<&Command>, Vec<&Command>) {
    let shown = |c: &&Command| !c.is_hide_set() && c.get_name() != "help";
    let mut all: Vec<_> = of.get_subcommands().collect();
    /* The prompt's own `help` is a command, clap's is not told */
    if of.is_disable_help_subcommand_set() {
        all.retain(|c| !c.is_hide_set());
    } else {
        all.retain(shown);
    }
    all.sort_by_key(|c| c.get_display_order());
    all.into_iter().partition(|c| !c.has_subcommands())
}

fn takes_value(arg: &Arg) -> bool {
    arg.get_action().takes_values()
}

fn value_of(arg: &Arg) -> String {
    let names = arg.get_value_names().and_then(|n| n.first());
    let name = names.map_or_else(|| arg.get_id().to_string(), ToString::to_string);
    format!("<{}>", name.to_lowercase())
}

fn name_of(arg: &Arg) -> String {
    let Some(long) = arg.get_long() else {
        return value_of(arg);
    };
    let short = arg.get_short().map(|s| format!("-{s}, "));
    let value = if takes_value(arg) {
        format!(" {}", value_of(arg))
    } else {
        String::new()
    };
    format!("{}--{long}{value}", short.unwrap_or_default())
}

/// What a parameter is, what it may be, and what it is when it is left out
fn told_of(arg: &Arg) -> String {
    if matches!(arg.get_action(), ArgAction::Version) {
        return "Print the version".into();
    }
    let mut told = vec![arg.get_help().map(ToString::to_string).unwrap_or_default()];
    if takes_value(arg) {
        let values = arg.get_possible_values();
        /* "Only received (in) or sent (out)" has told them already */
        let said = format!("{} {}", name_of(arg), told[0]);
        let words: Vec<_> = said
            .split(|c: char| !(c.is_alphanumeric() || c == '-'))
            .collect();
        let are_said = values.iter().all(|v| words.contains(&v.get_name()));
        if !are_said && values.iter().all(|v| v.get_help().is_none()) {
            let names: Vec<_> = values.iter().map(|v| v.get_name()).collect();
            told[0] = sentence(&told[0]);
            told.push(format!("One of: {}", names.join(", ")));
        }
        let default: Vec<_> = arg.get_default_values().iter().collect();
        if let [default] = default[..] {
            told.push(format!("(default: {})", default.to_string_lossy()));
        }
    }
    told.retain(|t| !t.is_empty());
    told.join(" ")
}

fn arguments(page: &mut Page, head: &str, all: &[&Arg], column: usize) {
    if all.is_empty() {
        return;
    }
    page.head(head);
    for arg in all {
        page.named(2, &name_of(arg), Look::Info, column, &told_of(arg));
        let values = arg.get_possible_values();
        if !takes_value(arg) || values.iter().all(|v| v.get_help().is_none()) {
            continue;
        }
        let long = values.iter().map(|v| v.get_name().len()).max();
        let to = column + 2 + long.unwrap_or(0) + 2;
        for value in &values {
            let about = value.get_help().map(ToString::to_string);
            let about = about.unwrap_or_default();
            page.named(column + 2, value.get_name(), Look::Plain, to, &about);
        }
    }
}

/// What a definition tells below, apart from its examples
fn below(command: &Command) -> (String, Vec<String>) {
    let all = command.get_after_help().map(ToString::to_string);
    let all = all.unwrap_or_default();
    let at = all
        .find("Example")
        .filter(|at| *at == 0 || all[..*at].ends_with('\n'));
    let (notes, examples) = all.split_at(at.unwrap_or(all.len()));
    let examples = examples
        .trim_start_matches("Example")
        .trim_start_matches('s');
    let examples = examples.trim_start_matches(':').lines().map(str::trim);
    let examples = examples.filter(|e| !e.is_empty()).map(str::to_owned);
    (notes.trim().to_owned(), examples.collect())
}

/// How it is typed: what is given first, then that there are options
fn usages(command: &Command) -> Vec<String> {
    let usage = command.clone().render_usage().to_string();
    let usage = usage.trim().trim_start_matches("Usage:").to_lowercase();
    let one = |line: &str| {
        let line = line.trim();
        match line.replace("[options] ", "") {
            moved if moved != line => format!("{moved} [options]"),
            same => same,
        }
    };
    let mut usages: Vec<_> = usage.lines().map(one).filter(|l| !l.is_empty()).collect();
    /* clap leaves it out where an option may be given again and again */
    let is_option = |a: &Arg| !a.is_positional() && !a.is_global_set() && a.get_id() != "help";
    let has = command
        .get_arguments()
        .any(|a| is_option(a) && !a.is_hide_set());
    if let [usage] = &mut usages[..]
        && has
        && !usage.contains("[options]")
    {
        usage.push_str(" [options]");
    }
    usages
}

/// The page of a command, `path` naming it. `root` is what it is a command of:
/// what holds for every command is told there alone. `more`: where to go on
pub fn page(
    path: &str,
    of: &Command,
    root: &Command,
    terminal: Option<usize>,
    more: Option<&str>,
) -> Row {
    let mut page = Page::new(Some(terminal.unwrap_or(MOST).min(MOST)));
    let is_root = of.get_name() == root.get_name() && !path.contains(' ');
    let (notes, examples) = below(of);
    page.text(path, Look::Key);
    page.text("\n", Look::Plain);
    page.paragraphs(&whole(of));
    if !notes.is_empty() && !is_root {
        page.text("\n", Look::Plain);
        page.paragraphs(&notes);
    }

    let (done, owned) = parts(of);
    let is_branch = !done.is_empty() || !owned.is_empty();
    if !is_branch || is_root {
        page.head("Usage");
        for usage in usages(of) {
            let width = page.width.saturating_sub(6);
            let lines = wrapped(usage.split_whitespace(), " ", width);
            page.text("  ", Look::Plain);
            page.block(&lines, 6, Look::Plain);
        }
    }
    if is_branch {
        page.head("Commands");
        let mut rows = vec![];
        under(of, 1, !is_root, &mut rows);
        if is_root {
            /* As they are defined: what one looks for first is first */
            let place = |c: &Command| {
                of.get_subcommands()
                    .position(|o| o.get_name() == c.get_name())
            };
            rows.sort_by_key(|(_, c)| place(c));
        }
        let wide = |(depth, c): &(usize, &Command)| 2 * depth + c.get_name().len();
        let column = rows.iter().map(wide).max().unwrap_or(0) + 3;
        for (depth, c) in &rows {
            let look = if c.has_subcommands() {
                Look::Key
            } else {
                Look::Info
            };
            page.named(2 * depth, c.get_name(), look, column, &about(c));
        }
    }

    let is_of_all = |arg: &Arg| {
        let is = |a: &Arg| a.is_global_set() && a.get_id() == arg.get_id();
        !is_root && root.get_arguments().any(is)
    };
    let (of_all, its): (Vec<&Arg>, Vec<&Arg>) = of
        .get_arguments()
        .filter(|a| !a.is_hide_set() && a.get_id() != "help")
        .partition(|a| is_of_all(a));
    if !is_branch || is_root {
        let (given, options): (Vec<&Arg>, Vec<&Arg>) =
            its.into_iter().partition(|a| a.is_positional());
        let wide = given.iter().chain(&options);
        let wide = wide.map(|a| name_of(a).chars().count());
        let wide = wide.filter(|w| *w <= NAME).max().unwrap_or(0);
        arguments(&mut page, "Parameters", &given, wide + 4);
        arguments(&mut page, "Options", &options, wide + 4);
        if !of_all.is_empty() {
            let names = of_all.iter().filter_map(|a| a.get_long());
            let names: Vec<_> = names.map(|n| format!("--{n}")).collect();
            page.head("Options of every command");
            page.paragraphs(&format!(
                "{}. See `{} --help`.",
                names.join(", "),
                root.get_name()
            ));
        }
    }
    if !notes.is_empty() && is_root {
        page.text("\n", Look::Plain);
        page.paragraphs(&notes);
    }
    if !examples.is_empty() {
        page.head(
            if examples.iter().filter(|e| !e.starts_with('#')).count() == 1 {
                "Example"
            } else {
                "Examples"
            },
        );
        /* In a shell the program comes first */
        let program = path.split(' ').next().filter(|p| *p == root.get_name());
        for (n, example) in examples.iter().enumerate() {
            /* What the next one does, in a line above it */
            if example.starts_with('#') {
                if n > 0 {
                    page.text("\n", Look::Plain);
                }
                let lines = wrapped(example.split(' '), " ", page.width.saturating_sub(4));
                page.text("  ", Look::Plain);
                page.block(&lines, 4, Look::Dim);
                continue;
            }
            let before = program.filter(|p| !example.starts_with(p));
            let whole = before.into_iter().chain([example.as_str()]);
            let whole = whole.collect::<Vec<_>>().join(" ");
            let lines = wrapped(whole.split(' '), " ", page.width.saturating_sub(6));
            page.text("  ", Look::Plain);
            page.block(&lines, 6, Look::Plain);
        }
    }
    match more {
        Some(more) => page.end(more),
        None => {
            /* The last line is ended by who writes it */
            let mut row = page.row;
            if row.0.last().is_some_and(|(text, _)| text == "\n") {
                row.0.pop();
            } else if let Some((text, _)) = row.0.last_mut() {
                text.truncate(text.trim_end().len());
            }
            row
        }
    }
}

fn under<'a>(of: &'a Command, depth: usize, deep: bool, rows: &mut Vec<(usize, &'a Command)>) {
    let (done, owned) = parts(of);
    for c in done.into_iter().chain(owned) {
        rows.push((depth, c));
        if deep {
            under(c, depth + 1, deep, rows);
        }
    }
}

/// Where a program was asked for its help, or given a command that needs one
/// more word: tells it, and with what the program ends
pub fn tells(e: &clap::Error, mut root: Command, words: &[String]) -> Option<u8> {
    if !matches!(
        e.kind(),
        ErrorKind::DisplayHelp | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
    ) {
        return None;
    }
    root.build();
    let (mut of, mut path) = (&root, vec![root.get_name()]);
    for word in words.iter().filter(|w| *w != "help") {
        if let Some(next) = of.find_subcommand(word) {
            of = next;
            path.push(next.get_name());
        }
    }
    let path = path.join(" ");
    let more = of
        .has_subcommands()
        .then(|| format!("Type `{path} <command> --help` for the options of a command."));
    let row = page(&path, of, &root, look::width(), more.as_deref());
    /* None of it can be told where no one takes it */
    if e.use_stderr() {
        let _ = writeln!(std::io::stderr(), "{}", row.shown(look::on_stderr()));
    } else {
        let _ = writeln!(std::io::stdout(), "{}", row.shown(look::on_stdout()));
    }
    Some(e.exit_code().try_into().unwrap_or(2))
}

/// The longest a command's line may be, for a list of them to stay a list
const LINE: usize = 64;

/// What is not clear by itself, for the programs' tests: a text that is not
/// there, that begins with what only the one before it would explain, a
/// parameter's that says "this" of its own value ("Sort by this column"), or a
/// command's that is too long for a list. The rest goes in a paragraph below it
pub fn unclear(commands: &Command) -> Vec<String> {
    const BEGIN: [&str; 7] = ["Its ", "It ", "Those ", "These ", "They ", "Their ", "Of "];
    let is = |text: &str| text.is_empty() || BEGIN.iter().any(|b| text.starts_with(b));
    /* What one types at is there to be meant: nothing else is */
    const HERE: [&str; 3] = ["computer", "machine", "host"];
    let points = |text: &str| {
        let text = text.to_lowercase();
        let mut words = text.split(|c: char| !c.is_alphanumeric());
        words.any(|w| w == "this") && !HERE.iter().any(|h| text.contains(&format!("this {h}")))
    };
    let mut found = vec![];
    for c in commands.get_subcommands().filter(|c| !c.is_hide_set()) {
        if c.get_name() == "help" && !commands.is_disable_help_subcommand_set() {
            continue;
        }
        /* "Shows a worker" is how one tells of a command, not what it is told */
        let told = about(c);
        let first = told.split(' ').next().unwrap_or_default();
        let of_third = first.ends_with('s') && !first.ends_with("ss");
        if is(&told) || of_third || told.chars().count() > LINE {
            found.push(format!("{}: {told}", c.get_name()));
        }
        for a in c.get_arguments().filter(|a| !a.is_hide_set()) {
            let help = a.get_help().map(ToString::to_string).unwrap_or_default();
            if is(&help) || points(&help) {
                found.push(format!("{} {}: {help}", c.get_name(), name_of(a)));
            }
        }
        let its = unclear(c);
        found.extend(its.into_iter().map(|f| format!("{} {f}", c.get_name())));
    }
    found
}

/// The examples that are not taken as they are written, for the programs'
/// tests: each has to be a use of the command it stands at
pub fn wrong_examples(root: &Command) -> Vec<String> {
    fn words(line: &str) -> Vec<String> {
        let in_quotes = line.split('"').enumerate();
        in_quotes
            .flat_map(|(n, part)| match n % 2 {
                1 => vec![part.to_owned()],
                _ => part.split_whitespace().map(str::to_owned).collect(),
            })
            .collect()
    }
    fn each(of: &Command, path: &[&str], root: &Command, found: &mut Vec<String>) {
        for example in below(of).1.iter().filter(|e| !e.starts_with('#')) {
            let mut words = words(example);
            if words.first().is_some_and(|w| w == root.get_name()) {
                words.remove(0);
            }
            let is_its = path.iter().eq(words.iter().take(path.len()));
            if !root.is_no_binary_name_set() {
                words.insert(0, root.get_name().to_owned());
            }
            let taken = root.clone().try_get_matches_from(words);
            if let Some(e) = taken.err().map(|e| e.to_string()) {
                found.push(format!("{example}: {e}"));
            } else if !is_its {
                found.push(format!("{example}: not at its command"));
            }
        }
        for c in of.get_subcommands() {
            each(c, &[path, &[c.get_name()]].concat(), root, found);
        }
    }
    let mut found = vec![];
    each(root, &[], root, &mut found);
    found
}
