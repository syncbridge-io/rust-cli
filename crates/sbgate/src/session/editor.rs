//! The line being typed
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_width::UnicodeWidthChar;

/// What a key asks for that the line cannot do itself
#[derive(Debug, PartialEq, Eq)]
pub enum Did {
    /// The line may have changed
    Edited,
    Enter,
    Complete,
    Clear,
    /// Ctrl-C
    Interrupt,
    /// Ctrl-D on an empty line
    End,
}

#[derive(Default)]
pub struct Editor {
    text: String,
    /// In bytes, at a character's edge
    at: usize,
    history: Vec<String>,
    /// Which of the history is shown, and the line typed before it
    past: Option<(usize, String)>,
    cut: String,
}

impl Editor {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn at(&self) -> usize {
        self.at
    }

    pub fn set(&mut self, text: &str) {
        self.text = one_line(text);
        self.at = self.text.len();
        self.past = None;
    }

    pub fn take(&mut self) -> String {
        (self.at, self.past) = (0, None);
        std::mem::take(&mut self.text)
    }

    pub fn remember(&mut self, line: &str) {
        if self.history.last().is_none_or(|l| l != line) {
            self.history.push(line.to_owned());
        }
    }

    pub fn forget(&mut self) {
        self.history.clear();
        self.past = None;
    }

    /// In place of what is before the cursor from `from` on
    pub fn put(&mut self, from: usize, text: &str) {
        let text = one_line(text);
        self.text.replace_range(from..self.at, &text);
        self.at = from + text.len();
        self.past = None;
    }

    /// As one line, whatever is pasted: none of it runs by itself
    pub fn paste(&mut self, text: &str) {
        self.put(self.at, text.trim_end_matches(['\r', '\n']));
    }

    pub fn key(&mut self, key: KeyEvent) -> Did {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Enter => return Did::Enter,
            KeyCode::Tab => return Did::Complete,
            /* Both at once are AltGr on Windows, which types a character */
            KeyCode::Char(c) if control && !alt => return self.controlled(c),
            KeyCode::Char(c) if alt && !control => match c.to_ascii_lowercase() {
                'b' => self.at = self.word_before(),
                'f' => self.at = self.word_after(),
                'd' => self.cut_out(self.at, self.word_after()),
                _ => {}
            },
            KeyCode::Char(c) => self.put(self.at, c.encode_utf8(&mut [0; 4])),
            KeyCode::Backspace if control || alt => self.cut_out(self.word_before(), self.at),
            KeyCode::Backspace => self.remove(self.before(), self.at),
            KeyCode::Delete => self.remove(self.at, self.after()),
            KeyCode::Left if control || alt => self.at = self.word_before(),
            KeyCode::Right if control || alt => self.at = self.word_after(),
            KeyCode::Left => self.at = self.before(),
            KeyCode::Right => self.at = self.after(),
            KeyCode::Home => self.at = 0,
            KeyCode::End => self.at = self.text.len(),
            KeyCode::Up => self.go_back(""),
            KeyCode::Down => self.go_forth(),
            _ => {}
        }
        Did::Edited
    }

    fn controlled(&mut self, c: char) -> Did {
        match c.to_ascii_lowercase() {
            'c' => return Did::Interrupt,
            'd' if self.text.is_empty() => return Did::End,
            'd' => self.remove(self.at, self.after()),
            'j' | 'm' => return Did::Enter,
            'i' => return Did::Complete,
            'l' => return Did::Clear,
            'a' => self.at = 0,
            'e' => self.at = self.text.len(),
            'b' => self.at = self.before(),
            'f' => self.at = self.after(),
            'h' => self.remove(self.before(), self.at),
            'w' => self.cut_out(self.word_before(), self.at),
            'u' => self.cut_out(0, self.at),
            'k' => self.cut_out(self.at, self.text.len()),
            'y' => self.put(self.at, &self.cut.clone()),
            'p' => self.go_back(""),
            'n' => self.go_forth(),
            /* The last one with what is typed in it, then the one before */
            'r' => {
                let typed = match &self.past {
                    Some((_, typed)) => typed.clone(),
                    None => self.text.clone(),
                };
                self.go_back(&typed);
            }
            _ => {}
        }
        Did::Edited
    }

    fn before(&self) -> usize {
        let mut found = self.text[..self.at].char_indices().rev();
        /* What has no width of its own goes with the one before it */
        let found = found.find(|(_, c)| c.width().unwrap_or(0) > 0);
        found.map_or(0, |(at, _)| at)
    }

    fn after(&self) -> usize {
        let mut found = self.text[self.at..].char_indices().skip(1);
        let found = found.find(|(_, c)| c.width().unwrap_or(0) > 0);
        found.map_or(self.text.len(), |(at, _)| self.at + at)
    }

    fn word_before(&self) -> usize {
        let text = self.text[..self.at].trim_end();
        text.rfind(char::is_whitespace).map_or(0, |at| {
            at + text[at..].chars().next().map_or(0, char::len_utf8)
        })
    }

    fn word_after(&self) -> usize {
        let rest = &self.text[self.at..];
        let begin = rest.len() - rest.trim_start().len();
        let end = rest[begin..].find(char::is_whitespace);
        self.at + end.map_or(rest.len(), |end| begin + end)
    }

    fn remove(&mut self, from: usize, to: usize) {
        self.text.replace_range(from..to, "");
        (self.at, self.past) = (from, None);
    }

    fn cut_out(&mut self, from: usize, to: usize) {
        if from < to {
            self.cut = self.text[from..to].to_owned();
            self.remove(from, to);
        }
    }

    fn go_back(&mut self, with: &str) {
        let (from, typed) = match self.past.take() {
            Some(past) => past,
            None => (self.history.len(), self.text.clone()),
        };
        let found = self.history[..from].iter().rposition(|l| l.contains(with));
        if let Some(found) = found {
            self.text = self.history[found].clone();
            self.at = self.text.len();
        }
        if found.is_some() || from < self.history.len() {
            self.past = Some((found.unwrap_or(from), typed));
        }
    }

    fn go_forth(&mut self) {
        let Some((from, typed)) = self.past.take() else {
            return;
        };
        self.text = match self.history.get(from + 1) {
            Some(next) => {
                let next = next.clone();
                self.past = Some((from + 1, typed));
                next
            }
            None => typed,
        };
        self.at = self.text.len();
    }
}

fn one_line(text: &str) -> String {
    let text = text.replace("\r\n", " ").replace(['\r', '\n', '\t'], " ");
    text.chars().filter(|c| !c.is_control()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(editor: &mut Editor, keys: &str) {
        for key in keys.split(' ') {
            let (mut code, mut with) = (key, KeyModifiers::NONE);
            for (name, one) in [("C-", KeyModifiers::CONTROL), ("A-", KeyModifiers::ALT)] {
                if let Some(rest) = code.strip_prefix(name) {
                    (code, with) = (rest, with | one);
                }
            }
            let code = match code {
                "left" => KeyCode::Left,
                "right" => KeyCode::Right,
                "up" => KeyCode::Up,
                "down" => KeyCode::Down,
                "back" => KeyCode::Backspace,
                "space" => KeyCode::Char(' '),
                one => KeyCode::Char(one.chars().next().unwrap()),
            };
            assert_eq!(editor.key(KeyEvent::new(code, with)), Did::Edited, "{key}");
        }
    }

    #[test]
    fn edits_a_line() {
        let mut e = Editor::default();
        press(&mut e, "ş ğ left ı right back");
        assert_eq!((e.text(), e.at()), ("şı", 4));
        e.set("worker stop lab");
        press(&mut e, "C-w C-w s A-b A-b C-k C-y C-y C-a x");
        assert_eq!(e.text(), "xworker sworker s");
        /* AltGr */
        e.set("a");
        press(&mut e, "C-A-@");
        assert_eq!(e.text(), "a@");
        /* A letter and its mark go together */
        e.set("e\u{301}x");
        press(&mut e, "left back");
        assert_eq!(e.text(), "x");
        press(&mut e, "C-e C-u C-u");
        assert_eq!(e.text(), "");
    }

    #[test]
    fn runs_nothing_that_is_pasted() {
        let mut e = Editor::default();
        e.paste("worker stop a\r\nworker stop b\x1b[31m\n");
        assert_eq!(e.text(), "worker stop a worker stop b[31m");
    }

    #[test]
    fn goes_through_what_was_typed() {
        let mut e = Editor::default();
        for line in ["log show a", "workers list", "workers list", "log show b"] {
            e.remember(line);
        }
        e.set("lo");
        press(&mut e, "up up");
        assert_eq!(e.text(), "workers list");
        press(&mut e, "up up up");
        assert_eq!(e.text(), "log show a");
        press(&mut e, "down down down");
        assert_eq!(e.text(), "lo");
        press(&mut e, "down");
        e.set("show");
        press(&mut e, "C-r");
        assert_eq!(e.text(), "log show b");
        press(&mut e, "C-r C-r");
        assert_eq!(e.text(), "log show a");
        /* One changed is a new line */
        press(&mut e, "x down");
        assert_eq!(e.text(), "log show ax");
    }
}
