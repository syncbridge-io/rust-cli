//! A table that fits its terminal: the least needed columns are left out where
//! there is no room for them, and what is wrong is told whatever the room is
use unicode_width::UnicodeWidthStr;

use crate::look::{Look, Row};
use crate::output::clean;

/// Between two columns
const GAP: usize = 2;
/// The least of the last column that still tells something
const TOLD: usize = 30;
/// The least of a name
const NAMED: usize = 12;

/// When a column is left out: the highest first
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Need {
    Always,
    /// It goes under its row, or out, before these do
    More(u8),
    Less(u8),
}

pub struct Column {
    head: &'static str,
    cells: Vec<(String, Look)>,
    need: Need,
    /// A number: its end is under the head's
    is_number: bool,
    /// May be cut
    is_name: bool,
}

impl Column {
    pub fn new(head: &'static str, need: Need, cells: Vec<String>) -> Self {
        let plain = |cell: String| (on_one_line(&cell), Look::Plain);
        Self {
            head,
            cells: cells.into_iter().map(plain).collect(),
            need,
            is_number: false,
            is_name: false,
        }
    }

    pub fn number(mut self) -> Self {
        self.is_number = true;
        self
    }

    pub fn name(mut self) -> Self {
        self.is_name = true;
        self
    }

    pub fn looks(mut self, look: impl Fn(&str) -> Look) -> Self {
        for (cell, its) in &mut self.cells {
            *its = look(cell);
        }
        self
    }

    /// Those of rows that matter less
    pub fn dimmed(mut self, rows: &[bool]) -> Self {
        for ((_, look), dim) in self.cells.iter_mut().zip(rows) {
            if *dim {
                *look = Look::Dim;
            }
        }
        self
    }

    fn is_empty(&self) -> bool {
        self.cells.iter().all(|(cell, _)| cell.is_empty())
    }

    fn width(&self) -> usize {
        let cells = self.cells.iter().map(|(cell, _)| cell.width());
        cells.chain([self.head.width()]).max().unwrap_or(0)
    }

    /// With the spaces that make it as wide as the rest
    fn padded(&self, cell: &str, look: Look) -> Row {
        let left = " ".repeat(self.width().saturating_sub(cell.width()));
        if self.is_number {
            Row::of(left, Look::Plain).and(cell, look)
        } else {
            Row::of(cell, look).and(left, Look::Plain)
        }
    }
}

/// The end of a row
pub enum Now {
    Does(String),
    /// Told whatever the room is, as what is wrong
    Warns(String),
    Wrong(String),
}

impl Now {
    fn text(&self) -> &str {
        match self {
            Self::Does(text) | Self::Warns(text) | Self::Wrong(text) => text,
        }
    }

    fn look(&self) -> Look {
        match self {
            Self::Does(_) => Look::Plain,
            Self::Warns(_) => Look::Warning,
            Self::Wrong(_) => Look::Error,
        }
    }
}

fn on_one_line(text: &str) -> String {
    clean(text).replace(['\n', '\t'], " ")
}

fn cut(text: &str, room: usize) -> String {
    if text.width() <= room {
        return text.to_owned();
    }
    let cut = Row::of(text, Look::Plain).cut(room.saturating_sub(1));
    format!("{}…", cut.plain().trim_end())
}

fn wide(columns: &[Column]) -> usize {
    let all: usize = columns.iter().map(|c| c.width() + GAP).sum();
    all.saturating_sub(GAP)
}

/// Left out until they are so wide at most, none that is needed more than
/// `least`
fn leave_out(columns: &mut Vec<Column>, room: usize, least: Need) -> Vec<&'static str> {
    let mut out = vec![];
    while wide(columns) > room {
        let last = columns.iter().map(|c| c.need).max();
        let Some(last) = last.filter(|need| *need > least) else {
            break;
        };
        columns.retain(|c| {
            if c.need == last {
                out.push(c.head);
            }
            c.need != last
        });
    }
    out
}

/// `now`: the last column, under `last`. With no `width` all is told, as to a
/// file
pub fn table(
    mut columns: Vec<Column>,
    last: &'static str,
    now: Vec<Now>,
    width: Option<usize>,
) -> Vec<Row> {
    columns.retain(|c| c.need == Need::Always || !c.is_empty());
    let mut heads: Vec<&str> = columns.iter().map(|c| c.head).collect();
    let now: Vec<Now> = now
        .into_iter()
        .map(|n| match n {
            Now::Does(text) => Now::Does(on_one_line(&text)),
            Now::Warns(text) => Now::Warns(on_one_line(&text)),
            Now::Wrong(text) => Now::Wrong(on_one_line(&text)),
        })
        .collect();
    let widest = now.iter().map(|n| n.text().width()).max().unwrap_or(0);
    let mut beside = widest > 0;
    let mut out = vec![];
    if let Some(room) = width {
        let least = widest.min(TOLD) + GAP;
        if beside {
            let part = room.saturating_sub(least);
            let of = |columns: &[Column]| {
                let more = columns.iter().filter(|c| c.need < Need::Less(0));
                let all: usize = more.map(|c| c.width() + GAP).sum();
                all.saturating_sub(GAP)
            };
            beside = of(&columns) <= part;
            if beside {
                out = leave_out(&mut columns, part, Need::Less(0));
            } else if now
                .iter()
                .any(|n| matches!(n, Now::Does(t) if !t.is_empty()))
            {
                heads.push(last);
                out.push(last);
            }
        }
        if !beside {
            out.extend(leave_out(&mut columns, room, Need::Always));
        }
        let over = wide(&columns).saturating_sub(room);
        if let Some(name) = columns.iter_mut().find(|c| c.is_name) {
            let most = name.width().saturating_sub(over).max(NAMED);
            for (cell, _) in &mut name.cells {
                *cell = cut(cell, most);
            }
        }
    }
    let row_of = |cells: Vec<Row>| {
        let gap = " ".repeat(GAP);
        cells.into_iter().fold(Row::default(), |row, cell| {
            let row = if row.0.is_empty() {
                row
            } else {
                row.and(&gap, Look::Plain)
            };
            row.with(cell)
        })
    };
    let head = columns.iter().map(|c| c.padded(c.head, Look::Head));
    let last = beside.then(|| Row::of(last, Look::Head));
    let mut rows = vec![row_of(head.chain(last).collect()).trimmed()];
    let left = width.map(|room| room.saturating_sub(wide(&columns) + GAP));
    for (at, now) in now.iter().enumerate() {
        let cells = columns.iter().map(|c| {
            let (cell, look) = &c.cells[at];
            c.padded(cell, *look)
        });
        let last = beside.then(|| {
            let text = left.map_or(now.text().to_owned(), |left| cut(now.text(), left));
            Row::of(text, now.look())
        });
        rows.push(row_of(cells.chain(last).collect()).trimmed());
        if let (Now::Warns(text) | Now::Wrong(text), false) = (now, beside)
            && !text.is_empty()
        {
            rows.push(Row::of(format!("  {text}"), now.look()));
        }
    }
    if !out.is_empty() {
        /* As they would stand */
        heads.retain(|head| out.contains(head));
        let told = format!("No room for {}", heads.join(", "));
        rows.push(Row::of(cut(&told, width.unwrap_or(usize::MAX)), Look::Dim));
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(width: Option<usize>, wrong: bool) -> Vec<String> {
        let two = |a: &str, b: &str| vec![a.to_owned(), b.to_owned()];
        let columns = vec![
            Column::new("ID", Need::Always, two("3f9a01bc22de", "9b08aae2b2f6")),
            Column::new(
                "NAME",
                Need::Always,
                two("hl7-router", "a sender of many beds"),
            )
            .name(),
            Column::new("GROUP", Need::Less(1), two("", "")),
            Column::new("CPU", Need::More(1), two("2.1%", "12.5%")).number(),
            Column::new("APP", Need::Less(2), two("@acme/hl7", "@acme/beds")),
        ];
        let last = if wrong {
            Now::Wrong("Port 2575 is in use by another\nprogram of this machine".into())
        } else {
            Now::Does("9 beds".into())
        };
        let rows = table(columns, "NOW", vec![Now::Does("up".into()), last], width);
        rows.iter().map(Row::plain).collect()
    }

    #[test]
    fn leaves_out_what_is_needed_least() {
        /* One with nothing in it is not there at all */
        assert_eq!(
            told(None, false),
            [
                "ID            NAME                     CPU  APP         NOW",
                "3f9a01bc22de  hl7-router              2.1%  @acme/hl7   up",
                "9b08aae2b2f6  a sender of many beds  12.5%  @acme/beds  9 beds",
            ]
        );
        assert_eq!(told(Some(62), false), told(None, false));
        assert_eq!(
            told(Some(60), false),
            [
                "ID            NAME                     CPU  NOW",
                "3f9a01bc22de  hl7-router              2.1%  up",
                "9b08aae2b2f6  a sender of many beds  12.5%  9 beds",
                "No room for APP",
            ]
        );
        assert_eq!(
            told(Some(30), false),
            [
                "ID            NAME",
                "3f9a01bc22de  hl7-router",
                "9b08aae2b2f6  a sender of man…",
                "No room for CPU, APP, NOW",
            ]
        );
        let narrow = told(Some(24), false);
        assert_eq!(narrow.last().unwrap(), "No room for CPU, APP, N…");
    }

    #[test]
    fn tells_what_is_wrong_whatever_the_room() {
        assert!(
            told(None, true)[2]
                .ends_with("  Port 2575 is in use by another program of this machine")
        );
        assert_eq!(
            told(Some(80), true)[1..],
            [
                "3f9a01bc22de  hl7-router              2.1%  up",
                "9b08aae2b2f6  a sender of many beds  12.5%  Port 2575 is in use by another prog…",
                "No room for APP",
            ]
        );
        assert_eq!(
            told(Some(56), true)[1..],
            [
                "3f9a01bc22de  hl7-router              2.1%  @acme/hl7",
                "9b08aae2b2f6  a sender of many beds  12.5%  @acme/beds",
                "  Port 2575 is in use by another program of this machine",
                "No room for NOW",
            ]
        );
    }
}
