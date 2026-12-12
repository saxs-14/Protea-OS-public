use super::*;

pub(crate) type SpreadsheetGrid = Vec<Vec<gtk::Entry>>;
pub(crate) const SPREADSHEET_COLS: usize = 8;
pub(crate) const SPREADSHEET_ROWS: usize = 15;
pub(crate) const SPREADSHEET_TIP: &str =
    "Type a value or a formula like =A1+B2*2 or =SUM(A1:A10). Formulas update when you leave a cell or press Enter.";

pub(crate) fn spreadsheet_path() -> std::path::PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        return std::path::PathBuf::from(home).join(".local/share/protea/spreadsheet.csv");
    }
    std::path::PathBuf::from(".protea/spreadsheet.csv")
}

/// Raw contents of every cell: the stored formula where a cell has one
/// (and is still showing that formula's last result), otherwise the
/// cell's own text. Also forgets a formula once the user has typed a
/// plain value over its result.
pub(crate) fn spreadsheet_raw(
    cells: &SpreadsheetGrid,
    formulas: &RefCell<Vec<Vec<Option<String>>>>,
    shown: &RefCell<Vec<Vec<String>>>,
) -> Vec<Vec<String>> {
    let mut formulas = formulas.borrow_mut();
    let shown = shown.borrow();
    let mut raw = Vec::with_capacity(SPREADSHEET_ROWS);
    for row in 0..SPREADSHEET_ROWS {
        let mut raw_row = Vec::with_capacity(SPREADSHEET_COLS);
        for col in 0..SPREADSHEET_COLS {
            let text = cells[row][col].text().to_string();
            if text.trim().starts_with('=') {
                formulas[row][col] = Some(text.clone());
                raw_row.push(text);
            } else if formulas[row][col].is_some() && text == shown[row][col] {
                raw_row.push(formulas[row][col].clone().unwrap_or_default());
            } else {
                formulas[row][col] = None;
                raw_row.push(text);
            }
        }
        raw.push(raw_row);
    }
    raw
}

/// Spreadsheet's real content: a fixed 8x15 grid of Entry cells, saved
/// and loaded as CSV (formulas are saved as formulas). Formulas use
/// protea_core::formula - precedence, parentheses, SUM/AVERAGE/MIN/MAX/
/// COUNT over ranges, formulas referencing formulas, cycle detection -
/// and recalculate when a cell loses focus, on Enter, or on Recalculate.
/// A formula cell shows its result; focusing it shows the formula again
/// for editing.
pub(crate) fn build_spreadsheet_page(
    back_label: &str,
    on_back: impl Fn() + 'static,
    show_toast: Rc<dyn Fn(&str)>,
) -> Box {
    let root = Box::new(Orientation::Vertical, 10);
    root.set_margin_top(16);
    root.set_margin_bottom(16);
    root.set_margin_start(16);
    root.set_margin_end(16);

    let title = Label::new(Some("Protea Spreadsheet"));
    title.add_css_class("title-2");
    root.append(&title);

    let scroller = gtk::ScrolledWindow::new();
    scroller.set_vexpand(true);
    let grid = gtk::Grid::new();
    grid.set_row_spacing(2);
    grid.set_column_spacing(2);

    for col in 0..SPREADSHEET_COLS {
        let letter = (b'A' + col as u8) as char;
        let header = Label::new(Some(&letter.to_string()));
        header.add_css_class("dim-label");
        grid.attach(&header, (col + 1) as i32, 0, 1, 1);
    }

    let mut cells: SpreadsheetGrid = Vec::with_capacity(SPREADSHEET_ROWS);
    for row in 0..SPREADSHEET_ROWS {
        let row_header = Label::new(Some(&(row + 1).to_string()));
        row_header.add_css_class("dim-label");
        grid.attach(&row_header, 0, (row + 1) as i32, 1, 1);

        let mut row_cells = Vec::with_capacity(SPREADSHEET_COLS);
        for col in 0..SPREADSHEET_COLS {
            let entry = gtk::Entry::new();
            entry.set_width_chars(8);
            set_accessible_label(
                &entry,
                &format!("Cell {}{}", (b'A' + col as u8) as char, row + 1),
            );
            grid.attach(&entry, (col + 1) as i32, (row + 1) as i32, 1, 1);
            row_cells.push(entry);
        }
        cells.push(row_cells);
    }

    scroller.set_child(Some(&grid));
    root.append(&scroller);

    let status = Label::new(Some(SPREADSHEET_TIP));
    status.add_css_class("dim-label");
    status.set_wrap(true);
    root.append(&status);

    let formulas: Rc<RefCell<Vec<Vec<Option<String>>>>> = Rc::new(RefCell::new(vec![
            vec![None; SPREADSHEET_COLS];
            SPREADSHEET_ROWS
        ]));
    let shown: Rc<RefCell<Vec<Vec<String>>>> =
        Rc::new(RefCell::new(vec![
            vec![String::new(); SPREADSHEET_COLS];
            SPREADSHEET_ROWS
        ]));

    let load_path = spreadsheet_path();
    if let Ok(text) = std::fs::read_to_string(&load_path) {
        for (row, line) in text.lines().enumerate().take(SPREADSHEET_ROWS) {
            let fields = csv_parse_line(line);
            for (col, field) in fields.into_iter().enumerate().take(SPREADSHEET_COLS) {
                cells[row][col].set_text(&field);
            }
        }
    }

    let actions = Box::new(Orientation::Horizontal, 8);
    let recalculate = Button::with_label("Recalculate");
    let save = Button::with_label("Save");
    save.add_css_class("suggested-action");
    let back = Button::with_label(back_label);
    actions.append(&recalculate);
    actions.append(&save);
    actions.append(&back);
    root.append(&actions);

    // Which cell is being edited (Entry::has_focus is false while typing,
    // since focus sits on the Entry's internal text widget).
    let editing: Rc<Cell<Option<(usize, usize)>>> = Rc::new(Cell::new(None));
    // Recalculates every formula. `announce` is true only for the
    // Recalculate button - the automatic recalcs on focus-out/Enter
    // stay quiet unless something errors.
    let recalc: Rc<dyn Fn(bool)> = {
        let editing = editing.clone();
        let cells = cells.clone();
        let formulas = formulas.clone();
        let shown = shown.clone();
        let status = status.clone();
        let toast_4 = show_toast.clone();
        Rc::new(move |announce: bool| {
            let raw = spreadsheet_raw(&cells, &formulas, &shown);
            let results = protea_core::formula::evaluate_sheet(&raw);
            let mut errors = 0;
            let mut shown = shown.borrow_mut();
            for row in 0..SPREADSHEET_ROWS {
                for col in 0..SPREADSHEET_COLS {
                    let Some(result) = results[row][col] else {
                        shown[row][col].clear();
                        continue;
                    };
                    let display = match result {
                        Ok(value) => format_number(value),
                        Err(error) => {
                            errors += 1;
                            error.to_string()
                        }
                    };
                    // Leave the formula visible in the cell being edited.
                    if editing.get() != Some((row, col)) {
                        cells[row][col].set_text(&display);
                    }
                    shown[row][col] = display;
                }
            }
            if errors > 0 {
                status.set_text(&format!(
                    "{errors} formula(s) could not be calculated: #ERR syntax, #REF! bad cell, #DIV/0! divide by zero, #VALUE! text in a sum, #CYCLE! circular reference."
                ));
            } else if announce {
                notify(&status, &*toast_4, "Recalculated.", false);
            } else if status.text().contains("could not be calculated") {
                status.set_text(SPREADSHEET_TIP);
            }
        })
    };

    for (row, row_cells) in cells.iter().enumerate() {
        for (col, cell) in row_cells.iter().enumerate() {
            let entry = cell.clone();
            let focus = gtk::EventControllerFocus::new();
            {
                // Focusing a formula cell swaps its result back to the
                // formula so it can be edited.
                let entry = entry.clone();
                let formulas = formulas.clone();
                let shown = shown.clone();
                let editing = editing.clone();
                focus.connect_enter(move |_| {
                    editing.set(Some((row, col)));
                    let formula = formulas.borrow()[row][col].clone();
                    if let Some(formula) = formula {
                        if entry.text() == shown.borrow()[row][col] {
                            entry.set_text(&formula);
                        }
                    }
                });
            }
            {
                let recalc = recalc.clone();
                let editing = editing.clone();
                focus.connect_leave(move |_| {
                    editing.set(None);
                    recalc(false);
                });
            }
            entry.add_controller(focus);
            let recalc = recalc.clone();
            entry.connect_activate(move |_| recalc(false));
        }
    }
    recalc(false);

    {
        let recalc = recalc.clone();
        recalculate.connect_clicked(move |_| recalc(true));
    }

    let save_cells = cells.clone();
    let save_formulas = formulas.clone();
    let save_shown = shown.clone();
    let save_status = status.clone();
    let toast_5 = show_toast.clone();
    save.connect_clicked(move |_| {
        // Formulas are saved as formulas, not their last results.
        let raw = spreadsheet_raw(&save_cells, &save_formulas, &save_shown);
        let lines: Vec<String> = raw
            .iter()
            .map(|row| {
                row.iter()
                    .map(|field| csv_escape(field))
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .collect();
        let text = lines.join("\n");
        let save_path = spreadsheet_path();
        if let Some(parent) = save_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::write(&save_path, text) {
            Ok(()) => notify(&save_status, &*toast_5, "Saved.", false),
            Err(error) => save_status.set_text(&format!("Could not save: {error}")),
        }
    });

    back.connect_clicked(move |_| on_back());

    root
}

/// Standalone `protea-desktop --app spreadsheet` debug entry point.
pub(crate) fn open_spreadsheet_window(app: &Application) {
    let window = ApplicationWindow::builder()
        .application(app)
        .title("Protea Spreadsheet")
        .default_width(640)
        .default_height(560)
        .build();

    let window_close = window.clone();
    let page = build_spreadsheet_page("Close", move || window_close.close(), no_toast());
    window.set_child(Some(&page));
    window.present();
}

pub(crate) fn csv_escape(field: &str) -> String {
    if field.contains(',') || field.contains('"') {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

pub(crate) fn csv_parse_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    current.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                }
            } else {
                current.push(ch);
            }
        } else {
            match ch {
                '"' => in_quotes = true,
                ',' => fields.push(std::mem::take(&mut current)),
                _ => current.push(ch),
            }
        }
    }
    fields.push(current);
    fields
}
