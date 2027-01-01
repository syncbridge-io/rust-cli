//! What a session begins with: SyncBridge's logo, and where one is
use sbcommon::look::{Look, Row};
use unicode_width::UnicodeWidthStr;

/// Half blocks alone: the fonts of Windows have no quarters
const LOGO: [&str; 5] = [
    " ▄████▀  ",
    "████▀ ▄  ",
    "▀██   ██▄",
    "  ▀ ▄████",
    "  ▄████▀ ",
];
/// Lower than that, it would leave little for what is told
const LEAST: usize = 16;

pub struct Welcome<'a> {
    pub name: &'a str,
    pub user: &'a str,
    pub workers: usize,
    pub run: usize,
}

impl Welcome<'_> {
    pub fn plain(&self) -> String {
        format!(
            "Connected to {} as {}. Workers: {}, running: {}\n\
             \"help\" lists the commands, Tab completes them. \"exit\" ends the connection.",
            self.name, self.user, self.workers, self.run,
        )
    }

    /// None where there is no room for it
    pub fn with_logo(&self, (width, height): (usize, usize)) -> Option<Vec<Row>> {
        let s = if self.workers == 1 { "" } else { "s" };
        let beside = [
            Row::of("SyncBridge", Look::Head)
                .and(concat!("  sbgate ", env!("CARGO_PKG_VERSION")), Look::Dim),
            Row::of(self.name, Look::Plain),
            Row::of(
                format!(
                    "{} · {} worker{s}, {} running",
                    self.user, self.workers, self.run
                ),
                Look::Plain,
            ),
            Row::default(),
            Row::of("help", Look::Info)
                .and(" lists the commands · ", Look::Dim)
                .and("Tab", Look::Info)
                .and(" completes · ", Look::Dim)
                .and("exit", Look::Info)
                .and(" leaves", Look::Dim),
        ];
        let rows = LOGO.iter().zip(beside).map(|(logo, beside)| {
            let row = Row::of(logo, Look::Brand).and("   ", Look::Plain);
            beside
                .0
                .iter()
                .fold(row, |row, (text, look)| row.and(text, *look))
                .trimmed()
        });
        let mut rows: Vec<Row> = rows.collect();
        let fits = rows.iter().all(|r| r.plain().width() < width);
        rows.push(Row::default());
        (fits && height >= LEAST).then_some(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn has_the_logo_where_there_is_room() {
        let welcome = Welcome {
            name: "acme/north/lab-1",
            user: "eve",
            workers: 1,
            run: 0,
        };
        let rows = welcome.with_logo((80, 16)).unwrap();
        let rows: Vec<_> = rows.iter().map(Row::plain).collect();
        assert_eq!(
            rows[1..],
            [
                "████▀ ▄     acme/north/lab-1",
                "▀██   ██▄   eve · 1 worker, 0 running",
                "  ▀ ▄████",
                "  ▄████▀    help lists the commands · Tab completes · exit leaves",
                "",
            ]
        );
        assert!(rows[0].starts_with(" ▄████▀     SyncBridge  sbgate "));
        assert!(welcome.with_logo((80, 15)).is_none());
        let widest = rows.iter().map(|r| r.width()).max().unwrap();
        assert!(welcome.with_logo((widest, 40)).is_none());
        assert!(welcome.with_logo((widest + 1, 40)).is_some());
    }

    #[test]
    fn is_the_same_upside_down() {
        let turned = LOGO.iter().rev().map(|row| {
            let turn = |c| match c {
                '▄' => '▀',
                '▀' => '▄',
                c => c,
            };
            row.chars().rev().map(turn).collect::<String>()
        });
        assert_eq!(turned.collect::<Vec<_>>(), LOGO);
    }
}
