use super::*;

pub(crate) type CalculatorState = Rc<RefCell<(f64, Option<char>, String)>>;

/// Calculator's real content, shared by the in-shell "calculator" stack
/// page and the standalone `--app calculator` debug window.
pub(crate) fn build_calculator_page(back_label: &str, on_back: impl Fn() + 'static) -> Box {
    let root = Box::new(Orientation::Vertical, 10);
    root.set_margin_top(16);
    root.set_margin_bottom(16);
    root.set_margin_start(16);
    root.set_margin_end(16);

    let header = Box::new(Orientation::Horizontal, 8);
    let back = Button::with_label(back_label);
    header.append(&back);
    root.append(&header);

    let display = Label::new(Some("0"));
    display.set_halign(gtk::Align::End);
    display.add_css_class("title-2");
    root.append(&display);

    let state: CalculatorState = Rc::new(RefCell::new((0.0, None, String::new())));

    let grid = gtk::Grid::new();
    grid.set_row_spacing(6);
    grid.set_column_spacing(6);
    grid.set_vexpand(true);

    let buttons: [(&str, i32, i32); 16] = [
        ("7", 0, 0),
        ("8", 1, 0),
        ("9", 2, 0),
        ("/", 3, 0),
        ("4", 0, 1),
        ("5", 1, 1),
        ("6", 2, 1),
        ("*", 3, 1),
        ("1", 0, 2),
        ("2", 1, 2),
        ("3", 2, 2),
        ("-", 3, 2),
        ("0", 0, 3),
        ("C", 1, 3),
        ("=", 2, 3),
        ("+", 3, 3),
    ];

    for (label, col, row) in buttons {
        let button = Button::with_label(label);
        let spoken = match label {
            "/" => "Divide",
            "*" => "Multiply",
            "-" => "Minus",
            "+" => "Plus",
            "=" => "Equals",
            "C" => "Clear",
            digit => digit,
        };
        set_accessible_label(&button, spoken);
        button.set_hexpand(true);
        button.set_vexpand(true);
        let state = state.clone();
        let display = display.clone();
        let input = label.to_string();
        button.connect_clicked(move |_| {
            calculator_handle_input(&state, &display, &input);
        });
        grid.attach(&button, col, row, 1, 1);
    }

    root.append(&grid);
    back.connect_clicked(move |_| on_back());
    root
}

/// Standalone `protea-desktop --app calculator` debug entry point.
pub(crate) fn open_calculator_window(app: &Application) {
    let window = ApplicationWindow::builder()
        .application(app)
        .title("Bala — Calculator")
        .default_width(300)
        .default_height(420)
        .resizable(false)
        .build();

    let window_close = window.clone();
    let page = build_calculator_page("Close", move || window_close.close());
    window.set_child(Some(&page));
    window.present();
}

pub(crate) fn calculator_handle_input(state: &CalculatorState, display: &Label, input: &str) {
    let mut s = state.borrow_mut();
    match input {
        "C" => {
            s.0 = 0.0;
            s.1 = None;
            s.2.clear();
            display.set_text("0");
        }
        "+" | "-" | "*" | "/" => {
            let entry: f64 = s.2.parse().unwrap_or(0.0);
            apply_pending(&mut s, entry);
            s.1 = input.chars().next();
            s.2.clear();
            display.set_text(&format_number(s.0));
        }
        "=" => {
            let entry: f64 = s.2.parse().unwrap_or(0.0);
            apply_pending(&mut s, entry);
            s.1 = None;
            s.2.clear();
            display.set_text(&format_number(s.0));
        }
        digit => {
            s.2.push_str(digit);
            display.set_text(&s.2);
        }
    }
}

pub(crate) fn apply_pending(s: &mut (f64, Option<char>, String), entry: f64) {
    match s.1 {
        Some('+') => s.0 += entry,
        Some('-') => s.0 -= entry,
        Some('*') => s.0 *= entry,
        Some('/') if entry != 0.0 => s.0 /= entry,
        None => s.0 = entry,
        _ => {}
    }
}

pub(crate) fn format_number(n: f64) -> String {
    if (n - n.trunc()).abs() < f64::EPSILON {
        format!("{}", n as i64)
    } else {
        format!("{:.4}", n)
    }
}
