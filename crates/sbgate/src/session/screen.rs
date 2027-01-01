//! What a person has before them: the command line at the bottom, always there
//! to be typed on, a panel over it when the sign-in is about to end. The
//! commands run on a thread beside
use std::collections::VecDeque;
use std::io;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, TryRecvError};
use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, poll, read};
use unicode_width::UnicodeWidthStr;

use super::editor::{Did, Editor};
use super::footer::{Status, legend, panel, rule, shortened};
use super::history::History;
use super::prompt::{Assistant, Next, alike, called};
use super::terminal::{self, Block, Question, Terminal};
use super::{INTERRUPTED, Session, Taken, Then, end_now};
use crate::signin::Notice;
use sbcommon::busy;
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::look::{Look, Row};
use sbcommon::pace::paced;
use sbcommon::update::News;

/// How often it is looked at what changed beside
const TURN: Duration = Duration::from_millis(50);
/// No hand is this quick after an Enter. A paste is, though not at once
const PASTED: Duration = Duration::from_millis(20);
/// How often it is read what was heard of a newer sbgate
const HEARS: Duration = Duration::from_secs(30);
/// Of what Tab finds
const LISTED: usize = 8;
/// Of what is offered while one types
const OFFERED: usize = 6;

/// What is on the bottom rows, beside the line itself
#[derive(Default)]
struct Around {
    notice: Option<Notice>,
    /// That this sbgate is not safe
    states: Vec<Row>,
    status: Status,
    runs: Option<Runs>,
    found: Vec<String>,
    offers: Vec<Row>,
}

/// The command that runs
#[derive(Clone)]
struct Runs {
    what: String,
    since: Instant,
    /// Typed after it, and not begun yet
    waiting: usize,
    /// Told to stop, and not over yet
    stops: bool,
}

impl Runs {
    /// None before it takes long enough to wonder
    fn row(&self, now: Instant, room: usize) -> Option<Row> {
        let gone = now.duration_since(self.since);
        if gone < busy::SOON {
            return None;
        }
        let mut told = vec![busy::so_far(gone)];
        if self.stops {
            told.push("stopping".into());
        }
        if self.waiting > 0 {
            told.push(format!("{} more to run", self.waiting));
        }
        told.retain(|t| !t.is_empty());
        let mut row = Row::of(busy::mark(gone).to_string(), Look::Info)
            .and(format!(" {}", self.what), Look::Plain);
        for t in told {
            row = row.and(format!(" · {t}"), Look::Dim);
        }
        let key = if self.stops {
            ("Ctrl-C again", "leave sbgate")
        } else {
            ("Ctrl-C", "stop")
        };
        let key = legend(&[key]);
        let whole = row.plain().width() + 3 + key.plain().width();
        if whole <= room {
            row = row.and("   ", Look::Plain).with(key);
        }
        Some(shortened(row, room))
    }
}

/// In as many columns as there is room for
fn in_columns(found: &[String], width: usize) -> Vec<Row> {
    let wide = found.iter().map(|f| f.width()).max().unwrap_or(0) + 2;
    let columns = (width.saturating_sub(1) / wide).max(1);
    let high = found.len().div_ceil(columns);
    let mut rows: Vec<Row> = (0..high.min(LISTED))
        .map(|n| {
            let cells = found.iter().skip(n).step_by(high);
            let row = cells.fold(Row::default(), |row, f| {
                let left = wide - f.width();
                row.and(f, Look::Plain).and(" ".repeat(left), Look::Plain)
            });
            row.trimmed()
        })
        .collect();
    if high > LISTED {
        rows.push(Row::of("... and more: type on, then Tab", Look::Dim));
    }
    rows
}

/// Each on its row, with what it does. In a low terminal fewer, for what was
/// told to stay in sight
fn offered(found: &[Next], width: usize, height: usize) -> Vec<Row> {
    let most = OFFERED.min(height / 4);
    if most == 0 {
        return vec![];
    }
    let shown = &found[..found.len().min(most)];
    let wide = shown.iter().map(|n| n.shown.width()).max().unwrap_or(0);
    let mut rows: Vec<Row> = shown
        .iter()
        .map(|n| {
            let left = " ".repeat(wide - n.shown.width() + 3);
            let look = if n.about.is_empty() {
                Look::Plain
            } else {
                Look::Info
            };
            let row = Row::of("  ", Look::Plain).and(&n.shown, look);
            let row = row.and(left, Look::Plain).and(&n.about, Look::Dim);
            shortened(row.trimmed(), width.saturating_sub(1))
        })
        .collect();
    if found.len() > most {
        let more = format!("  ... and {} more", found.len() - most);
        rows.push(Row::of(more, Look::Dim));
    }
    rows
}

/// In rows no wider than that, cut between words
fn wrapped(line: Row, width: usize) -> Vec<Row> {
    if line.plain().width() <= width {
        return vec![line];
    }
    let look = line.0.first().map_or(Look::Plain, |(_, look)| *look);
    let mut rows = vec![String::new()];
    for word in line.plain().split_inclusive(' ') {
        let last = rows.last().map_or(0, |r| r.width());
        if last > 0 && last + word.trim_end().width() > width {
            rows.push(String::new());
        }
        if let Some(last) = rows.last_mut() {
            last.push_str(word);
        }
    }
    rows.iter().map(|r| Row::of(r, look)).collect()
}

/// The part of a line that fits, where the cursor is in it
fn window(line: Row, at: usize, room: usize) -> (Row, usize) {
    let text = line.plain();
    let before = text[..at].width();
    if text.width() < room || before < room {
        return (line, before);
    }
    /* The cursor at the end of it */
    let mut over = before + 1 - room;
    let mut out = Row::default();
    let mut dropped = 0;
    for (text, look) in line.0 {
        let mut kept = String::new();
        for c in text.chars() {
            let wide = c.to_string().width();
            if over > 0 {
                over = over.saturating_sub(wide);
                dropped += wide;
            } else {
                kept.push(c);
            }
        }
        out.0.push((kept, look));
    }
    (out, before - dropped)
}

fn block(
    around: &Around,
    ask: Row,
    line: Row,
    at: usize,
    (width, height): (usize, usize),
) -> Block {
    let rule = rule(width, height);
    let mut rows = around.notice.map(|n| panel(n, width)).unwrap_or_default();
    rows.extend(in_columns(&around.found, width));
    rows.extend(around.offers.iter().cloned());
    rows.extend(around.states.iter().cloned());
    /* What is typed comes first where there is little room */
    let runs = around.runs.as_ref().filter(|_| height > 3);
    rows.extend(runs.and_then(|r| r.row(Instant::now(), width.saturating_sub(1))));
    rows.extend(rule.clone());
    /* A long question goes on over some rows, the answer after the last */
    let mut asks = wrapped(ask, width.saturating_sub(12).max(8));
    let ask = asks.pop().unwrap_or_default();
    rows.extend(asks);
    let begin = ask.plain().width();
    let (line, column) = window(line, at, width.saturating_sub(begin + 1).max(4));
    let mut last = ask;
    last.0.extend(line.0);
    let cursor = (rows.len(), begin + column);
    rows.push(last);
    rows.extend(rule);
    rows.extend(around.status.rows(width, height, true));
    Block { rows, cursor }
}

struct Screen<'a> {
    session: &'a Session,
    terminal: &'a Terminal,
    assistant: &'a Assistant,
    line: Editor,
    history: History,
    /// Whether one types: a line taken from before is offered nothing
    types: bool,
    around: Around,
    /// Asked by the command that runs, and what is typed for it
    question: Option<(Question, Editor)>,
    /// Typed while another runs
    waiting: VecDeque<String>,
    /// Read, and not heeded yet
    ahead: VecDeque<Event>,
    /// This sbgate is to be left at once
    unsafe_now: Option<Row>,
    hears_at: Option<Instant>,
}

impl Session {
    pub fn on_screen(&self) -> Result<Exit> {
        let failed = |e: io::Error| Failure::failed(format!("The screen could not be used: {e}"));
        let terminal = Terminal::begin().map_err(failed)?;
        let assistant = self.assistant();
        let history = History::open();
        let mut line = Editor::default();
        for typed in history.lines() {
            line.remember(&typed);
        }
        let mut screen = Screen {
            session: self,
            terminal: &terminal,
            assistant: &assistant,
            line,
            history,
            types: false,
            around: Around::default(),
            question: None,
            waiting: VecDeque::new(),
            ahead: VecDeque::new(),
            unsafe_now: None,
            hears_at: None,
        };
        let ended = screen.run();
        self.follow_no_more();
        terminal::restore();
        ended.map_err(failed)?
    }
}

impl Screen<'_> {
    /// Until it is left; what goes wrong with the terminal beside it
    fn run(&mut self) -> io::Result<Result<Exit>> {
        let (send, lines) = mpsc::channel::<String>();
        let (tell, ended) = mpsc::channel();
        let session = self.session.clone();
        std::thread::spawn(move || {
            for line in lines {
                let taken = session.take(&line);
                if tell.send((line, taken)).is_err() {
                    return;
                }
            }
        });
        let mut runs = false;
        loop {
            self.terminal.lend_if_asked()?;
            loop {
                let (line, taken): (String, Taken) = match ended.try_recv() {
                    Ok(told) => told,
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        return Ok(Err(Failure::failed("The commands run no more")));
                    }
                };
                runs = false;
                self.around.runs = None;
                self.assistant.forget();
                if taken.kept && !matches!(taken.ended, Ok(Then::Forget)) {
                    self.line.remember(&line);
                    self.history.add(&line, taken.exit);
                }
                match taken.ended {
                    Ok(Then::Leave) => return Ok(Ok(Exit::Done)),
                    Ok(Then::GoOn) => {}
                    Ok(Then::Forget) => self.line.forget(),
                    Err(e) => return Ok(Err(e)),
                }
            }
            if self.terminal.is_resized() {
                self.terminal.resized()?;
            }
            if !runs && let Some(line) = self.waiting.pop_front() {
                INTERRUPTED.store(false, Ordering::Relaxed);
                runs = true;
                self.around.runs = Some(Runs {
                    what: called(&self.assistant.commands, &line),
                    since: Instant::now(),
                    waiting: 0,
                    stops: false,
                });
                let _ = send.send(line);
            }
            if self.question.is_none() {
                let asked = self.terminal.question();
                self.question = asked.map(|q| {
                    let mut line = Editor::default();
                    line.set(&q.begin);
                    (q, line)
                });
            }
            self.look_around();
            self.draw()?;
            if self.ahead.is_empty() && !poll(TURN)? {
                continue;
            }
            /* All that has come, then drawn once */
            loop {
                let event = match self.ahead.pop_front() {
                    Some(event) => event,
                    None => read()?,
                };
                match event {
                    Event::Key(key) if key.kind != KeyEventKind::Release => {
                        let key = self.not_pasted(key)?;
                        match self.key(key, runs) {
                            Some(Typed::Line(line)) => self.waiting.push_back(line),
                            Some(Typed::Leave) => return Ok(Ok(Exit::Done)),
                            None => {}
                        }
                    }
                    Event::Paste(text) if !self.goes_on() => {
                        let line = match &mut self.question {
                            Some((_, line)) => line,
                            None => &mut self.line,
                        };
                        line.paste(&text);
                        self.types = false;
                        self.around.found.clear();
                    }
                    Event::Resize(..) => {
                        /* Of many at once the last one counts */
                        while poll(Duration::from_millis(30))? {
                            let event = read()?;
                            if !matches!(event, Event::Resize(..)) {
                                self.ahead.push_back(event);
                                break;
                            }
                        }
                        self.terminal.resized()?;
                    }
                    _ => {}
                }
                /* The rest is another's to read, or an answer to a question */
                if self.question.is_some() || terminal::is_asked_for() {
                    break;
                }
                if self.ahead.is_empty() && !poll(Duration::ZERO)? {
                    break;
                }
            }
        }
    }

    /// Windows tells a paste by its keys alone, and its lines would run one by
    /// one: an Enter with more behind it already is no one's own
    fn not_pasted(&mut self, key: KeyEvent) -> io::Result<KeyEvent> {
        if !cfg!(windows) || key.code != KeyCode::Enter {
            return Ok(key);
        }
        let until = Instant::now() + PASTED;
        while self.ahead.is_empty() && poll(until.saturating_duration_since(Instant::now()))? {
            match read()? {
                Event::Key(key) if key.kind == KeyEventKind::Release => {}
                event => self.ahead.push_back(event),
            }
        }
        let more = matches!(self.ahead.front(), Some(Event::Key(_)));
        let space = KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE);
        Ok(if more { space } else { key })
    }

    fn look_around(&mut self) {
        let console = self.session.console.as_ref();
        self.around.notice = console.and_then(|c| c.notice());
        self.around.status = self.session.status();
        if let Some(runs) = &mut self.around.runs {
            runs.waiting = self.waiting.len();
            runs.stops = INTERRUPTED.load(Ordering::Relaxed);
            /* It waits for the person now, and goes on after the answer */
            if self.question.is_some() {
                runs.since = Instant::now();
            }
        }
        self.hear();
        self.around.states = self.unsafe_now.clone().into_iter().collect();
    }

    /// A connection may stay open for days: what is out meanwhile is told on it
    fn hear(&mut self) {
        if self.hears_at.is_some_and(|at| Instant::now() < at) {
            return;
        }
        /* The first time it was told before the screen stood */
        let is_first = self.hears_at.is_none();
        self.hears_at = Some(Instant::now() + paced(HEARS));
        let updates = &self.session.updates;
        updates.look();
        updates.tell(&self.session.out);
        let now = match updates.news() {
            Some(News::Unsafe(why)) => Some(updates.warning(&why)),
            _ => None,
        };
        /* Once in whole: at the bottom a narrow terminal cuts it */
        if !is_first && let Some(warning) = now.as_ref().filter(|_| self.unsafe_now != now) {
            self.session.out.note_row(warning);
        }
        self.unsafe_now = now;
    }

    fn offer(&self) -> (String, Vec<Next>) {
        let is_shown = self.types
            && self.question.is_none()
            && self.around.notice.is_none()
            && self.around.found.is_empty()
            && self.line.at() == self.line.text().len();
        if is_shown {
            self.assistant.offer(self.line.text())
        } else {
            Default::default()
        }
    }

    fn draw(&mut self) -> io::Result<()> {
        let (width, height) = terminal::size_of();
        let (rest, found) = self.offer();
        self.around.offers = offered(&found, width, height);
        let block = match &self.question {
            Some((question, line)) => {
                let typed = if question.hidden {
                    "*".repeat(line.text().chars().count())
                } else {
                    line.text().to_owned()
                };
                let at = line.text()[..line.at()].chars().count();
                let at = if question.hidden { at } else { line.at() };
                let line = Row::of(typed, Look::Plain);
                block(&self.around, ask_of(question), line, at, (width, height))
            }
            None => {
                let look = if self.session.live.connected() {
                    Look::Ok
                } else {
                    Look::Warning
                };
                let ask = Row::of("> ", look);
                let line = self.assistant.drawn(self.line.text(), self.line.at());
                let line = line.and(rest, Look::Dim);
                block(&self.around, ask, line, self.line.at(), (width, height))
            }
        };
        self.terminal.draw(block)
    }

    /// A key that puts off the end does nothing else: whoever comes back does
    /// not run what was half typed
    fn goes_on(&self) -> bool {
        let Some(console) = &self.session.console else {
            return false;
        };
        let warned = matches!(self.around.notice, Some(Notice::Unused(_)));
        console.used();
        warned
    }

    fn key(&mut self, key: KeyEvent, runs: bool) -> Option<Typed> {
        if self.goes_on() {
            self.around.notice = None;
            return None;
        }
        if self.question.is_some() {
            self.around.found.clear();
            self.answer(key);
            return None;
        }
        if key.modifiers == KeyModifiers::NONE {
            let (rest, found) = match key.code {
                KeyCode::Right | KeyCode::Esc => self.offer(),
                _ => Default::default(),
            };
            if key.code == KeyCode::Right && !rest.is_empty() {
                self.complete();
                return None;
            }
            if key.code == KeyCode::Esc && !found.is_empty() {
                self.types = false;
                return None;
            }
        }
        self.around.found.clear();
        let is_a_letter = !key.modifiers.contains(KeyModifiers::CONTROL)
            || key.modifiers.contains(KeyModifiers::ALT);
        self.types = match key.code {
            KeyCode::Char(_) => is_a_letter,
            KeyCode::Backspace | KeyCode::Delete | KeyCode::Tab => true,
            KeyCode::Left | KeyCode::Right | KeyCode::Home | KeyCode::End => self.types,
            _ => false,
        };
        match self.line.key(key) {
            Did::Edited => {}
            Did::Complete => self.complete(),
            Did::Clear => {
                let _ = self.terminal.clear();
            }
            Did::Enter => {
                let line = self.line.take();
                let mut told = Row::of("> ", Look::Dim);
                told.0.extend(self.assistant.drawn(&line, 0).0);
                self.session.out.row(&told);
                if !line.trim().is_empty() {
                    return Some(Typed::Line(line));
                }
            }
            Did::Interrupt if runs => {
                self.waiting.clear();
                /* Asked twice, with the first one not heeded: it hangs */
                if INTERRUPTED.swap(true, Ordering::Relaxed) {
                    end_now(130);
                }
            }
            Did::Interrupt if !self.line.text().is_empty() => {
                self.line.take();
            }
            Did::Interrupt => {
                if !self.session.follow_no_more() {
                    self.session.out.note("\"exit\" ends the connection");
                }
            }
            /* Not under what runs */
            Did::End if runs || !self.waiting.is_empty() => {}
            Did::End => return Some(Typed::Leave),
        }
        None
    }

    fn answer(&mut self, key: KeyEvent) {
        let Some((question, mut line)) = self.question.take() else {
            return;
        };
        let did = if key.code == KeyCode::Esc && key.modifiers == KeyModifiers::NONE {
            Did::Interrupt
        } else {
            line.key(key)
        };
        let answer = match did {
            Did::Enter => Some(line.take()),
            Did::Interrupt | Did::End => None,
            _ => {
                self.question = Some((question, line));
                return;
            }
        };
        let told = match &answer {
            Some(_) if question.hidden => "********",
            Some(answer) => answer,
            None => "",
        };
        self.session
            .out
            .row(&ask_of(&question).and(told, Look::Plain));
        question.answer(answer);
    }

    /// As far as all that fit are alike; there no further, they are listed
    fn complete(&mut self) {
        let (from, found) = self.assistant.complete(self.line.text(), self.line.at());
        let typed = &self.line.text()[from..self.line.at()];
        let alike = alike(&found);
        if !alike.is_empty() && alike != typed && (found.len() == 1 || alike.len() > typed.len()) {
            let alike = alike.to_owned();
            self.line.put(from, &alike);
        } else if found.len() > 1 {
            self.around.found = found.into_iter().map(|n| n.shown).collect();
        }
    }
}

enum Typed {
    Line(String),
    Leave,
}

fn ask_of(question: &Question) -> Row {
    Row::of(&question.text, Look::Warning)
}

#[cfg(test)]
mod tests {
    use jiff::SignedDuration;

    use super::*;

    #[test]
    fn leaves_a_low_terminal_to_what_was_told() {
        let rows = |height| {
            let (ask, line) = (Row::of("> ", Look::Ok), Row::default());
            block(&Around::default(), ask, line, 0, (80, height))
                .rows
                .len()
        };
        assert_eq!([rows(12), rows(11), rows(3)], [4, 2, 1]);
    }

    #[test]
    fn tells_what_runs_once_it_takes_long() {
        let now = Instant::now();
        let mut runs = Runs {
            what: "package list".into(),
            since: now,
            waiting: 0,
            stops: false,
        };
        let told = |runs: &Runs, ms: u64, room| {
            let row = runs.row(now + Duration::from_millis(ms), room);
            /* Without the mark: it turns */
            row.map(|r| r.plain().chars().skip(2).collect::<String>())
        };
        assert_eq!(told(&runs, 200, 80), None);
        assert_eq!(told(&runs, 400, 80).unwrap(), "package list   Ctrl-C: stop");
        assert_eq!(
            told(&runs, 3400, 80).unwrap(),
            "package list · 3 s   Ctrl-C: stop"
        );
        assert_eq!(told(&runs, 3400, 24).unwrap(), "package list · 3 s");
        (runs.waiting, runs.stops) = (2, true);
        assert_eq!(
            told(&runs, 65_000, 90).unwrap(),
            "package list · 1 min 5 s · stopping · 2 more to run   Ctrl-C again: leave sbgate"
        );
        let around = Around {
            runs: Some(Runs {
                since: now.checked_sub(Duration::from_secs(5)).unwrap(),
                ..runs
            }),
            ..Around::default()
        };
        let drawn = |height| {
            let (ask, line) = (Row::of("> ", Look::Ok), Row::default());
            plain(&block(&around, ask, line, 0, (80, height)))
        };
        assert!(
            drawn(24)[0].contains("package list · 5 s"),
            "{:?}",
            drawn(24)
        );
        assert_eq!(drawn(24)[2], "> ");
        assert_eq!(drawn(3), ["> "]);
    }

    fn plain(block: &Block) -> Vec<String> {
        block.rows.iter().map(Row::plain).collect()
    }

    #[test]
    fn warns_over_the_command_line() {
        let around = Around {
            notice: Some(Notice::Unused(SignedDuration::from_secs(252))),
            states: vec![Row::of("Not safe, update", Look::Error)],
            ..Around::default()
        };
        let line = Row::of("worker li", Look::Plain);
        let drawn = block(&around, Row::of("> ", Look::Ok), line, 9, (40, 24));
        assert_eq!(
            plain(&drawn),
            [
                "╭─────────────────────────────────────╮",
                "│ Your sign-in ends in 4 min 12 s: no │",
                "│ Any key goes on                     │",
                "╰─────────────────────────────────────╯",
                "Not safe, update",
                "───────────────────────────────────────",
                "> worker li",
                "───────────────────────────────────────",
                "●  · reconnecting",
            ]
        );
        assert_eq!(drawn.cursor, (6, 11));
    }

    #[test]
    fn shows_the_part_that_is_typed_in() {
        let ask = || Row::of("lab> ", Look::Ok);
        let long = "0123456789abcdefghij";
        let of = |at: usize| {
            let line = Row::of(long, Look::Plain);
            let drawn = block(&Around::default(), ask(), line, at, (16, 3));
            let shown = drawn.rows[0].cut(15).plain();
            (shown, drawn.cursor.1)
        };
        let asks = Row::of("Delete router, with its logs? [y/N] ", Look::Warning);
        let drawn = block(
            &Around::default(),
            asks,
            Row::of("y", Look::Plain),
            1,
            (30, 3),
        );
        let asked = ["Delete router, ", "with its logs? ", "[y/N] y"];
        assert_eq!(
            (plain(&drawn), drawn.cursor),
            (asked.map(String::from).to_vec(), (2, 7))
        );
        assert_eq!(of(3), ("lab> 0123456789".into(), 8));
        assert_eq!(of(20), ("lab> bcdefghij".into(), 14));
        assert_eq!(of(12), ("lab> 3456789abc".into(), 14));
    }

    #[test]
    fn lists_what_fits() {
        let found: Vec<String> = (0..5).map(|n| format!("name{n}")).collect();
        let rows: Vec<_> = in_columns(&found, 16).iter().map(Row::plain).collect();
        assert_eq!(rows, ["name0  name3", "name1  name4", "name2"]);
        let many: Vec<String> = (0..50).map(|n| format!("name{n}")).collect();
        assert_eq!(in_columns(&many, 10).len(), LISTED + 1);
        let next = |text: &str| Next {
            text: text.into(),
            shown: text.into(),
            about: String::new(),
        };
        assert_eq!(alike(&[next("şarj a"), next("şarj b")]), "şarj ");
        assert_eq!(alike(&[next("a"), next("b")]), "");
    }

    #[test]
    fn offers_what_may_come() {
        let next = |shown: &str, about: &str| Next {
            text: shown.into(),
            shown: shown.into(),
            about: about.into(),
        };
        let told = |found: &[Next], width, height| {
            let rows = offered(found, width, height);
            rows.iter().map(Row::plain).collect::<Vec<_>>()
        };
        let two = [next("workers", "Their list"), next("worker", "One worker")];
        let both = ["  workers   Their list", "  worker    One worker"];
        assert_eq!(told(&two, 80, 40), both);
        assert_eq!(told(&two, 19, 40)[0], "  workers   The...");
        let many: Vec<Next> = (0..9).map(|n| next(&format!("n{n}"), "")).collect();
        assert_eq!(told(&many, 80, 40).len(), OFFERED + 1);
        assert_eq!(told(&many, 80, 40)[OFFERED], "  ... and 3 more");
        /* A low terminal has little room, or none */
        assert_eq!(told(&many, 80, 8).len(), 3);
        assert!(told(&many, 80, 3).is_empty());
    }
}
