use super::*;

pub(crate) fn notes_path() -> std::path::PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        return std::path::PathBuf::from(home).join(".local/share/protea/notes.txt");
    }
    std::path::PathBuf::from(".protea/notes.txt")
}

/// Notes' real content, shared by the in-shell "notes" stack page and the
/// standalone `--app notes` debug window.
pub(crate) fn build_notes_page(
    back_label: &str,
    on_back: impl Fn() + 'static,
    show_toast: Rc<dyn Fn(&str)>,
) -> Box {
    let path = notes_path();

    let root = Box::new(Orientation::Vertical, 10);
    root.set_margin_top(16);
    root.set_margin_bottom(16);
    root.set_margin_start(16);
    root.set_margin_end(16);

    let title = Label::new(Some("Ngwala Notes"));
    title.add_css_class("title-2");
    root.append(&title);

    let scroller = gtk::ScrolledWindow::new();
    scroller.set_vexpand(true);
    let text_view = gtk::TextView::new();
    set_accessible_label(&text_view, "Note text");
    text_view.set_wrap_mode(gtk::WrapMode::WordChar);
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    text_view.buffer().set_text(&existing);
    scroller.set_child(Some(&text_view));
    root.append(&scroller);

    let status = Label::new(Some("Notes are saved locally to your Protea profile."));
    status.add_css_class("dim-label");
    root.append(&status);

    let actions = Box::new(Orientation::Horizontal, 8);
    let save = Button::with_label("Save");
    save.add_css_class("suggested-action");
    let back = Button::with_label(back_label);
    actions.append(&save);
    actions.append(&back);
    root.append(&actions);

    let save_path = path.clone();
    let save_buffer = text_view.buffer();
    let save_status = status.clone();
    let toast_2 = show_toast.clone();
    save.connect_clicked(move |_| {
        let (start, end) = (save_buffer.start_iter(), save_buffer.end_iter());
        let text = save_buffer.text(&start, &end, false);
        if let Some(parent) = save_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::write(&save_path, text.as_str()) {
            Ok(()) => notify(&save_status, &*toast_2, "Saved.", false),
            Err(error) => save_status.set_text(&format!("Could not save: {error}")),
        }
    });

    back.connect_clicked(move |_| on_back());

    root
}

/// Standalone `protea-desktop --app notes` debug entry point.
pub(crate) fn open_notes_window(app: &Application) {
    let window = ApplicationWindow::builder()
        .application(app)
        .title("Ngwala — Notes")
        .default_width(480)
        .default_height(560)
        .build();

    let window_close = window.clone();
    let page = build_notes_page("Close", move || window_close.close(), no_toast());
    window.set_child(Some(&page));
    window.present();
}
