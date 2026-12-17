//! TV shell navigation: rows of tiles driven by a remote's arrow keys.
//!
//! Moving up or down keeps the focus near the same horizontal place, even
//! when rows have different lengths (the way people expect a 10-foot
//! interface to behave), and each row remembers its own scroll position.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Select,
    Back,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub title: String,
    pub tiles: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Moved,
    /// At an edge; nothing to move to.
    Edge,
    /// Open this tile (row, column).
    Open(usize, usize),
    /// Leave the TV shell's current screen.
    Back,
}

#[derive(Debug, Clone)]
pub struct Focus {
    rows: Vec<Row>,
    row: usize,
    /// Last focused column for each row.
    columns: Vec<usize>,
    /// Where the user "is" horizontally, kept across vertical moves.
    preferred_column: usize,
}

impl Focus {
    /// Empty rows are dropped; returns None if nothing is left.
    pub fn new(rows: Vec<Row>) -> Option<Self> {
        let rows: Vec<Row> = rows.into_iter().filter(|r| !r.tiles.is_empty()).collect();
        if rows.is_empty() {
            return None;
        }
        let columns = vec![0; rows.len()];
        Some(Focus {
            rows,
            row: 0,
            columns,
            preferred_column: 0,
        })
    }

    pub fn position(&self) -> (usize, usize) {
        (self.row, self.columns[self.row])
    }

    pub fn focused(&self) -> &str {
        &self.rows[self.row].tiles[self.columns[self.row]]
    }

    fn enter_row(&mut self, row: usize) {
        self.row = row;
        let last = self.rows[row].tiles.len() - 1;
        self.columns[row] = self.preferred_column.min(last);
    }

    pub fn press(&mut self, key: Key) -> Outcome {
        let column = self.columns[self.row];
        match key {
            Key::Left if column > 0 => {
                self.columns[self.row] -= 1;
                self.preferred_column = self.columns[self.row];
                Outcome::Moved
            }
            Key::Right if column + 1 < self.rows[self.row].tiles.len() => {
                self.columns[self.row] += 1;
                self.preferred_column = self.columns[self.row];
                Outcome::Moved
            }
            Key::Up if self.row > 0 => {
                self.enter_row(self.row - 1);
                Outcome::Moved
            }
            Key::Down if self.row + 1 < self.rows.len() => {
                self.enter_row(self.row + 1);
                Outcome::Moved
            }
            Key::Select => Outcome::Open(self.row, column),
            Key::Back => Outcome::Back,
            _ => Outcome::Edge,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(title: &str, n: usize) -> Row {
        Row {
            title: title.into(),
            tiles: (0..n).map(|i| format!("{title}{i}")).collect(),
        }
    }

    #[test]
    fn vertical_moves_keep_the_horizontal_place() {
        let mut f = Focus::new(vec![row("a", 6), row("b", 2), row("c", 6)]).unwrap();
        for _ in 0..4 {
            f.press(Key::Right);
        }
        assert_eq!(f.position(), (0, 4));
        assert_eq!(f.press(Key::Down), Outcome::Moved);
        assert_eq!(f.position(), (1, 1)); // short row: clamp
        assert_eq!(f.press(Key::Down), Outcome::Moved);
        assert_eq!(f.position(), (2, 4)); // back to column 4
        assert_eq!(f.focused(), "c4");
    }

    #[test]
    fn edges_select_and_back() {
        let mut f = Focus::new(vec![row("a", 2)]).unwrap();
        assert_eq!(f.press(Key::Left), Outcome::Edge);
        assert_eq!(f.press(Key::Up), Outcome::Edge);
        f.press(Key::Right);
        assert_eq!(f.press(Key::Right), Outcome::Edge);
        assert_eq!(f.press(Key::Select), Outcome::Open(0, 1));
        assert_eq!(f.press(Key::Back), Outcome::Back);
    }

    #[test]
    fn empty_rows_are_skipped() {
        assert!(Focus::new(vec![row("a", 0)]).is_none());
        let mut f = Focus::new(vec![row("a", 1), row("empty", 0), row("c", 1)]).unwrap();
        f.press(Key::Down);
        assert_eq!(f.focused(), "c0");
    }
}
