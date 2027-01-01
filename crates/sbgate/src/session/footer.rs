//! What stands at the bottom of the screen: under the command line, and as it
//! is under what takes the whole screen. Where one is, what goes on beside,
//! and what may be typed or pressed, each as `key: what it does`
use jiff::SignedDuration;
use unicode_width::UnicodeWidthStr;

use super::Session;
use crate::signin::{Notice, shown};
use sbcommon::look::{Look, Row};

const PANEL: usize = 58;
/// The least rows a terminal has for lines around what is typed
const RULED: usize = 12;
/// A row in so many tells where one is and what goes on
const TOLD: usize = 4;
/// The least of a name that still tells whose it is
const NAMED: usize = 12;

#[derive(Default)]
pub struct Status {
    name: String,
    connected: bool,
    workers: usize,
    run: usize,
    beside: Vec<Beside>,
}

/// What goes on beside, and the command that stops it
struct Beside {
    what: String,
    stop: &'static str,
}

impl Session {
    pub fn status(&self) -> Status {
        let follows = self.followed().map(|name| Beside {
            what: format!("Live log of {name}"),
            stop: "live off",
        });
        let awake = self.console.as_ref().and_then(|c| c.awake());
        let awake = awake.map(|until| Beside {
            what: format!("Sign-in held until {}", shown(&self.out, until)),
            stop: "awake off",
        });
        let workers = self.live.named();
        Status {
            name: self.name.clone(),
            connected: self.live.connected(),
            workers: workers.len(),
            run: workers.iter().filter(|w| w.runs).count(),
            beside: follows.into_iter().chain(awake).collect(),
        }
    }

    /// Under what takes the whole screen, as it was under the command line
    pub fn foot(&self, width: usize, height: usize) -> Vec<Row> {
        let notice = self.console.as_ref().and_then(|c| c.notice());
        foot(notice, &self.status(), width, height)
    }
}

fn foot(notice: Option<Notice>, status: &Status, width: usize, height: usize) -> Vec<Row> {
    let mut rows = match notice {
        Some(notice) if height >= RULED => panel(notice, width),
        Some(notice) => {
            let (what, then) = warning_of(notice);
            let told = Row::of(format!("{what}. {then}"), Look::Warning);
            vec![shortened(told, width.saturating_sub(1))]
        }
        None => vec![],
    };
    rows.extend(rule(width, height));
    rows.extend(status.rows(width, height, false));
    rows
}

pub fn rule(width: usize, height: usize) -> Option<Row> {
    let edge = || "─".repeat(width.saturating_sub(1));
    (height >= RULED).then(|| Row::of(edge(), Look::Dim))
}

/// What may be typed or pressed, in one color everywhere
pub fn legend(keys: &[(&str, &str)]) -> Row {
    let mut row = Row::default();
    for (n, (key, does)) in keys.iter().enumerate() {
        let gap = if n > 0 { "   " } else { "" };
        row = row.and(gap, Look::Plain).and(key, Look::Info);
        row = row.and(format!(": {does}"), Look::Dim);
    }
    row
}

impl Status {
    /// Where one is, then a row for each thing that goes on. In a low terminal
    /// fewer. What is to be typed is told only where one types
    pub fn rows(&self, width: usize, height: usize, typed: bool) -> Vec<Row> {
        let room = width.saturating_sub(1);
        let beside = self.beside.iter().map(|b| b.row(room, typed));
        let rows = std::iter::once(self.host(room, typed)).chain(beside);
        rows.take(height / TOLD).collect()
    }

    /// In a narrow terminal the least needed goes first; the host's own name,
    /// without what it is in, stays to the last
    fn host(&self, room: usize, typed: bool) -> Row {
        let (within, own) = match self.name.rfind('/') {
            Some(at) => self.name.split_at(at + 1),
            None => ("", self.name.as_str()),
        };
        let whole = self.told(within, own, true);
        let help = legend(&[("help", "commands"), ("Tab", "complete")]);
        let left = room.saturating_sub(whole.plain().width() + help.plain().width());
        if typed && left >= 4 {
            return whole.and(" ".repeat(left), Look::Plain).with(help);
        }
        let short = if within.is_empty() { "" } else { "…/" };
        let narrower = [
            whole,
            self.told(short, own, true),
            self.told(short, own, false),
        ];
        let [.., last] = &narrower;
        let fits = narrower.iter().find(|r| r.plain().width() <= room);
        shortened(fits.unwrap_or(last).clone(), room)
    }

    fn told(&self, within: &str, own: &str, counts: bool) -> Row {
        let look = if self.connected {
            Look::Ok
        } else {
            Look::Warning
        };
        let row = Row::of("● ", look)
            .and(within, Look::Dim)
            .and(own, Look::Head);
        let s = if self.workers == 1 { "" } else { "s" };
        let told = match (self.workers, self.run) {
            _ if !self.connected => {
                let row = row.and(" · ", Look::Dim);
                return row.and("reconnecting", Look::Warning);
            }
            _ if !counts => return row,
            (0, _) => "no workers".to_owned(),
            (all, run) if all == run => format!("{all} worker{s} running"),
            (all, run) => format!("{run} of {all} worker{s} running"),
        };
        row.and(" · ", Look::Dim).and(told, Look::Plain)
    }
}

impl Beside {
    /// The name is cut before what stops it is
    fn row(&self, room: usize, typed: bool) -> Row {
        let what = Row::of(format!("  {}", self.what), Look::Plain);
        let stop = Row::of("   ", Look::Plain).with(legend(&[(self.stop, "stop")]));
        let left = room.saturating_sub(stop.plain().width());
        if !typed || left < NAMED {
            return shortened(what, room);
        }
        shortened(what, left).with(stop)
    }
}

fn left_of(left: SignedDuration) -> String {
    let seconds = left.as_secs().max(0);
    match seconds / 60 {
        0 => format!("{seconds} s"),
        minutes => format!("{minutes} min {} s", seconds % 60),
    }
}

fn warning_of(notice: Notice) -> (String, &'static str) {
    match notice {
        Notice::Unused(left) => (
            format!("Your sign-in ends in {}: nothing was done", left_of(left)),
            "Any key goes on",
        ),
        Notice::Limit(left) => (
            format!("Your sign-in ends in {}, whatever is done", left_of(left)),
            "`login` makes a new one",
        ),
        Notice::Untold(left) => (
            format!("Console is not reached. Sign-in ends in {}", left_of(left)),
            "It is put off once Console answers",
        ),
        Notice::Ended => (
            "Your sign-in to Console has ended".into(),
            "Type `login` to go on",
        ),
    }
}

pub fn panel(notice: Notice, width: usize) -> Vec<Row> {
    let inner = PANEL.min(width.saturating_sub(5));
    let look = if notice == Notice::Ended {
        Look::Error
    } else {
        Look::Warning
    };
    let line = |text: &str| {
        let text = Row::of(text, Look::Plain).cut(inner);
        let left = inner - text.plain().width();
        let mut row = Row::of("│ ", look);
        row.0.extend(text.0);
        row.and(" ".repeat(left), Look::Plain).and(" │", look)
    };
    let edge = "─".repeat(inner + 2);
    let (what, then) = warning_of(notice);
    vec![
        Row::of(format!("╭{edge}╮"), look),
        line(&what),
        line(then),
        Row::of(format!("╰{edge}╯"), look),
    ]
}

pub fn shortened(row: Row, width: usize) -> Row {
    if row.plain().width() <= width {
        return row;
    }
    row.cut(width.saturating_sub(3)).and("...", Look::Dim)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(beside: &[(&str, &'static str)]) -> Status {
        let beside = beside.iter().map(|(what, stop)| Beside {
            what: (*what).to_owned(),
            stop,
        });
        Status {
            name: "acme/north/lab-1".into(),
            connected: true,
            workers: 2,
            run: 1,
            beside: beside.collect(),
        }
    }

    fn plain(rows: &[Row]) -> Vec<String> {
        rows.iter().map(Row::plain).collect()
    }

    #[test]
    fn tells_where_one_is() {
        let told = |width| plain(&status(&[]).rows(width, 24, true)).join("|");
        let whole = "● acme/north/lab-1 · 1 of 2 workers running";
        assert_eq!(
            told(80),
            format!("{whole:49}help: commands   Tab: complete")
        );
        assert_eq!(told(50), whole);
        assert_eq!(told(40), "● …/lab-1 · 1 of 2 workers running");
        assert_eq!(told(20), "● …/lab-1");
        assert_eq!(told(8), "● …/...");
        let counts = |workers, run| {
            let status = Status {
                workers,
                run,
                ..status(&[])
            };
            let row = status.host(60, false).plain();
            row.rsplit(" · ").next().unwrap_or_default().to_owned()
        };
        assert_eq!(counts(0, 0), "no workers");
        assert_eq!(counts(1, 1), "1 worker running");
        assert_eq!(counts(3, 3), "3 workers running");
        let lost = Status {
            connected: false,
            ..status(&[])
        };
        assert_eq!(
            lost.host(39, true).plain(),
            "● acme/north/lab-1 · reconnecting"
        );
    }

    #[test]
    fn tells_what_goes_on_and_how_to_stop_it() {
        let both = [
            ("Live log of hl7-router", "live off"),
            ("Sign-in held until 14:30", "awake off"),
        ];
        let told = |width, height, typed| plain(&status(&both).rows(width, height, typed));
        assert_eq!(
            told(60, 24, true)[1..],
            [
                "  Live log of hl7-router   live off: stop",
                "  Sign-in held until 14:30   awake off: stop",
            ]
        );
        /* What stops it stays, and is not told where it cannot be typed */
        assert_eq!(
            told(40, 24, true)[1],
            "  Live log of hl7-r...   live off: stop"
        );
        assert_eq!(told(60, 24, false)[1], "  Live log of hl7-router");
        assert_eq!([3, 4, 8, 12].map(|h| told(60, h, true).len()), [0, 1, 2, 3]);
    }

    #[test]
    fn stays_under_the_whole_screen() {
        let told = |notice, width, height| {
            let status = status(&[("Live log of hl7", "live off")]);
            plain(&foot(notice, &status, width, height))
        };
        assert_eq!(
            told(None, 60, 24),
            [
                "─".repeat(59).as_str(),
                "● acme/north/lab-1 · 1 of 2 workers running",
                "  Live log of hl7",
            ]
        );
        assert_eq!(told(None, 40, 6), ["● …/lab-1 · 1 of 2 workers running"]);
        let ends = Some(Notice::Unused(SignedDuration::from_secs(252)));
        let warned = told(ends, 60, 24);
        assert_eq!(warned.len(), 7);
        assert!(warned[1].contains("ends in 4 min 12 s"), "{warned:?}");
        assert!(told(ends, 80, 6)[0].starts_with("Your sign-in ends in 4 min 12 s"));
        assert_eq!(left_of(SignedDuration::from_secs(59)), "59 s");
        assert!(warning_of(Notice::Ended).1.contains("login"));
    }
}
