//! The terminal while a person is connected: the command line stays on its
//! last rows, and what is told goes above it, into the terminal's own history
use std::io::{self, IsTerminal, Stdout, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use crossterm::event::{DisableBracketedPaste, EnableBracketedPaste};
use crossterm::terminal::{disable_raw_mode, enable_raw_mode, size};
use crossterm::{cursor, execute};
use unicode_width::UnicodeWidthChar;

use sbcommon::look::{self, Row};
use sbcommon::output::{Shows, shown_by};

/// The rows at the bottom, and where the cursor is in them
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Block {
    pub rows: Vec<Row>,
    pub cursor: (usize, usize),
}

impl Block {
    /// What a low screen has room for: the last ones, the command line's
    fn within(&self, width: usize, height: usize) -> Self {
        let over = self.rows.len().saturating_sub(height.max(2) - 1);
        Self {
            /* Never to the last column: a terminal may go to the next row */
            rows: self.rows[over..]
                .iter()
                .map(|r| r.cut(width.max(2) - 1))
                .collect(),
            cursor: (
                self.cursor.0.saturating_sub(over),
                self.cursor.1.min(width.max(2) - 2),
            ),
        }
    }
}

/// How many rows a text takes, its colors not counted
fn rows_of(text: &str, width: usize) -> usize {
    let (mut rows, mut column) = (1, 0);
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => {
                let _ = chars.find(|c| c.is_ascii_alphabetic());
            }
            '\n' => (rows, column) = (rows + 1, 0),
            c => {
                let wide = c.width().unwrap_or(0);
                if column + wide > width {
                    (rows, column) = (rows + 1, 0);
                }
                column += wide;
            }
        }
    }
    rows
}

/// To the next eighth column, as a terminal would: their width is known then
fn no_tabs(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let (mut column, mut code) = (0, false);
    for c in text.chars() {
        match c {
            '\t' => {
                let wide = 8 - column % 8;
                out.extend(std::iter::repeat_n(' ', wide));
                column += wide;
                continue;
            }
            '\u{1b}' => code = true,
            '\n' => column = 0,
            c if code => code = !c.is_ascii_alphabetic(),
            c => column += c.width().unwrap_or(0),
        }
        out.push(c);
    }
    out
}

/// Draws. All it writes is counted, so that it knows its place without asking
struct Paper<W> {
    out: W,
    width: usize,
    height: usize,
    /// The row what is told next goes to
    next: usize,
    /// The block as it stands, and whether it does
    block: Block,
    stands: bool,
    /// The row the block began at when last written. While none stands, the
    /// cursor is there
    place: usize,
    color: bool,
}

impl<W: Write> Paper<W> {
    fn top(&self) -> usize {
        self.height.saturating_sub(self.block.rows.len())
    }

    fn write(&mut self, text: &str) -> io::Result<()> {
        self.out.write_all(text.as_bytes())?;
        self.out.flush()
    }

    /// `told` above it, and the block below as it is to be now
    fn draw(&mut self, told: Option<&str>, block: &Block) -> io::Result<()> {
        let block = block.within(self.width, self.height);
        if told.is_none() && self.stands && block == self.block {
            return Ok(());
        }
        if told.is_none() && self.stands && block.rows.len() == self.block.rows.len() {
            return self.redraw(block);
        }
        let mut all = String::from("\x1b[?2026h\x1b[?25l");
        if self.stands {
            all += &format!("\x1b[{};1H\x1b[J", self.top() + 1);
        }
        if let Some(told) = told {
            let told = no_tabs(told);
            all += &format!("\x1b[{};1H", self.next + 1);
            all += &told.replace('\n', "\r\n");
            all += "\r\n";
            self.next = (self.next + rows_of(&told, self.width)).min(self.height - 1);
        }
        let over = (self.next + block.rows.len()).saturating_sub(self.height);
        if over > 0 {
            all += &format!("\x1b[{};1H{}", self.height, "\n".repeat(over));
            self.next = self.next.saturating_sub(over);
        }
        (self.block, self.stands) = (block, true);
        self.place = self.top();
        for (n, row) in self.block.rows.iter().enumerate() {
            let shown = row.shown(self.color);
            all += &format!("\x1b[{};1H{shown}", self.top() + n + 1);
        }
        all += &self.ends();
        self.write(&all)
    }

    /// Those rows alone that are others now: a mark that turns is one, many
    /// times a second
    fn redraw(&mut self, block: Block) -> io::Result<()> {
        let mut all = String::from("\x1b[?2026h\x1b[?25l");
        let rows = block.rows.iter().zip(&self.block.rows).enumerate();
        for (n, (row, _)) in rows.filter(|(_, (now, was))| now != was) {
            let shown = row.shown(self.color);
            all += &format!("\x1b[{};1H{shown}\x1b[K", self.top() + n + 1);
        }
        self.block = block;
        all += &self.ends();
        self.write(&all)
    }

    /// The cursor back to where one types
    fn ends(&self) -> String {
        let (row, column) = self.block.cursor;
        let row = self.top() + row + 1;
        format!("\x1b[{row};{}H\x1b[?25h\x1b[?2026l", column + 1)
    }

    /// The block away, the cursor where what is told goes on
    fn lift(&mut self) -> io::Result<()> {
        if self.stands {
            self.write(&format!("\x1b[{};1H\x1b[J", self.top() + 1))?;
        }
        (self.place, self.stands) = (self.next, false);
        self.write(&format!("\x1b[{};1H", self.next + 1))
    }

    fn clear(&mut self) -> io::Result<()> {
        (self.next, self.place, self.stands) = (0, 0, false);
        self.write("\x1b[2J\x1b[1;1H")
    }

    /// Of another size by now, its rows moved by the terminal: `row` is where
    /// it has the cursor, from which the block's own place is known. It may be
    /// so again before anything is drawn
    fn resized(&mut self, width: usize, height: usize, row: Option<usize>) -> io::Result<()> {
        let gap = self.place.saturating_sub(self.next);
        let above = if self.stands {
            let before = self.block.rows.iter().take(self.block.cursor.0);
            let before: usize = before.map(|r| rows_of(&r.plain(), width.max(1))).sum();
            before + self.block.cursor.1 / width.max(1)
        } else {
            0
        };
        let row = row.unwrap_or(height).min(height.saturating_sub(1));
        let top = row.saturating_sub(above);
        (self.width, self.height) = (width, height);
        self.next = top.saturating_sub(gap);
        (self.place, self.stands) = (top, false);
        self.write(&format!("\x1b[{};1H\x1b[J", top + 1))
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Lent {
    No,
    Asked,
    /// Another draws, and reads the keys
    Given,
}

/// Asked of the person by a command, on the command line
pub struct Question {
    pub text: String,
    pub begin: String,
    pub hidden: bool,
    reply: Sender<Option<String>>,
}

impl Question {
    pub fn answer(&self, answer: Option<String>) {
        let _ = self.reply.send(answer);
    }
}

struct Desk {
    paper: Paper<Stdout>,
    block: Block,
    lent: Lent,
    /// Told while it was lent
    kept: Vec<String>,
    asked: Option<Question>,
}

pub struct Terminal {
    desk: Mutex<Desk>,
    turned: Condvar,
}

static ON: Mutex<Option<Arc<Terminal>>> = Mutex::new(None);
/// Whether the keys come as they are pressed
static RAW: AtomicBool = AtomicBool::new(false);

pub fn now() -> Option<Arc<Terminal>> {
    ON.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub fn is_on() -> bool {
    now().is_some()
}

pub fn width() -> usize {
    now().map_or(80, |t| t.desk().paper.width)
}

pub fn size_of() -> (usize, usize) {
    now().map_or((80, 24), |t| {
        let desk = t.desk();
        (desk.paper.width, desk.paper.height)
    })
}

/// Whether another waits to have it whole
pub fn is_asked_for() -> bool {
    now().is_some_and(|t| t.desk().lent != Lent::No)
}

/// Given back as it was, however the program ends
pub fn restore() {
    if !RAW.swap(false, Ordering::Relaxed) {
        return;
    }
    shown_by(None);
    let on = ON.lock().unwrap_or_else(|e| e.into_inner()).take();
    /* Not waited for: who holds it may be the one that fell */
    if let Some(mut desk) = on.as_ref().and_then(|t| t.desk.try_lock().ok()) {
        let _ = desk.paper.lift();
    }
    let _ = execute!(io::stdout(), DisableBracketedPaste, cursor::Show);
    let _ = disable_raw_mode();
}

/// A person at a terminal that understands
pub fn can() -> bool {
    io::stdin().is_terminal()
        && io::stdout().is_terminal()
        && io::stderr().is_terminal()
        && look::reads_codes()
}

/// An empty screen to begin on. What was on it goes up into the terminal's
/// own history: it is not this program's to remove
pub fn begin_anew() -> io::Result<()> {
    let (_, height) = size()?;
    let mut out = io::stdout();
    out.write_all(all_up(height.into()).as_bytes())?;
    out.flush()
}

/// So many rows from wherever the cursor is: those above it and its own go
fn all_up(height: usize) -> String {
    "\n".repeat(height) + "\x1b[1;1H"
}

impl Terminal {
    pub fn begin() -> io::Result<Arc<Self>> {
        let (column, row) = cursor::position()?;
        let (width, height) = size()?;
        if column > 0 {
            println!();
        }
        let next = usize::from(row + u16::from(column > 0)).min(usize::from(height) - 1);
        let this = Arc::new(Self {
            desk: Mutex::new(Desk {
                paper: Paper {
                    out: io::stdout(),
                    width: width.into(),
                    height: usize::from(height).max(2),
                    next,
                    place: next,
                    block: Block::default(),
                    stands: false,
                    color: look::on_stdout(),
                },
                block: Block::default(),
                lent: Lent::No,
                kept: vec![],
                asked: None,
            }),
            turned: Condvar::new(),
        });
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |why| {
            restore();
            before(why);
        }));
        enable_raw_mode()?;
        RAW.store(true, Ordering::Relaxed);
        execute!(io::stdout(), EnableBracketedPaste)?;
        *ON.lock().unwrap_or_else(|e| e.into_inner()) = Some(this.clone());
        shown_by(Some(this.clone()));
        Ok(this)
    }

    fn desk(&self) -> MutexGuard<'_, Desk> {
        self.desk.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn draw(&self, block: Block) -> io::Result<()> {
        let mut desk = self.desk();
        desk.block = block;
        let desk = &mut *desk;
        desk.paper.draw(None, &desk.block)
    }

    pub fn clear(&self) -> io::Result<()> {
        self.desk().paper.clear()
    }

    /// On the thread that reads the keys: the terminal answers as one
    pub fn resized(&self) -> io::Result<()> {
        let (width, height) = size()?;
        let row = cursor::position().ok().map(|(_, row)| row.into());
        let (width, height) = (width.into(), usize::from(height).max(2));
        self.desk().paper.resized(width, height, row)
    }

    /// Whether it has another size than is drawn for. The event that tells so is
    /// lost where a key comes at the same time
    pub fn is_resized(&self) -> bool {
        let desk = self.desk();
        size().is_ok_and(|(width, height)| {
            (usize::from(width), usize::from(height).max(2))
                != (desk.paper.width, desk.paper.height)
        })
    }

    pub fn question(&self) -> Option<Question> {
        self.desk().asked.take()
    }

    /// On the thread that reads the keys, between two of them: gives the
    /// terminal to who asked for it, and waits until it is given back
    pub fn lend_if_asked(&self) -> io::Result<()> {
        let mut desk = self.desk();
        if desk.lent != Lent::Asked {
            return Ok(());
        }
        desk.paper.lift()?;
        desk.lent = Lent::Given;
        self.turned.notify_all();
        while desk.lent != Lent::No {
            desk = self.turned.wait(desk).unwrap_or_else(|e| e.into_inner());
        }
        enable_raw_mode()?;
        execute!(io::stdout(), EnableBracketedPaste)?;
        let (width, height) = size()?;
        let (width, height) = (usize::from(width), usize::from(height).max(2));
        if (width, height) != (desk.paper.width, desk.paper.height) {
            (desk.paper.width, desk.paper.height) = (width, height);
            desk.paper.next = height - 1;
        }
        let desk = &mut *desk;
        for told in desk.kept.drain(..) {
            desk.paper.draw(Some(&told), &desk.block)?;
        }
        desk.paper.draw(None, &desk.block)
    }
}

/// The whole terminal, until it is dropped
pub struct Whole(Arc<Terminal>);

/// None where no command line stands
pub fn lend() -> Option<Whole> {
    let this = now()?;
    let mut desk = this.desk();
    desk.lent = Lent::Asked;
    while desk.lent != Lent::Given {
        desk = this.turned.wait(desk).unwrap_or_else(|e| e.into_inner());
    }
    drop(desk);
    Some(Whole(this))
}

impl Drop for Whole {
    fn drop(&mut self) {
        self.0.desk().lent = Lent::No;
        self.0.turned.notify_all();
    }
}

impl Shows for Terminal {
    fn show(&self, text: &str) {
        let mut desk = self.desk();
        if desk.lent == Lent::Given {
            desk.kept.push(text.to_owned());
            return;
        }
        let desk = &mut *desk;
        let _ = desk.paper.draw(Some(text), &desk.block);
    }

    fn ask(&self, question: &str, begin: &str, hidden: bool) -> Option<String> {
        let (reply, answer) = mpsc::channel();
        self.desk().asked = Some(Question {
            text: question.to_owned(),
            begin: begin.to_owned(),
            hidden,
            reply,
        });
        answer.recv().ok().flatten()
    }
}

#[cfg(test)]
mod tests {
    use sbcommon::look::Look;

    use super::*;

    /// A terminal, as much of it as is written to here
    struct Grid {
        width: usize,
        height: usize,
        rows: Vec<Vec<char>>,
        /// What went over the top
        gone: Vec<String>,
        at: (usize, usize),
    }

    impl Grid {
        fn new(width: usize, height: usize) -> Self {
            Self {
                width,
                height,
                rows: vec![vec![' '; width]; height],
                gone: vec![],
                at: (0, 0),
            }
        }

        fn shown(&self) -> Vec<String> {
            let row = |r: &Vec<char>| r.iter().collect::<String>().trim_end().to_owned();
            self.rows.iter().map(row).collect()
        }

        /// As terminals do: a row that did not fit goes on in the next, and is
        /// one again where it does. A row filled to its end is one that goes on
        fn turn(&mut self, width: usize, takes_back: bool) {
            let mut lines: Vec<Vec<char>> = vec![vec![]];
            let mut at = (0, 0);
            for (n, row) in self.rows.iter().enumerate() {
                let line = lines.last_mut().unwrap();
                if n == self.at.0 {
                    at = (line.len() + self.at.1, 0);
                }
                line.extend(row);
                let goes_on = row[self.width - 1] != ' ';
                if n == self.at.0 {
                    at.1 = lines.len() - 1;
                }
                if !goes_on && n + 1 < self.rows.len() {
                    lines.push(vec![]);
                }
            }
            let (column, its) = at;
            let mut rows: Vec<Vec<char>> = vec![];
            for (n, mut line) in lines.into_iter().enumerate() {
                let long = line.iter().rposition(|c| *c != ' ').map_or(0, |l| l + 1);
                let least = if n == its { column + 1 } else { 1 };
                line.resize(long.max(least), ' ');
                if n == its {
                    self.at = (rows.len() + column / width, column % width);
                }
                rows.extend(line.chunks(width).map(|c| {
                    let mut row = c.to_vec();
                    row.resize(width, ' ');
                    row
                }));
            }
            let over = rows.len().saturating_sub(self.height);
            for row in rows.drain(..over) {
                let row = row.into_iter().collect::<String>();
                self.gone.push(row.trim_end().to_owned());
            }
            self.at.0 -= over;
            while rows.len() < self.height {
                match self.gone.pop().filter(|_| takes_back) {
                    Some(back) => {
                        let mut row: Vec<char> = back.chars().collect();
                        row.resize(width, ' ');
                        rows.insert(0, row);
                        self.at.0 += 1;
                    }
                    None => rows.push(vec![' '; width]),
                }
            }
            (self.rows, self.width) = (rows, width);
        }

        fn down(&mut self) {
            if self.at.0 + 1 < self.height {
                self.at.0 += 1;
                return;
            }
            let gone = self.rows.remove(0).into_iter().collect::<String>();
            self.gone.push(gone.trim_end().to_owned());
            self.rows.push(vec![' '; self.width]);
        }
    }

    impl Write for Grid {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let text = std::str::from_utf8(bytes).unwrap();
            let mut chars = text.chars();
            while let Some(c) = chars.next() {
                match c {
                    '\r' => self.at.1 = 0,
                    '\n' => self.down(),
                    '\u{1b}' => {
                        assert_eq!(chars.next(), Some('['));
                        let mut told = String::new();
                        let end = loop {
                            match chars.next().unwrap() {
                                c if c.is_ascii_alphabetic() => break c,
                                c => told.push(c),
                            }
                        };
                        match end {
                            'H' => {
                                let (row, column) = told.split_once(';').unwrap();
                                let to = |n: &str| n.parse::<usize>().unwrap() - 1;
                                self.at = (to(row), to(column));
                                assert!(self.at.0 < self.height && self.at.1 < self.width);
                            }
                            'J' => {
                                let from = if told == "2" { 0 } else { self.at.0 };
                                assert!(told == "2" || self.at.1 == 0);
                                self.rows[from..].fill(vec![' '; self.width]);
                            }
                            'K' => self.rows[self.at.0][self.at.1..].fill(' '),
                            'm' | 'h' | 'l' => {}
                            other => panic!("{told}{other}"),
                        }
                    }
                    c => {
                        if self.at.1 == self.width {
                            self.at.1 = 0;
                            self.down();
                        }
                        self.rows[self.at.0][self.at.1] = c;
                        self.at.1 += 1;
                    }
                }
            }
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn block(rows: &[&str]) -> Block {
        Block {
            rows: rows.iter().map(|r| Row::of(r, Look::Ok)).collect(),
            cursor: (rows.len() - 1, 5),
        }
    }

    fn paper(width: usize, height: usize, next: usize) -> Paper<Grid> {
        Paper {
            out: Grid::new(width, height),
            width,
            height,
            next,
            block: Block::default(),
            stands: false,
            place: next,
            color: true,
        }
    }

    #[test]
    fn begins_on_an_empty_screen_and_loses_nothing() {
        for told in ["one", "one\r\ntwo\r\nthree", "1\r\n2\r\n3\r\n4\r\n5\r\n6"] {
            let mut grid = Grid::new(20, 4);
            grid.write_all(told.as_bytes()).unwrap();
            grid.write_all(all_up(4).as_bytes()).unwrap();
            assert_eq!(grid.shown(), [""; 4]);
            assert_eq!(grid.gone, told.split("\r\n").collect::<Vec<_>>());
            assert_eq!(grid.at, (0, 0));
        }
    }

    #[test]
    fn stays_on_the_last_rows() {
        let mut p = paper(20, 6, 1);
        let line = block(&["lab> "]);
        p.draw(None, &line).unwrap();
        p.draw(Some("one"), &line).unwrap();
        assert_eq!(p.out.shown(), ["", "one", "", "", "", "lab>"]);
        assert_eq!(p.out.at, (5, 5));
        /* A panel comes over it, and nothing told is lost under it */
        p.draw(Some("two\nthree\nfour"), &line).unwrap();
        assert_eq!(p.out.shown(), ["", "one", "two", "three", "four", "lab>"]);
        p.draw(None, &block(&["+--+", "ends", "lab> "])).unwrap();
        assert_eq!(
            p.out.shown(),
            ["two", "three", "four", "+--+", "ends", "lab>"]
        );
        assert_eq!(p.out.gone, ["", "one"]);
        p.draw(Some("five"), &line).unwrap();
        assert_eq!(p.out.shown(), ["two", "three", "four", "five", "", "lab>"]);
        p.draw(Some("six"), &line).unwrap();
        p.draw(Some("seven"), &line).unwrap();
        assert_eq!(
            p.out.shown(),
            ["three", "four", "five", "six", "seven", "lab>"]
        );
        assert_eq!(p.out.gone, ["", "one", "two"]);
    }

    #[test]
    fn writes_only_what_is_another_now() {
        let mut p = paper(20, 5, 0);
        p.draw(Some("one"), &block(&["| list · 9 s", "lab> "]))
            .unwrap();
        /* Shorter than before, and nothing of it is left */
        p.out.rows[4][19] = '!';
        p.draw(None, &block(&["/ list", "lab> "])).unwrap();
        let shown = ["one", "", "", "/ list", "lab>               !"];
        assert_eq!(p.out.shown(), shown);
        assert_eq!(p.out.at, (4, 5));
    }

    #[test]
    fn counts_what_wraps_and_what_is_colored() {
        assert_eq!(rows_of("\x1b[31m12345\x1b[0m", 5), 1);
        assert_eq!(rows_of("123456\n", 5), 3);
        assert_eq!(rows_of("1234漢", 5), 2);
        assert_eq!(
            no_tabs("a\t\x1b[1mb\tc\n\td"),
            "a       \x1b[1mb       c\n        d"
        );
        /* More at once than the screen has room for */
        let mut p = paper(5, 4, 0);
        let line = block(&["l> "]);
        let all: Vec<String> = (0..9).map(|n| format!("{n}{n}{n}{n}{n}{n}")).collect();
        p.draw(Some(&all.join("\n")), &line).unwrap();
        assert_eq!(p.out.shown(), ["7", "88888", "8", "l>"]);
        assert_eq!(p.out.gone.len(), 15);
        p.draw(Some("12345"), &line).unwrap();
        assert_eq!(p.out.shown(), ["88888", "8", "12345", "l>"]);
    }

    #[test]
    fn finds_its_place_in_another_size() {
        let mut p = paper(20, 6, 0);
        let line = block(&["ends", "lab> "]);
        p.draw(Some("a\nb\nc\nd\ne"), &line).unwrap();
        assert_eq!(p.out.shown(), ["b", "c", "d", "e", "ends", "lab>"]);
        /* Lower by two: the terminal drops them at the top */
        p.out.rows.drain(..2);
        p.out.height = 4;
        p.resized(20, 4, Some(3)).unwrap();
        p.draw(Some("f"), &line).unwrap();
        assert_eq!(p.out.shown(), ["e", "f", "ends", "lab>"]);
        /* Too low for all of it: the command line is what stays */
        p.out.rows.drain(..2);
        p.out.height = 2;
        p.resized(20, 2, Some(1)).unwrap();
        p.draw(None, &line).unwrap();
        assert_eq!(p.out.shown()[1], "lab>");
    }

    #[test]
    fn keeps_its_place_over_more_than_one_new_size() {
        let line = block(&["ends", "lab> "]);
        /* Drawn between the two, or not come to it */
        for drawn in [true, false] {
            let mut p = paper(20, 8, 0);
            p.draw(Some("a\nb\nc"), &line).unwrap();
            for height in [10, 12] {
                /* Higher: the terminal adds rows below, the cursor stays */
                p.out.height = height;
                p.out.rows.resize(height, vec![' '; 20]);
                let row = p.out.at.0;
                p.resized(20, height, Some(row)).unwrap();
                if drawn {
                    p.draw(None, &line).unwrap();
                }
            }
            p.draw(Some("d"), &line).unwrap();
            assert_eq!(p.out.shown()[..5], ["a", "b", "c", "d", ""], "{drawn}");
            assert_eq!(p.out.shown()[10..], ["ends", "lab>"], "{drawn}");
        }
    }

    #[test]
    fn leaves_nothing_of_its_lines_in_another_width() {
        let lines = |width: usize| {
            let edge = "─".repeat(width - 1);
            let mut lines = block(&["  offered", &edge, "> worker s", &edge, "  ● lab"]);
            lines.cursor = (2, 10);
            lines
        };
        let told = "one\ntwo\nthree";
        /* With room over it, and with none; what went over the top taken back
        by the terminal or not; drawn between two sizes or not */
        for (height, takes_back, drawn) in [
            (20, false, true),
            (20, false, false),
            (20, true, true),
            (8, false, true),
            (8, false, false),
            (8, true, true),
        ] {
            let mut p = paper(80, height, 0);
            p.draw(Some(told), &lines(80)).unwrap();
            for width in [60, 41, 40, 25, 13, 30, 79, 80, 100] {
                let case = format!("{height} {takes_back} {drawn} {width}");
                p.out.turn(width, takes_back);
                let row = p.out.at.0;
                p.resized(width, height, Some(row)).unwrap();
                if !drawn && width != 100 {
                    continue;
                }
                p.draw(None, &lines(width)).unwrap();
                let shown = p.out.shown();
                let all = p.out.gone.iter().chain(&shown);
                for (its, times) in [("─", 2), ("offered", 1), ("> worker s", 1), ("●", 1)] {
                    let found = all.clone().filter(|r| r.contains(its)).count();
                    assert_eq!(found, times, "{case} {its}: {shown:#?} {:#?}", p.out.gone);
                }
                let kept: Vec<_> = all.filter(|r| told.contains(r.as_str())).collect();
                let kept: Vec<_> = kept.into_iter().filter(|r| !r.is_empty()).collect();
                assert_eq!(kept, ["one", "two", "three"], "{case}");
                assert_eq!(shown[height - 3], "> worker s", "{case}");
                assert_eq!(p.out.at, (height - 3, 10), "{case}");
            }
        }
    }
}
