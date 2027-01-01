//! How a line looks in a terminal. A color only repeats what the words say:
//! none is there for a file, a program or `NO_COLOR`
use std::io::{self, IsTerminal};

use clap::builder::styling::{AnsiColor, Style, Styles};
use unicode_width::UnicodeWidthChar;

use crate::output::clean;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Plain,
    Head,
    /// What a list is read by: the names its rows begin with
    Key,
    Dim,
    Ok,
    Info,
    Warning,
    Error,
    /// SyncBridge's own, for its logo alone
    Brand,
}

impl Look {
    /// Of the plain eight, which a terminal fits to its ground, light or dark;
    /// but for the logo's
    fn code(self) -> Option<&'static str> {
        match self {
            Self::Plain => None,
            Self::Head => Some("1"),
            Self::Key => Some("1;36"),
            Self::Dim => Some("90"),
            Self::Ok => Some("32"),
            Self::Info => Some("36"),
            Self::Warning => Some("33"),
            Self::Error => Some("31"),
            Self::Brand => Some(orange(|name| std::env::var(name).ok())),
        }
    }

    /// Text of the program's own, or cleaned before
    pub fn paint(self, text: &str) -> String {
        match self.code() {
            Some(code) if !text.is_empty() => format!("\x1b[{code}m{text}\x1b[0m"),
            _ => text.to_owned(),
        }
    }

    /// Of a worker's, a host's or a package's state, by its first word
    pub fn of_state(state: &str) -> Self {
        match state.split([':', ',', ' ']).next().unwrap_or_default() {
            "started" | "restarted" | "online" | "installed" | "running" | "ready" => Self::Ok,
            "starting" | "stopping" | "restarting" | "initializing" | "installing"
            | "downloading" | "extracting" | "checking" => Self::Info,
            "unhealthy" | "needs-config" | "needs-init" | "offline" => Self::Warning,
            "invalid" | "failed" => Self::Error,
            "stopped" | "removed" => Self::Dim,
            _ => Self::Plain,
        }
    }

    pub fn of_level(level: &str) -> Self {
        match level.to_lowercase().as_str() {
            "fatal" | "critical" | "error" => Self::Error,
            "warn" | "warning" => Self::Warning,
            "debug" | "verbose" | "trace" => Self::Dim,
            _ => Self::Plain,
        }
    }
}

/// `#ff7006`, or the nearest the terminal says it has. Windows' own says
/// nothing, and has them all
fn orange(told: impl Fn(&str) -> Option<String>) -> &'static str {
    let is = |name: &str, one: &[&str]| {
        let told = told(name).unwrap_or_default();
        one.iter().any(|o| told.contains(o))
    };
    if cfg!(windows) || is("COLORTERM", &["truecolor", "24bit"]) {
        "38;2;255;112;6"
    } else if is("TERM", &["256"]) {
        "38;5;202"
    } else {
        "33"
    }
}

/// A line, in pieces of a look each. What a worker or a host wrote reaches
/// no terminal as a command to it
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row(pub Vec<(String, Look)>);

impl Row {
    pub fn of(text: impl AsRef<str>, look: Look) -> Self {
        Self::default().and(text, look)
    }

    /// On this line alone
    pub fn and(self, text: impl AsRef<str>, look: Look) -> Self {
        let text = text.as_ref().replace(['\n', '\t'], " ");
        self.lines(text, look)
    }

    /// With the lines it has
    pub fn lines(mut self, text: impl AsRef<str>, look: Look) -> Self {
        self.0.push((clean(text.as_ref()), look));
        self
    }

    /// Another after it, on the same line
    pub fn with(mut self, more: Self) -> Self {
        self.0.extend(more.0);
        self
    }

    pub fn plain(&self) -> String {
        self.0.iter().map(|(t, _)| t.as_str()).collect()
    }

    pub fn shown(&self, color: bool) -> String {
        if !color {
            return self.plain();
        }
        self.0.iter().map(|(t, look)| look.paint(t)).collect()
    }

    /// With no spaces at its end
    pub fn trimmed(mut self) -> Self {
        while let Some((text, _)) = self.0.last_mut() {
            text.truncate(text.trim_end().len());
            if !text.is_empty() {
                break;
            }
            self.0.pop();
        }
        self
    }

    pub fn cut(&self, width: usize) -> Self {
        let mut left = width;
        let mut out = Self::default();
        for (text, look) in &self.0 {
            let mut piece = String::new();
            for c in text.chars() {
                let w = c.width().unwrap_or(0);
                if w > left {
                    left = 0;
                    break;
                }
                left -= w;
                piece.push(c);
            }
            out.0.push((piece, *look));
            if left == 0 {
                break;
            }
        }
        out
    }
}

/// `name: state`, and what is wrong after it
pub fn named_state(name: &str, state: &str) -> Row {
    let (word, rest) = state.split_at(state.find(':').unwrap_or(state.len()));
    Row::of(format!("{name}: "), Look::Plain)
        .and(word, Look::of_state(word))
        .lines(rest, Look::Plain)
}

pub fn on_stdout() -> bool {
    io::stdout().is_terminal() && wanted()
}

/// Of the terminal the answer goes to, if to one: a column less, since a full
/// row goes on in the next in some
pub fn width() -> Option<usize> {
    let wide = || {
        crossterm::terminal::size()
            .ok()
            .map(|(wide, _)| wide.into())
    };
    let wide: Option<usize> = io::stdout().is_terminal().then(wide).flatten();
    wide.filter(|w| *w > 1).map(|w| w - 1)
}

pub fn on_stderr() -> bool {
    io::stderr().is_terminal() && wanted()
}

fn wanted() -> bool {
    std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()) && reads_codes()
}

/// Whether the terminal does what it is told to, beside showing text
pub fn reads_codes() -> bool {
    std::env::var_os("TERM").is_none_or(|t| t != "dumb") && understood()
}

/// An older Windows console has to be told to read colors, or cannot
#[cfg(windows)]
fn understood() -> bool {
    crossterm::ansi_support::supports_ansi()
}

#[cfg(not(windows))]
fn understood() -> bool {
    true
}

/// The help's, in the same colors
pub const HELP: Styles = Styles::styled()
    .header(Style::new().bold())
    .usage(Style::new().bold())
    .literal(AnsiColor::Cyan.on_default())
    .placeholder(AnsiColor::BrightBlack.on_default())
    .error(AnsiColor::Red.on_default())
    .valid(AnsiColor::Cyan.on_default())
    .invalid(AnsiColor::Yellow.on_default());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paints_what_it_cleaned_alone() {
        let row = Row::of("a\x1b[31mb\nc", Look::Plain).lines("d\ne\x1b]0;x\x07", Look::Error);
        assert_eq!(row.plain(), "ab cd\ne]0;x");
        assert_eq!(row.shown(false), row.plain());
        assert_eq!(row.shown(true), "ab c\x1b[31md\ne]0;x\x1b[0m");
        assert_eq!(Row::of("", Look::Error).shown(true), "");
        let ends = Row::of("a b ", Look::Ok).and("  ", Look::Plain).trimmed();
        assert_eq!(ends, Row::of("a b", Look::Ok));
    }

    #[cfg(not(windows))]
    #[test]
    fn has_the_orange_the_terminal_has() {
        let of = |term: &'static str, color: &'static str| {
            orange(move |name| Some(if name == "TERM" { term } else { color }.to_owned()))
        };
        assert_eq!(of("xterm-256color", "truecolor"), "38;2;255;112;6");
        assert_eq!(of("xterm-256color", ""), "38;5;202");
        assert_eq!(of("linux", ""), "33");
        assert_eq!(orange(|_| None), "33");
    }

    #[test]
    fn colors_a_state_by_its_word() {
        assert_eq!(
            named_state("hl7", "unhealthy: no link").0,
            [
                ("hl7: ".to_owned(), Look::Plain),
                ("unhealthy".to_owned(), Look::Warning),
                (": no link".to_owned(), Look::Plain),
            ]
        );
        assert_eq!(Look::of_state("online, maintenance"), Look::Ok);
        assert_eq!(Look::of_state("one of tomorrow"), Look::Plain);
        assert_eq!(Look::of_level("WARN"), Look::Warning);
    }
}
