//! [`Table`]: leaderboards, times and scoreboards as columns, made of the
//! kit's blocks, so every plugin's lists of people and numbers look alike.

use csrs_abi::ui::{Action, BLOCK_COLS, BLOCK_ROWS, BlockRow};

use crate::ui::Block;

/// A column of a [`Table`]: its heading, its width and how its cells read.
#[derive(Debug, Clone)]
pub struct Column {
    title: String,
    class: String,
    number: bool,
}

impl Column {
    /// Names and other text: at the left, as wide as what the others leave.
    pub fn text(title: impl Into<String>) -> Column {
        Column { title: title.into(), class: String::new(), number: false }
    }
    /// A value: at the right, an eighth of the table or so.
    pub fn number(title: impl Into<String>) -> Column {
        Column { title: title.into(), class: "w-2/15".into(), number: true }
    }
    /// The place ("1"): the narrow first column.
    pub fn place() -> Column {
        Column { title: "#".into(), class: "w-1/15".into(), number: false }
    }
    /// Its width, as a share of the table (`"w-1/5"`: sixtieths, as every block's).
    pub fn width(mut self, class: &str) -> Column {
        self.class = class.trim().into();
        self
    }
}

/// A line of a [`Table`]: a value per column.
#[derive(Debug, Clone, Default)]
pub struct Line {
    cells: Vec<String>,
    place: usize,
    me: bool,
    action: Option<Action>,
}

impl Line {
    pub fn new<S: Into<String>>(cells: impl IntoIterator<Item = S>) -> Line {
        Line { cells: cells.into_iter().map(Into::into).collect(), ..Default::default() }
    }
    /// The place, before the other cells (for [`Column::place`]): the first
    /// three are gold, silver and bronze.
    pub fn place(mut self, n: usize) -> Line {
        self.cells.insert(0, n.to_string());
        self.place = n;
        self
    }
    /// The reader's own line: lit.
    pub fn me(mut self, on: bool) -> Line {
        self.me = on;
        self
    }
    /// What clicking the line does.
    pub fn on_click(mut self, a: Action) -> Line {
        self.action = Some(a);
        self
    }
}

/// Lines under column headings, for a window ([`Window::table`](crate::ui::Window::table))
/// or a view ([`View::table`](crate::action::View::table)). Up to [`BLOCK_COLS`] columns.
///
/// ```ignore
/// Table::new([Column::place(), Column::text("Player"), Column::number("K/D")])
///     .lines(top.iter().enumerate().map(|(i, s)| Line::new([s.name.clone(), s.kd()]).place(i + 1).me(s.id == me)))
/// ```
#[derive(Debug, Clone, Default)]
pub struct Table {
    columns: Vec<Column>,
    lines: Vec<Line>,
}

impl Table {
    /// The lines that fit in a window under the heading.
    pub const LINES: usize = BLOCK_ROWS - 1;

    pub fn new(columns: impl IntoIterator<Item = Column>) -> Table {
        Table { columns: columns.into_iter().take(BLOCK_COLS).collect(), lines: Vec::new() }
    }
    pub fn line(mut self, line: Line) -> Table {
        self.lines.push(line);
        self
    }
    pub fn lines(mut self, lines: impl IntoIterator<Item = Line>) -> Table {
        self.lines.extend(lines);
        self
    }

    /// The heading and the lines as rows of blocks; none without lines.
    pub(crate) fn into_rows(self) -> Vec<BlockRow> {
        if self.lines.is_empty() {
            return Vec::new();
        }
        let row = |class: &str, blocks: Vec<Block>| BlockRow { class: class.into(), blocks: blocks.into_iter().map(|b| b.0).collect() };
        let align = |c: &Column| if c.number { "text-right" } else { "text-left" };
        let head = self.columns.iter().map(|c| Block::text(&c.title).class(&format!("{} {} px-2 text-xs uppercase truncate text-slate-400", c.class, align(c)))).collect();
        let mut rows = vec![row("gap-0", head)];
        let last = self.columns.len().saturating_sub(1);
        for line in self.lines {
            let cells = self.columns.iter().enumerate().map(|(i, c)| {
                let colour = match (line.place, i) {
                    (1, 0) => "text-amber-300 font-bold",
                    (2, 0) => "text-slate-300 font-bold",
                    (3, 0) => "text-orange-400 font-bold",
                    (_, 0) if line.place > 0 => "text-slate-400",
                    _ => "text-white",
                };
                let back = if line.me { "bg-emerald-500/30" } else { "bg-white/5" };
                let corners = if i == 0 { "rounded-l" } else if i == last { "rounded-r" } else { "rounded-none" };
                let mut cell = Block::text(line.cells.get(i).cloned().unwrap_or_default()).class(&format!("{} {} h-9 px-2 content-center text-base truncate {colour} {back} {corners}", c.class, align(c)));
                if let Some(a) = &line.action {
                    cell = cell.on_click(a.clone());
                }
                cell
            });
            rows.push(row("gap-0 mt-1", cells.collect()));
        }
        rows
    }
}

/// Cards as rows of `per`: a short last row is filled with empty room, so its cards keep their size.
pub(crate) fn card_rows(per: usize, cards: impl IntoIterator<Item = Block>) -> Vec<Vec<Block>> {
    let per = per.clamp(1, BLOCK_COLS);
    let cards: Vec<Block> = cards.into_iter().collect();
    cards.chunks(per).map(|row| row.iter().cloned().chain((row.len()..per).map(|_| Block::spacer())).collect()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_heading_and_a_row_per_line() {
        let t = || Table::new([Column::place(), Column::text("Player"), Column::number("K/D")]);
        assert!(t().into_rows().is_empty(), "nothing to head");
        let click = Action { handler: "h".into(), payload: vec![] };
        let rows = t().line(Line::new(["Ana", "1.50"]).place(1).me(true).on_click(click.clone())).line(Line::new(["Bob"]).place(2)).into_rows();
        let titles = |i: usize| rows[i].blocks.iter().map(|b| b.title.as_str()).collect::<Vec<_>>();
        assert_eq!((titles(0), titles(1), titles(2)), (vec!["#", "Player", "K/D"], vec!["1", "Ana", "1.50"], vec!["2", "Bob", ""]));
        assert!(rows[1].blocks.iter().all(|b| b.action.as_ref() == Some(&click)), "the whole line is a button");
        assert!(rows[2].blocks.iter().all(|b| b.action.is_none()));
        assert_ne!(rows[1].blocks[1].class, rows[2].blocks[1].class, "the reader's own line is lit");
    }

    #[test]
    fn cards_keep_their_size_in_a_short_row() {
        let rows = card_rows(4, (0..6).map(|i| Block::card(i.to_string())));
        let kinds: Vec<Vec<&str>> = rows.iter().map(|r| r.iter().map(|b| b.0.kind.as_str()).collect()).collect();
        assert_eq!(kinds, [vec!["card"; 4], vec!["card", "card", "spacer", "spacer"]]);
    }

    #[test]
    fn a_view_says_when_its_table_is_empty() {
        use crate::action::View;
        let chip = |on| ("Main".to_string(), on, Action { handler: "h".into(), payload: vec![] });
        let table = || Table::new([Column::text("Player")]);
        let sent = |v: View| crate::action::Outcome::from(v).0.view.unwrap();
        assert!(sent(View::new("Top").empty("No times").chips([chip(true)]).table(table())).blocks.is_empty(), "nothing to choose, nothing to show: the view's own text");
        let v = sent(View::new("Top").empty("No times").chips([chip(true), chip(false)]).table(table()));
        assert_eq!(v.blocks.last().unwrap().blocks[0].title, "No times");
        let v = sent(View::new("Top").chips([chip(true), chip(false)]).table(table().line(Line::new(["Ana"]))).table(table().line(Line::new(["Bob"]))));
        assert_eq!((v.blocks.len(), v.pinned), (5, 2), "the first table's heading stays");
        let line = || table().line(Line::new(["Ana"]));
        let v = sent(View::new("Top").empty("No times").table(line()).table(table()));
        assert_eq!(v.blocks.len(), 2, "there are times: the empty table says nothing");
        let v = sent(View::new("Top").blocks("", [Block::heading("Today")]).pin().table(line()).table(line()));
        assert_eq!(v.pinned, 2, "a pinned heading keeps the table's with it");
        let v = sent(View::new("Top").blocks("", [Block::heading("Today")]).pin().blocks("", [Block::text("x")]).table(line()));
        assert_eq!(v.pinned, 1, "what follows a pin scrolls");
    }
}
