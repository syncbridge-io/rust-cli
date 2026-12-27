use std::io::{self, BufRead, IsTerminal, Write};
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::Value;

use crate::error::{Exit, Failure, Result};
use crate::time;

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
        let _ = writeln!(io::stderr(), "{}", clean(text));
    }

    pub fn failure(&self, failure: &Failure) {
        if self.json {
            let _ = writeln!(io::stderr(), "{}", failure.to_json());
        } else {
            self.note(&failure.message);
        }
    }

    pub fn time(&self, value: &Value) -> String {
        value
            .as_str()
            .map(|t| time::shown(t, self.utc))
            .unwrap_or_default()
    }

    pub fn table(&self, head: &[&str], rows: &[Vec<String>]) {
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
        let show = |cells: Vec<&str>| {
            let line: Vec<String> = cells
                .iter()
                .zip(&widths)
                .map(|(c, w)| format!("{c}{}", " ".repeat(w - c.chars().count())))
                .collect();
            write_out(line.join("  ").trim_end());
        };
        show(head.to_vec());
        for row in &rows {
            show(row.iter().map(String::as_str).collect());
        }
    }

    /// `Name:  value`, those that have one
    pub fn fields(&self, fields: &[(&str, String)]) {
        for (name, value) in fields.iter().filter(|(_, v)| !v.is_empty()) {
            self.line(&format!("{:<13}{value}", format!("{name}:")));
        }
    }

    /// Asks first. With no one to ask, `--yes` alone lets it go on
    pub fn confirm(&self, question: &str) -> Result<bool> {
        if self.yes {
            return Ok(true);
        }
        if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
            return Err(Failure::new(
                Exit::Usage,
                format!("{question} Not asked, no one is there: run it again with --yes"),
            ));
        }
        let mut err = io::stderr();
        let _ = write!(err, "{} [y/N] ", clean(question));
        let _ = err.flush();
        let mut answer = String::new();
        let _ = io::stdin().lock().read_line(&mut answer);
        Ok(matches!(answer.trim().to_lowercase().as_str(), "y" | "yes"))
    }
}

/// Whether a change was asked for: it goes on to its end, and tells how it
/// ended, though no one reads what it prints
static CHANGING: AtomicBool = AtomicBool::new(false);

pub fn changing() {
    CHANGING.store(true, Ordering::Relaxed);
}

/// Whoever reads it may have gone (`| head`): nothing is left to do then,
/// but for a change
fn write_out(text: &str) {
    let mut out = io::stdout().lock();
    let written = writeln!(out, "{text}").and_then(|()| out.flush());
    if written.is_err() && !CHANGING.load(Ordering::Relaxed) {
        std::process::exit(Exit::Done as i32);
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

/// A field's text; none, or not a text: empty
pub fn text(value: &Value, name: &str) -> String {
    match &value[name] {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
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
