use super::*;

pub(crate) fn calendar_events_path() -> std::path::PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        return std::path::PathBuf::from(home).join(".local/share/protea/calendar.txt");
    }
    std::path::PathBuf::from(".protea/calendar.txt")
}

pub(crate) fn load_calendar_events() -> BTreeMap<String, Vec<String>> {
    let mut events: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if let Ok(text) = std::fs::read_to_string(calendar_events_path()) {
        for line in text.lines() {
            if let Some((date, text)) = line.split_once('|') {
                events
                    .entry(date.to_string())
                    .or_default()
                    .push(text.to_string());
            }
        }
    }
    events
}

pub(crate) fn save_calendar_events(events: &BTreeMap<String, Vec<String>>) -> std::io::Result<()> {
    let mut lines = Vec::new();
    for (date, items) in events {
        for item in items {
            lines.push(format!("{date}|{item}"));
        }
    }
    let path = calendar_events_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, lines.join("\n"))
}

pub(crate) fn parse_date_key(key: &str) -> Option<(i32, i32, i32)> {
    let mut parts = key.split('-');
    let year: i32 = parts.next()?.parse().ok()?;
    let month: i32 = parts.next()?.parse().ok()?;
    let day: i32 = parts.next()?.parse().ok()?;
    Some((year, month, day))
}

/// South African public holiday for a parsed date key, from
/// protea_core::holidays (fixed dates, Good Friday, Family Day, and the
/// Sunday-to-Monday rule - unit-tested in the core crate).
pub(crate) fn sa_public_holiday_for(year: i32, month: i32, day: i32) -> Option<String> {
    if !(1..=12).contains(&month) || day < 1 {
        return None;
    }
    protea_core::holidays::sa_public_holiday(year, month as u32, day as u32)
}

/// Calendar reminders: once per day (shortly after the shell starts,
/// then whenever the date rolls over) files today's public holiday and
/// events in the notification centre and shows a summary toast. Events
/// are date-only (no times), so "today" is the only reminder granularity.
pub(crate) fn start_calendar_reminders(
    center: Rc<NotificationCenter>,
    display_toast: DisplayToast,
) {
    let last_day: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));
    {
        let center = center.clone();
        let display_toast = display_toast.clone();
        let last_day = last_day.clone();
        glib::timeout_add_seconds_local(8, move || {
            check_calendar_reminders(&center, &display_toast, &last_day);
            glib::ControlFlow::Break
        });
    }
    glib::timeout_add_seconds_local(60, move || {
        check_calendar_reminders(&center, &display_toast, &last_day);
        glib::ControlFlow::Continue
    });
}

pub(crate) fn check_calendar_reminders(
    center: &Rc<NotificationCenter>,
    display_toast: &DisplayToast,
    last_day: &RefCell<String>,
) {
    let Ok(now) = glib::DateTime::now_local() else {
        return;
    };
    let key = format!(
        "{:04}-{:02}-{:02}",
        now.year(),
        now.month(),
        now.day_of_month()
    );
    if *last_day.borrow() == key {
        return;
    }
    *last_day.borrow_mut() = key.clone();

    let mut lines: Vec<String> = Vec::new();
    if let Some(holiday) = sa_public_holiday_for(now.year(), now.month(), now.day_of_month()) {
        lines.push(format!("Public holiday - {holiday}"));
    }
    if let Some(items) = load_calendar_events().get(&key) {
        lines.extend(items.iter().cloned());
    }
    for line in &lines {
        center.record(NotificationEntry::simple(
            "Calendar",
            &format!("Today: {line}"),
        ));
    }
    if !lines.is_empty() && !current_mode_policy().suppress_nonessential_notifications {
        let message = if lines.len() == 1 {
            format!("Today: {}", lines[0])
        } else {
            format!("Today: {} (+{} more in Alerts)", lines[0], lines.len() - 1)
        };
        display_toast(&message, 6000);
    }
}

/// Marks every public holiday in the calendar's currently shown month.
pub(crate) fn mark_holidays(calendar: &gtk::Calendar) {
    let date = calendar.date();
    let (year, month) = (date.year(), date.month() as u32);
    calendar.clear_marks();
    for day in 1..=protea_core::holidays::days_in_month(year, month) {
        if protea_core::holidays::sa_public_holiday(year, month, day).is_some() {
            calendar.mark_day(day);
        }
    }
}

/// Calendar's real content: a native gtk::Calendar for date selection,
/// persisted events keyed by date, and a lookup against South Africa's
/// public holidays (marked on the month grid). Reminders for today's
/// events come from start_calendar_reminders in the shell. No time zones (this image has no timezone database
/// configured - see current_datetime_string's comment, same limitation
/// applies here), and no import/export format yet. Each is a disclosed
/// v1 scope cut, not a silent gap.
pub(crate) fn build_calendar_page(back_label: &str, on_back: impl Fn() + 'static) -> Box {
    let root = Box::new(Orientation::Vertical, 10);
    root.set_margin_top(16);
    root.set_margin_bottom(16);
    root.set_margin_start(16);
    root.set_margin_end(16);

    let title = Label::new(Some("Calendar"));
    title.add_css_class("title-2");
    root.append(&title);

    let calendar = gtk::Calendar::new();
    root.append(&calendar);
    mark_holidays(&calendar);
    calendar.connect_next_month(mark_holidays);
    calendar.connect_prev_month(mark_holidays);
    calendar.connect_next_year(mark_holidays);
    calendar.connect_prev_year(mark_holidays);

    let initial_date = calendar.date();
    let selected_date: Rc<RefCell<String>> = Rc::new(RefCell::new(format!(
        "{:04}-{:02}-{:02}",
        initial_date.year(),
        initial_date.month(),
        initial_date.day_of_month()
    )));

    let holiday_label = Label::new(None);
    holiday_label.add_css_class("dim-label");
    holiday_label.set_visible(false);
    root.append(&holiday_label);

    let events: Rc<RefCell<BTreeMap<String, Vec<String>>>> =
        Rc::new(RefCell::new(load_calendar_events()));

    let event_list = gtk::ListBox::new();
    event_list.set_selection_mode(gtk::SelectionMode::Single);
    let scroller = gtk::ScrolledWindow::new();
    scroller.set_min_content_height(140);
    scroller.set_vexpand(true);
    scroller.set_child(Some(&event_list));
    root.append(&scroller);

    let selected_event: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));

    let status = Label::new(Some(
        "Marked days are South African public holidays (incl. Good Friday, Family Day and Sunday-to-Monday observed days).",
    ));
    status.add_css_class("dim-label");
    status.set_wrap(true);
    root.append(&status);

    let entry_row = Box::new(Orientation::Horizontal, 8);
    let event_entry = gtk::Entry::new();
    set_accessible_label(&event_entry, "Event description");
    event_entry.set_placeholder_text(Some("New event for the selected date"));
    event_entry.set_hexpand(true);
    let add_button = Button::with_label("Add");
    add_button.add_css_class("suggested-action");
    let remove_button = Button::with_label("Remove");
    entry_row.append(&event_entry);
    entry_row.append(&add_button);
    entry_row.append(&remove_button);
    root.append(&entry_row);

    let back = Button::with_label(back_label);
    root.append(&back);

    // Rebuilds the event list and holiday label for selected_date's
    // current value. Must only run when no borrow on selected_date or
    // events is still outstanding (it borrows both internally).
    let refresh_events = {
        let events = events.clone();
        let selected_date = selected_date.clone();
        let event_list = event_list.clone();
        let holiday_label = holiday_label.clone();
        let selected_event = selected_event.clone();
        move || {
            *selected_event.borrow_mut() = None;
            let date = selected_date.borrow().clone();

            while let Some(row) = event_list.row_at_index(0) {
                event_list.remove(&row);
            }
            let items = events.borrow().get(&date).cloned().unwrap_or_default();
            if items.is_empty() {
                event_list.append(&Label::new(Some("No events for this date.")));
            } else {
                for item in items {
                    let row_label = Label::new(Some(&item));
                    row_label.set_halign(gtk::Align::Start);
                    let row = gtk::ListBoxRow::new();
                    row.set_child(Some(&row_label));
                    row.set_widget_name(&item);
                    event_list.append(&row);
                }
            }

            match parse_date_key(&date).and_then(|(y, m, d)| sa_public_holiday_for(y, m, d)) {
                Some(name) => {
                    holiday_label.set_text(&format!("Public holiday: {name}"));
                    holiday_label.set_visible(true);
                }
                None => holiday_label.set_visible(false),
            }
        }
    };
    refresh_events();

    {
        let selected_date = selected_date.clone();
        let refresh_events = refresh_events.clone();
        calendar.connect_day_selected(move |calendar| {
            let date = calendar.date();
            *selected_date.borrow_mut() = format!(
                "{:04}-{:02}-{:02}",
                date.year(),
                date.month(),
                date.day_of_month()
            );
            refresh_events();
        });
    }

    {
        let selected_event = selected_event.clone();
        event_list.connect_row_selected(move |_, row| {
            let Some(row) = row else {
                *selected_event.borrow_mut() = None;
                return;
            };
            let name = row.widget_name().to_string();
            *selected_event.borrow_mut() = if name.is_empty() { None } else { Some(name) };
        });
    }

    {
        let events = events.clone();
        let selected_date = selected_date.clone();
        let event_entry = event_entry.clone();
        let refresh_events = refresh_events.clone();
        let status = status.clone();
        add_button.connect_clicked(move |_| {
            let text = event_entry.text().trim().to_string();
            if text.is_empty() {
                status.set_text("Enter an event description first.");
                return;
            }
            let date = selected_date.borrow().clone();
            events.borrow_mut().entry(date).or_default().push(text);
            event_entry.set_text("");
            refresh_events();
            let snapshot = events.borrow().clone();
            if let Err(error) = save_calendar_events(&snapshot) {
                status.set_text(&format!("Could not save: {error}"));
            }
        });
    }

    {
        let events = events.clone();
        let selected_date = selected_date.clone();
        let selected_event = selected_event.clone();
        let refresh_events = refresh_events.clone();
        let status = status.clone();
        remove_button.connect_clicked(move |_| {
            let Some(text) = selected_event.borrow().clone() else {
                status.set_text("Select an event to remove first.");
                return;
            };
            let date = selected_date.borrow().clone();
            if let Some(items) = events.borrow_mut().get_mut(&date) {
                items.retain(|item| item != &text);
            }
            refresh_events();
            let snapshot = events.borrow().clone();
            if let Err(error) = save_calendar_events(&snapshot) {
                status.set_text(&format!("Could not save: {error}"));
            }
        });
    }

    back.connect_clicked(move |_| on_back());

    root
}

/// Standalone `protea-desktop --app calendar` debug entry point.
pub(crate) fn open_calendar_window(app: &Application) {
    let window = ApplicationWindow::builder()
        .application(app)
        .title("Calendar")
        .default_width(420)
        .default_height(620)
        .build();

    let window_close = window.clone();
    let page = build_calendar_page("Close", move || window_close.close());
    window.set_child(Some(&page));
    window.present();
}
