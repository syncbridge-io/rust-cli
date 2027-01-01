//! That something goes on, where nothing is told for a while: a mark that
//! turns, and the time it takes. For a person at a terminal alone, and never
//! in what is answered. Where a screen stands (`Shows`), that one tells it
use std::io::{self, IsTerminal, Write};
use std::sync::{Mutex, MutexGuard, Once};
use std::time::{Duration, Instant};

use crate::look::{self, Look, Row};
use crate::output::shows;

/// What ends sooner needs no telling
pub const SOON: Duration = Duration::from_millis(300);
const TURN: Duration = Duration::from_millis(100);
/// One request after another is one thing that goes on
const GAP: Duration = Duration::from_millis(100);

/// Not every font of Windows has the dots
const TURNS: &[char] = if cfg!(windows) {
    &['|', '/', '-', '\\']
} else {
    &['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏']
};

/// The mark as it is after so long
pub fn mark(gone: Duration) -> char {
    TURNS[(gone.as_millis() / TURN.as_millis()) as usize % TURNS.len()]
}

/// `3 s`, `2 min 5 s`; nothing before the first second is over
pub fn so_far(gone: Duration) -> String {
    match gone.as_secs() {
        0 => String::new(),
        s if s < 60 => format!("{s} s"),
        s => format!("{} min {} s", s / 60, s % 60),
    }
}

struct Now {
    /// How many wait, one within another
    waits: usize,
    since: Option<Instant>,
    ended: Option<Instant>,
    shown: bool,
}

static NOW: Mutex<Now> = Mutex::new(Now {
    waits: 0,
    since: None,
    ended: None,
    shown: false,
});
static TURNING: Once = Once::new();

fn now() -> MutexGuard<'static, Now> {
    NOW.lock().unwrap_or_else(|e| e.into_inner())
}

impl Now {
    fn begin(&mut self, at: Instant) {
        self.waits += 1;
        if self.waits == 1 {
            let goes_on = self.ended.is_some_and(|e| at.duration_since(e) < GAP);
            if !goes_on || self.since.is_none() {
                self.since = Some(at);
            }
        }
    }

    fn end(&mut self, at: Instant) {
        self.waits = self.waits.saturating_sub(1);
        self.ended = Some(at);
    }

    /// What is to be seen now, if anything
    fn row(&self, at: Instant) -> Option<Row> {
        let gone = at.duration_since(self.since?);
        if self.waits == 0 || gone < SOON {
            return None;
        }
        let time = so_far(gone);
        let gap = if time.is_empty() { "" } else { " · " };
        Some(
            Row::of(mark(gone).to_string(), Look::Info)
                .and(format!(" Waiting{gap}{time}"), Look::Dim),
        )
    }

    fn paint(&mut self) {
        if let Some(row) = self.row(Instant::now()).filter(|_| shows().is_none()) {
            let mut err = io::stderr().lock();
            let _ = write!(err, "\r{}\x1b[K", row.shown(look::on_stderr()));
            let _ = err.flush();
            self.shown = true;
        }
    }

    fn erase(&mut self) {
        if std::mem::take(&mut self.shown) {
            let mut err = io::stderr().lock();
            let _ = write!(err, "\r\x1b[K");
            let _ = err.flush();
        }
    }
}

/// Goes on until it is dropped
pub struct Busy(());

/// None where no person sees it. What a thread beside does is its own: the
/// person may be typing meanwhile
pub fn begin() -> Option<Busy> {
    let is_main = std::thread::current().name() == Some("main");
    if !is_main || shows().is_some() || !io::stderr().is_terminal() || !look::reads_codes() {
        return None;
    }
    let mut state = now();
    state.begin(Instant::now());
    state.paint();
    TURNING.call_once(|| {
        std::thread::spawn(|| {
            loop {
                std::thread::sleep(TURN);
                now().paint();
            }
        });
    });
    Some(Busy(()))
}

impl Drop for Busy {
    fn drop(&mut self) {
        let mut state = now();
        state.end(Instant::now());
        state.erase();
    }
}

/// The line is another's to write on, for as long as this is held. What it
/// tells is a sign of life: the time begins anew
pub(crate) struct Aside(MutexGuard<'static, Now>);

pub(crate) fn aside() -> Aside {
    let mut state = now();
    state.erase();
    Aside(state)
}

impl Drop for Aside {
    fn drop(&mut self) {
        self.0.since = Some(Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_what_takes_long_alone() {
        let ms = Duration::from_millis;
        let at = Instant::now();
        let mut now = Now {
            waits: 0,
            since: None,
            ended: None,
            shown: false,
        };
        let told = |now: &Now, after: u64| now.row(at + ms(after)).map(|r| r.plain());
        assert_eq!(told(&now, 5000), None);
        now.begin(at);
        assert_eq!(told(&now, 200), None);
        assert_eq!(
            told(&now, 400).unwrap(),
            format!("{} Waiting", mark(ms(400)))
        );
        assert!(told(&now, 3100).unwrap().ends_with("Waiting · 3 s"));
        /* One within another ends nothing */
        now.begin(at + ms(3200));
        now.end(at + ms(3300));
        assert!(told(&now, 4100).unwrap().ends_with("4 s"));
        now.end(at + ms(4200));
        assert_eq!(told(&now, 4300), None);
        /* The next request is of the same, one after a while is not */
        now.begin(at + ms(4250));
        assert!(told(&now, 5000).unwrap().ends_with("5 s"));
        now.end(at + ms(5000));
        now.begin(at + ms(9000));
        assert_eq!(told(&now, 9100), None);
    }

    #[test]
    fn turns_and_counts() {
        let ms = Duration::from_millis;
        assert_ne!(mark(ms(0)), mark(ms(100)));
        assert_eq!(mark(ms(0)), mark(TURN * TURNS.len() as u32));
        assert_eq!(
            [900, 1000, 59_999, 125_000].map(|t| so_far(ms(t))),
            ["", "1 s", "59 s", "2 min 5 s"]
        );
    }
}
