use std::io::{self, BufRead, IsTerminal, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

use serde_json::Value;

use crate::error::{Exit, Failure, Result};
use crate::look::{self, Look, Row, named_state};
use crate::{busy, sheet, time};

/// Who has the terminal, where more is on it than what is told
pub trait Shows: Send + Sync {
    /// A line, or some
    fn show(&self, text: &str);
    /// None when it is not answered. `begin` is there to be typed on, and
    /// `hidden` not to be read as it is typed
    fn ask(&self, question: &str, begin: &str, hidden: bool) -> Option<String>;
}

static SHOWS: RwLock<Option<Arc<dyn Shows>>> = RwLock::new(None);

pub fn shown_by(who: Option<Arc<dyn Shows>>) {
    *SHOWS.write().unwrap_or_else(|e| e.into_inner()) = who;
}

pub fn shows() -> Option<Arc<dyn Shows>> {
    SHOWS.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Where a command's answer goes, and how
#[derive(Clone, Copy)]
pub struct Out {
    pub json: bool,
    pub utc: bool,
    pub yes: bool,
}

impl Out {
    /// A line for a person. What a name or a log record holds does not
    /// reach the terminal as a command to it
    pub fn line(&self, text: &str) {
        write_out(&clean(text));
    }

    pub fn row(&self, row: &Row) {
        write_out(&row.shown(is_colored()));
    }

    /// How a worker, or another by its name, is now
    pub fn tell_state(&self, name: &str, state: &str) {
        if !self.json {
            self.row(&named_state(name, state));
        }
    }

    /// A line for a person, nothing where the answer is for a program
    pub fn tell(&self, text: &str) {
        if !self.json {
            self.line(text);
        }
    }

    pub fn json(&self, value: &Value) {
        write_out(&serde_json::to_string_pretty(value).unwrap_or_default());
    }

    /// One document a line
    pub fn json_line(&self, value: &Value) {
        write_out(&value.to_string());
    }

    /// Beside the answer: what a person should know, on stderr
    pub fn note(&self, text: &str) {
        note(text);
    }

    pub fn note_row(&self, row: &Row) {
        write_beside(&row.shown(look::on_stderr()));
    }

    pub fn failure(&self, failure: &Failure) {
        if self.json {
            write_beside(&failure.to_json().to_string());
        } else {
            /* What went wrong; how it is used may follow */
            let message = &failure.message;
            let (first, rest) = message.split_at(message.find('\n').unwrap_or(message.len()));
            self.note_row(&Row::of(first, Look::Error).lines(rest, Look::Plain));
        }
    }

    pub fn time(&self, value: &Value) -> String {
        value
            .as_str()
            .map(|t| time::shown(t, self.utc))
            .unwrap_or_default()
    }

    pub fn table(&self, head: &[&str], rows: &[Vec<String>]) {
        for row in table(head, rows) {
            self.row(&row);
        }
    }

    /// `Name:  value`, those that have one
    pub fn fields(&self, fields: &[(&str, String)]) {
        for (name, value) in fields.iter().filter(|(_, v)| !v.is_empty()) {
            let look = if *name == "State" {
                Look::of_state(value)
            } else {
                Look::Plain
            };
            self.row(
                &Row::of(format!("{:<12} ", format!("{name}:")), Look::Dim).lines(value, look),
            );
        }
    }

    /// A line of a person's, who is there: none if it is not answered.
    /// `begin` is what it is if they leave it as it is
    pub fn ask(&self, question: &str, begin: &str) -> Option<String> {
        if let Some(shows) = shows() {
            return shows.ask(&clean(question), begin, false);
        }
        let mut err = io::stderr();
        let _ = write!(err, "{}", clean(question));
        if !begin.is_empty() {
            let _ = write!(err, "[{}] ", clean(begin));
        }
        let _ = err.flush();
        let mut answer = String::new();
        match io::stdin().lock().read_line(&mut answer) {
            Ok(0) | Err(_) => None,
            Ok(_) if answer.trim().is_empty() => Some(begin.to_owned()),
            Ok(_) => Some(answer),
        }
    }

    /// Asks first. With no one to ask, `--yes` alone lets it go on
    pub fn confirm(&self, question: &str) -> Result<bool> {
        if self.yes {
            return Ok(true);
        }
        let is_yes = |answer: &str| matches!(answer.trim().to_lowercase().as_str(), "y" | "yes");
        if shows().is_none() && !(io::stdin().is_terminal() && io::stderr().is_terminal()) {
            return Err(Failure::new(
                Exit::Usage,
                format!("{question} Not asked, no one is there: run it again with --yes"),
            ));
        }
        let answer = self.ask(&format!("{question} [y/N] "), "");
        Ok(answer.is_some_and(|a| is_yes(&a)))
    }
}

/// Columns under their heads. A `STATE` is colored
pub fn table(head: &[&str], rows: &[Vec<String>]) -> Vec<Row> {
    let rows: Vec<Vec<String>> = rows
        .iter()
        .map(|r| {
            r.iter()
                .map(|c| clean(c).replace(['\n', '\t'], " "))
                .collect()
        })
        .collect();
    let width = |i: usize| {
        rows.iter()
            .map(|r| r[i].chars().count())
            .chain([head[i].chars().count()])
            .max()
            .unwrap_or(0)
    };
    let widths: Vec<usize> = (0..head.len()).map(width).collect();
    let show = |cells: Vec<&str>, look: &dyn Fn(usize, &str) -> Look| {
        /* No spaces at the line's end */
        let last = cells.iter().rposition(|c| !c.is_empty()).unwrap_or(0);
        let mut line = Row::default();
        for (i, c) in cells.iter().enumerate().take(last + 1) {
            line = line.and(c, look(i, c));
            if i < last {
                line = line.and(" ".repeat(widths[i] - c.chars().count() + 2), Look::Plain);
            }
        }
        line
    };
    let mut shown = vec![show(head.to_vec(), &|_, _| Look::Head)];
    for row in &rows {
        shown.push(show(row.iter().map(String::as_str).collect(), &|i, c| {
            if head[i] == "STATE" {
                Look::of_state(c)
            } else {
                Look::Plain
            }
        }));
    }
    shown
}

/// Whether a change was asked for: it goes on to its end, and tells how it
/// ended, though no one reads what it prints
static CHANGING: AtomicBool = AtomicBool::new(false);

pub fn changing() {
    CHANGING.store(true, Ordering::Relaxed);
}

/// The changes asked for have ended: a long run goes on
pub fn changed() {
    CHANGING.store(false, Ordering::Relaxed);
}

/// No color goes to a file
fn is_colored() -> bool {
    look::on_stdout() && sheet::now().is_none()
}

/// Whoever reads it may have gone (`| head`): nothing is left to do then,
/// but for a change
fn write_out(text: &str) {
    if let Some(sheet) = sheet::now() {
        return sheet.put(text);
    }
    if let Some(shows) = shows() {
        return shows.show(text);
    }
    let _aside = busy::aside();
    let mut out = io::stdout().lock();
    let written = writeln!(out, "{text}").and_then(|()| out.flush());
    if written.is_err() && !CHANGING.load(Ordering::Relaxed) {
        std::process::exit(Exit::Done as i32);
    }
}

pub fn note(text: &str) {
    write_beside(&clean(text));
}

fn write_beside(text: &str) {
    match shows() {
        Some(shows) => shows.show(text),
        None => {
            let _aside = busy::aside();
            let _ = writeln!(io::stderr(), "{text}");
        }
    }
}

/// Without the control characters, and the escape sequences they begin
pub fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' if chars.peek() == Some(&'[') => {
                chars.next();
                while chars
                    .next_if(|c| !('\u{40}'..='\u{7e}').contains(c))
                    .is_some()
                {}
                chars.next();
            }
            '\n' | '\t' => out.push(c),
            c if c.is_control() => {}
            /* Those that turn the text's direction hide what is written */
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => {}
            c => out.push(c),
        }
    }
    out
}

/// On one line, so long at most
pub fn short(text: &str, most: usize) -> String {
    let text = text.replace('\n', " ");
    if text.chars().count() <= most {
        return text;
    }
    let cut: String = text.chars().take(most - 1).collect();
    format!("{}…", cut.trim_end())
}

/// `1.5 GB`
pub fn size(bytes: f64) -> String {
    let (mut v, mut unit) = (bytes, 0);
    while v.abs() >= 1024.0 && unit < 4 {
        v /= 1024.0;
        unit += 1;
    }
    let text = format!("{v:.1}");
    let text = text.strip_suffix(".0").unwrap_or(&text);
    format!("{text} {}", ["B", "KB", "MB", "GB", "TB"][unit])
}

/// A field's text; none, or not a text: empty
pub fn text(value: &Value, name: &str) -> String {
    match &value[name] {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

/// A text, or one by language: English, else the first
pub fn one_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Object(by) => by
            .get("en")
            .or_else(|| by.values().next())
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaves_no_command_to_the_terminal() {
        assert_eq!(clean("a\u{1b}[31mred\u{1b}[0m\u{7}b\r"), "aredb");
        assert_eq!(clean("\u{1b}]0;title\u{7}x"), "]0;titlex");
        assert_eq!(clean("şğı\nİ\t."), "şğı\nİ\t.");
    }
}
