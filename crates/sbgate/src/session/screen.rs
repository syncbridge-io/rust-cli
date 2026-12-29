//! What a person has before them: the command line at the bottom, always there
//! to be typed on, a panel over it when the sign-in is about to end. The
//! commands run on a thread beside
use std::collections::VecDeque;
use std::io;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, TryRecvError};
use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, poll, read};
use jiff::SignedDuration;
use unicode_width::UnicodeWidthStr;

use super::editor::{Did, Editor};
use super::prompt::{Assistant, Next};
use super::terminal::{self, Block, Question, Terminal};
use super::{INTERRUPTED, Session, Taken, Then, end_now};
use crate::signin::{Notice, shown};
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::look::{Look, Row};
use sbcommon::pace::paced;
use sbcommon::update::News;

/// How often it is looked at what changed beside
const TURN: Duration = Duration::from_millis(50);
/// No hand is this quick after an Enter. A paste is, though not at once
const PASTED: Duration = Duration::from_millis(20);
const PANEL: usize = 58;
/// How often it is read what was heard of a newer sbgate
const HEARS: Duration = Duration::from_secs(30);
/// Of what Tab finds
const LISTED: usize = 8;

/// What is on the bottom rows, beside the line itself
#[derive(Default)]
struct Around {
    notice: Option<Notice>,
    /// What goes on, and until when; over it, that this sbgate is not safe
    states: Vec<Row>,
    found: Vec<String>,
}

pub fn left_of(left: SignedDuration) -> String {
    let seconds = left.as_secs().max(0);
    match seconds / 60 {
        0 => format!("{seconds} s"),
        minutes => format!("{minutes} min {} s", seconds % 60),
    }
}

pub fn warning_of(notice: Notice) -> (String, &'static str) {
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

fn panel(notice: Notice, width: usize) -> Vec<Row> {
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

fn block(around: &Around, ask: Row, line: Row, at: usize, width: usize) -> Block {
    let mut rows = around.notice.map(|n| panel(n, width)).unwrap_or_default();
    rows.extend(in_columns(&around.found, width));
    rows.extend(around.states.iter().cloned());
    /* A long question goes on over some rows, the answer after the last */
    let mut asks = wrapped(ask, width.saturating_sub(12).max(8));
    let ask = asks.pop().unwrap_or_default();
    rows.extend(asks);
    let begin = ask.plain().width();
    let (line, column) = window(line, at, width.saturating_sub(begin + 1).max(4));
    let mut last = ask;
    last.0.extend(line.0);
    rows.push(last);
    Block {
        cursor: (rows.len() - 1, begin + column),
        rows,
    }
}

/// Once it is there no more, `all` begin alike this far
fn alike(all: &[Next]) -> &str {
    let first = all.first().map_or("", |n| n.text.as_str());
    all.iter().fold(first, |so_far, next| {
        let same = so_far
            .char_indices()
            .zip(next.text.chars())
            .take_while(|((_, a), b)| a == b)
            .last();
        same.map_or("", |((at, c), _)| &so_far[..at + c.len_utf8()])
    })
}

struct Screen<'a> {
    session: &'a Session,
    terminal: &'a Terminal,
    assistant: &'a Assistant,
    line: Editor,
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
        let mut screen = Screen {
            session: self,
            terminal: &terminal,
            assistant: &assistant,
            line: Editor::default(),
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
                self.assistant.forget();
                if taken.kept {
                    self.line.remember(&line);
                }
                match taken.ended {
                    Ok(Then::Leave) => return Ok(Ok(Exit::Done)),
                    Ok(Then::GoOn) => {}
                    Err(e) => return Ok(Err(e)),
                }
            }
            if !runs && let Some(line) = self.waiting.pop_front() {
                INTERRUPTED.store(false, Ordering::Relaxed);
                runs = true;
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
                        self.around.found.clear();
                    }
                    Event::Resize(..) => {
                        /* Of many at once the last one counts */
                        while poll(Duration::from_millis(30))? {
                            if !matches!(read()?, Event::Resize(..)) {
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
        let follows = self.session.followed();
        let follows = follows.map(|name| format!("Following {name}: Ctrl-C ends it"));
        let awake = console.and_then(|c| c.awake());
        let awake = awake.map(|until| {
            let until = shown(&self.session.out, until);
            format!("Awake until {until}: `awake off` ends it")
        });
        let small = follows.into_iter().chain(awake);
        let small = small.map(|s| Row::of(s, Look::Dim));
        self.hear();
        self.around.states = self.unsafe_now.clone().into_iter().chain(small).collect();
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

    fn draw(&self) -> io::Result<()> {
        let width = terminal::width();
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
                block(&self.around, ask_of(question), line, at, width)
            }
            None => {
                let look = if self.session.live.connected() {
                    Look::Ok
                } else {
                    Look::Warning
                };
                let ask = Row::of(format!("{}> ", self.session.name), look);
                let line = self.assistant.drawn(self.line.text(), self.line.at());
                block(&self.around, ask, line, self.line.at(), width)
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
        self.around.found.clear();
        if self.question.is_some() {
            self.answer(key);
            return None;
        }
        match self.line.key(key) {
            Did::Edited => {}
            Did::Complete => self.complete(),
            Did::Clear => {
                let _ = self.terminal.clear();
            }
            Did::Enter => {
                let line = self.line.take();
                let mut told = Row::of(format!("{}> ", self.session.name), Look::Dim);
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
    use super::*;

    fn plain(block: &Block) -> Vec<String> {
        block.rows.iter().map(Row::plain).collect()
    }

    #[test]
    fn warns_over_the_command_line() {
        let around = Around {
            notice: Some(Notice::Unused(SignedDuration::from_secs(252))),
            states: vec![Row::of("Following hl7", Look::Dim)],
            found: vec![],
        };
        let line = Row::of("worker li", Look::Plain);
        let drawn = block(&around, Row::of("lab> ", Look::Ok), line, 9, 40);
        assert_eq!(
            plain(&drawn),
            [
                "╭─────────────────────────────────────╮",
                "│ Your sign-in ends in 4 min 12 s: no │",
                "│ Any key goes on                     │",
                "╰─────────────────────────────────────╯",
                "Following hl7",
                "lab> worker li",
            ]
        );
        assert_eq!(drawn.cursor, (5, 14));
        assert_eq!(left_of(SignedDuration::from_secs(59)), "59 s");
        assert!(warning_of(Notice::Ended).1.contains("login"));
    }

    #[test]
    fn shows_the_part_that_is_typed_in() {
        let ask = || Row::of("lab> ", Look::Ok);
        let long = "0123456789abcdefghij";
        let of = |at: usize| {
            let line = Row::of(long, Look::Plain);
            let drawn = block(&Around::default(), ask(), line, at, 16);
            let shown = drawn.rows[0].cut(15).plain();
            (shown, drawn.cursor.1)
        };
        let asks = Row::of("Delete router, with its logs? [y/N] ", Look::Warning);
        let drawn = block(&Around::default(), asks, Row::of("y", Look::Plain), 1, 30);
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
        };
        assert_eq!(alike(&[next("şarj a"), next("şarj b")]), "şarj ");
        assert_eq!(alike(&[next("a"), next("b")]), "");
    }
}
