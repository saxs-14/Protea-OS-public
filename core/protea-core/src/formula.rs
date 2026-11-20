//! Spreadsheet formula engine.
//!
//! Evaluates a whole grid of raw cell contents at once. A cell whose
//! text starts with `=` is a formula; everything else is a plain value.
//! Supported formula syntax:
//!
//! - numbers, `A1`-style references (column letters, 1-based row)
//! - `+ - * /` with normal precedence, unary minus, parentheses
//! - `SUM`, `AVERAGE` (or `AVG`), `MIN`, `MAX`, `COUNT` taking any mix
//!   of ranges (`A1:B3`) and expressions, separated by commas
//!
//! Formulas may reference other formulas (resolved recursively, each
//! cell computed once); reference cycles are reported as errors rather
//! than recursing forever.

use std::fmt;

/// Why a formula could not be evaluated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormulaError {
    /// Malformed formula text.
    Syntax,
    /// Reference outside the grid, or an unparseable reference.
    Reference,
    /// Division by zero.
    DivideByZero,
    /// Arithmetic on a cell that holds non-numeric text.
    Value,
    /// The formula depends on itself, directly or indirectly.
    Cycle,
}

impl fmt::Display for FormulaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            FormulaError::Syntax => "#ERR",
            FormulaError::Reference => "#REF!",
            FormulaError::DivideByZero => "#DIV/0!",
            FormulaError::Value => "#VALUE!",
            FormulaError::Cycle => "#CYCLE!",
        };
        f.write_str(text)
    }
}

/// Parses an `A1`-style reference into zero-based (column, row).
/// Columns may be several letters (`AA1` is column 26).
pub fn parse_cell_ref(text: &str) -> Option<(usize, usize)> {
    let text = text.trim();
    let letters: String = text
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .collect();
    let digits = &text[letters.len()..];
    if letters.is_empty() || digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let mut col = 0usize;
    for c in letters.chars() {
        col = col
            .checked_mul(26)?
            .checked_add((c.to_ascii_uppercase() as u8 - b'A') as usize + 1)?;
    }
    let row: usize = digits.parse().ok()?;
    if row == 0 {
        return None;
    }
    Some((col - 1, row - 1))
}

#[derive(Clone, Copy)]
enum CellValue {
    Number(f64),
    Empty,
    Text,
}

#[derive(Clone, Copy)]
enum State {
    Unvisited,
    InProgress,
    Done(Result<f64, FormulaError>),
}

struct Sheet<'a> {
    raw: &'a [Vec<String>],
    state: Vec<Vec<State>>,
}

impl<'a> Sheet<'a> {
    fn raw_at(&self, col: usize, row: usize) -> Option<&'a str> {
        self.raw
            .get(row)
            .and_then(|r| r.get(col))
            .map(|s| s.as_str())
    }

    fn formula_result(&mut self, col: usize, row: usize) -> Result<f64, FormulaError> {
        match self.state[row][col] {
            State::Done(result) => return result,
            State::InProgress => return Err(FormulaError::Cycle),
            State::Unvisited => {}
        }
        self.state[row][col] = State::InProgress;
        let text = self.raw_at(col, row).unwrap_or("");
        let body = text.trim().strip_prefix('=').unwrap_or("");
        let result = Parser::new(body, self).parse_formula();
        self.state[row][col] = State::Done(result);
        result
    }

    fn value(&mut self, col: usize, row: usize) -> Result<CellValue, FormulaError> {
        let Some(text) = self.raw_at(col, row) else {
            return Err(FormulaError::Reference);
        };
        let trimmed = text.trim();
        if trimmed.starts_with('=') {
            return self.formula_result(col, row).map(CellValue::Number);
        }
        if trimmed.is_empty() {
            return Ok(CellValue::Empty);
        }
        Ok(trimmed
            .parse::<f64>()
            .map(CellValue::Number)
            .unwrap_or(CellValue::Text))
    }
}

struct Parser<'s, 'a> {
    chars: Vec<char>,
    pos: usize,
    sheet: &'s mut Sheet<'a>,
}

impl<'s, 'a> Parser<'s, 'a> {
    fn new(text: &str, sheet: &'s mut Sheet<'a>) -> Self {
        Parser {
            chars: text.chars().collect(),
            pos: 0,
            sheet,
        }
    }

    fn skip_spaces(&mut self) {
        while self.chars.get(self.pos).is_some_and(|c| c.is_whitespace()) {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<char> {
        self.skip_spaces();
        self.chars.get(self.pos).copied()
    }

    fn eat(&mut self, expected: char) -> bool {
        if self.peek() == Some(expected) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn parse_formula(&mut self) -> Result<f64, FormulaError> {
        let value = self.expression()?;
        if self.peek().is_some() {
            return Err(FormulaError::Syntax);
        }
        if value.is_finite() {
            Ok(value)
        } else {
            Err(FormulaError::Value)
        }
    }

    fn expression(&mut self) -> Result<f64, FormulaError> {
        let mut value = self.term()?;
        loop {
            if self.eat('+') {
                value += self.term()?;
            } else if self.eat('-') {
                value -= self.term()?;
            } else {
                return Ok(value);
            }
        }
    }

    fn term(&mut self) -> Result<f64, FormulaError> {
        let mut value = self.factor()?;
        loop {
            if self.eat('*') {
                value *= self.factor()?;
            } else if self.eat('/') {
                let divisor = self.factor()?;
                if divisor == 0.0 {
                    return Err(FormulaError::DivideByZero);
                }
                value /= divisor;
            } else {
                return Ok(value);
            }
        }
    }

    fn factor(&mut self) -> Result<f64, FormulaError> {
        match self.peek() {
            Some('-') => {
                self.pos += 1;
                Ok(-self.factor()?)
            }
            Some('+') => {
                self.pos += 1;
                self.factor()
            }
            Some('(') => {
                self.pos += 1;
                let value = self.expression()?;
                if !self.eat(')') {
                    return Err(FormulaError::Syntax);
                }
                Ok(value)
            }
            Some(c) if c.is_ascii_digit() || c == '.' => self.number(),
            Some(c) if c.is_ascii_alphabetic() => {
                let word = self.word();
                if self.peek() == Some('(') {
                    self.pos += 1;
                    return self.function(&word);
                }
                let (col, row) = parse_cell_ref(&word).ok_or(FormulaError::Reference)?;
                match self.sheet.value(col, row)? {
                    CellValue::Number(n) => Ok(n),
                    CellValue::Empty => Ok(0.0),
                    CellValue::Text => Err(FormulaError::Value),
                }
            }
            _ => Err(FormulaError::Syntax),
        }
    }

    fn number(&mut self) -> Result<f64, FormulaError> {
        let start = self.pos;
        while self
            .chars
            .get(self.pos)
            .is_some_and(|c| c.is_ascii_digit() || *c == '.')
        {
            self.pos += 1;
        }
        let text: String = self.chars[start..self.pos].iter().collect();
        text.parse::<f64>().map_err(|_| FormulaError::Syntax)
    }

    /// Letters followed by digits: a function name or a cell reference.
    fn word(&mut self) -> String {
        let start = self.pos;
        while self
            .chars
            .get(self.pos)
            .is_some_and(|c| c.is_ascii_alphanumeric())
        {
            self.pos += 1;
        }
        self.chars[start..self.pos].iter().collect()
    }

    /// One function argument: a range expands to the numeric cells in
    /// it (empty and text cells are skipped); anything else is a single
    /// expression value.
    fn argument(&mut self, values: &mut Vec<f64>) -> Result<(), FormulaError> {
        let saved = self.pos;
        if self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
            let first = self.word();
            if let (Some(start), true) = (parse_cell_ref(&first), self.eat(':')) {
                let second = self.word();
                let end = parse_cell_ref(&second).ok_or(FormulaError::Reference)?;
                let (col_lo, col_hi) = (start.0.min(end.0), start.0.max(end.0));
                let (row_lo, row_hi) = (start.1.min(end.1), start.1.max(end.1));
                for row in row_lo..=row_hi {
                    for col in col_lo..=col_hi {
                        if let CellValue::Number(n) = self.sheet.value(col, row)? {
                            values.push(n);
                        }
                    }
                }
                return Ok(());
            }
        }
        self.pos = saved;
        values.push(self.expression()?);
        Ok(())
    }

    fn function(&mut self, name: &str) -> Result<f64, FormulaError> {
        let mut values = Vec::new();
        if !self.eat(')') {
            loop {
                self.argument(&mut values)?;
                if self.eat(')') {
                    break;
                }
                if !self.eat(',') {
                    return Err(FormulaError::Syntax);
                }
            }
        }
        match name.to_ascii_uppercase().as_str() {
            "SUM" => Ok(values.iter().sum()),
            "AVERAGE" | "AVG" => {
                if values.is_empty() {
                    Err(FormulaError::DivideByZero)
                } else {
                    Ok(values.iter().sum::<f64>() / values.len() as f64)
                }
            }
            // MIN/MAX of nothing is 0, matching common spreadsheets.
            "MIN" if values.is_empty() => Ok(0.0),
            "MAX" if values.is_empty() => Ok(0.0),
            "MIN" => Ok(values.iter().copied().fold(f64::INFINITY, f64::min)),
            "MAX" => Ok(values.iter().copied().fold(f64::NEG_INFINITY, f64::max)),
            "COUNT" => Ok(values.len() as f64),
            _ => Err(FormulaError::Syntax),
        }
    }
}

/// Evaluates every formula in a grid of raw cell text (rows of
/// columns). The result has the same shape: `None` for plain cells,
/// `Some(result)` for formula cells.
pub fn evaluate_sheet(raw: &[Vec<String>]) -> Vec<Vec<Option<Result<f64, FormulaError>>>> {
    let mut sheet = Sheet {
        raw,
        state: raw
            .iter()
            .map(|row| vec![State::Unvisited; row.len()])
            .collect(),
    };
    let mut results = Vec::with_capacity(raw.len());
    for (row_index, row) in raw.iter().enumerate() {
        let mut row_results = Vec::with_capacity(row.len());
        for (col_index, text) in row.iter().enumerate() {
            if text.trim().starts_with('=') {
                row_results.push(Some(sheet.formula_result(col_index, row_index)));
            } else {
                row_results.push(None);
            }
        }
        results.push(row_results);
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(rows: &[&[&str]]) -> Vec<Vec<String>> {
        rows.iter()
            .map(|row| row.iter().map(|cell| cell.to_string()).collect())
            .collect()
    }

    fn eval_one(formula: &str) -> Result<f64, FormulaError> {
        let raw = grid(&[&[formula]]);
        evaluate_sheet(&raw)[0][0].unwrap()
    }

    #[test]
    fn references() {
        assert_eq!(parse_cell_ref("A1"), Some((0, 0)));
        assert_eq!(parse_cell_ref("h15"), Some((7, 14)));
        assert_eq!(parse_cell_ref("AA3"), Some((26, 2)));
        assert_eq!(parse_cell_ref("A0"), None);
        assert_eq!(parse_cell_ref("1A"), None);
        assert_eq!(parse_cell_ref("A"), None);
    }

    #[test]
    fn arithmetic_precedence_and_parentheses() {
        assert_eq!(eval_one("=1+2*3"), Ok(7.0));
        assert_eq!(eval_one("=(1+2)*3"), Ok(9.0));
        assert_eq!(eval_one("=10-4-3"), Ok(3.0));
        assert_eq!(eval_one("=-5+2"), Ok(-3.0));
        assert_eq!(eval_one("= 8 / 4 / 2"), Ok(1.0));
        assert_eq!(eval_one("=2*-3"), Ok(-6.0));
    }

    #[test]
    fn errors() {
        assert_eq!(eval_one("=1/0"), Err(FormulaError::DivideByZero));
        assert_eq!(eval_one("=1+"), Err(FormulaError::Syntax));
        assert_eq!(eval_one("=(1+2"), Err(FormulaError::Syntax));
        assert_eq!(eval_one("=Z99"), Err(FormulaError::Reference));
        assert_eq!(eval_one("=NOPE(1)"), Err(FormulaError::Syntax));
    }

    #[test]
    fn cell_references_and_chains() {
        let raw = grid(&[&["2", "=A1*10", "=B1+A1"], &["", "hello", "=A2+1"]]);
        let results = evaluate_sheet(&raw);
        assert_eq!(results[0][0], None);
        assert_eq!(results[0][1], Some(Ok(20.0)));
        assert_eq!(results[0][2], Some(Ok(22.0)));
        // Empty cell counts as 0.
        assert_eq!(results[1][2], Some(Ok(1.0)));
    }

    #[test]
    fn text_in_arithmetic_is_a_value_error() {
        let raw = grid(&[&["hello", "=A1+1"]]);
        assert_eq!(evaluate_sheet(&raw)[0][1], Some(Err(FormulaError::Value)));
    }

    #[test]
    fn functions_over_ranges() {
        let raw = grid(&[
            &["1", "2", "=SUM(A1:B2)"],
            &["3", "x", "=AVERAGE(A1:B2)"],
            &["", "", "=MAX(A1:A2, 10)"],
            &["", "", "=COUNT(A1:B2)"],
            &["", "", "=min(B1, A2)"],
        ]);
        let results = evaluate_sheet(&raw);
        assert_eq!(results[0][2], Some(Ok(6.0)));
        assert_eq!(results[1][2], Some(Ok(2.0)));
        assert_eq!(results[2][2], Some(Ok(10.0)));
        assert_eq!(results[3][2], Some(Ok(3.0)));
        assert_eq!(results[4][2], Some(Ok(2.0)));
    }

    #[test]
    fn cycles_are_detected() {
        let raw = grid(&[&["=B1", "=A1", "=C1+1"]]);
        let results = evaluate_sheet(&raw);
        assert_eq!(results[0][0], Some(Err(FormulaError::Cycle)));
        assert_eq!(results[0][1], Some(Err(FormulaError::Cycle)));
        assert_eq!(results[0][2], Some(Err(FormulaError::Cycle)));
    }

    #[test]
    fn errors_propagate_through_references() {
        let raw = grid(&[&["=1/0", "=A1+1"]]);
        let results = evaluate_sheet(&raw);
        assert_eq!(results[0][1], Some(Err(FormulaError::DivideByZero)));
    }

    #[test]
    fn display_strings() {
        assert_eq!(FormulaError::DivideByZero.to_string(), "#DIV/0!");
        assert_eq!(FormulaError::Cycle.to_string(), "#CYCLE!");
    }
}
