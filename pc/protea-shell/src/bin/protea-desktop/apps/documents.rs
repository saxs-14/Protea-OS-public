use super::*;

pub(crate) fn document_path() -> std::path::PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        return std::path::PathBuf::from(home).join(".local/share/protea/document.txt");
    }
    std::path::PathBuf::from(".protea/document.txt")
}

/// Formatting sidecar for document.txt: one "<tag> <start> <end>" line
/// per bold/italic/underline range, in character offsets.
pub(crate) fn document_format_path() -> std::path::PathBuf {
    document_path().with_extension("fmt")
}

pub(crate) const DOCUMENT_TAGS: [&str; 3] = ["bold", "italic", "underline"];

/// Character-offset ranges covered by a tag, in buffer order.
pub(crate) fn tag_ranges(buffer: &gtk::TextBuffer, tag: &gtk::TextTag) -> Vec<(i32, i32)> {
    let mut ranges = Vec::new();
    let mut iter = buffer.start_iter();
    loop {
        if !iter.has_tag(tag) && !iter.forward_to_tag_toggle(Some(tag)) {
            break;
        }
        if !iter.has_tag(tag) {
            // A toggle that isn't a start can only be the buffer end.
            break;
        }
        let start = iter.offset();
        if !iter.forward_to_tag_toggle(Some(tag)) {
            ranges.push((start, buffer.end_iter().offset()));
            break;
        }
        ranges.push((start, iter.offset()));
    }
    ranges
}

pub(crate) fn serialize_document_format(buffer: &gtk::TextBuffer) -> String {
    let table = buffer.tag_table();
    let mut lines = Vec::new();
    for name in DOCUMENT_TAGS {
        if let Some(tag) = table.lookup(name) {
            for (start, end) in tag_ranges(buffer, &tag) {
                lines.push(format!("{name} {start} {end}"));
            }
        }
    }
    lines.join("\n")
}

/// Re-applies saved ranges, ignoring unknown tags and clamping offsets
/// (the .txt could have been edited outside Documents).
pub(crate) fn apply_document_format(buffer: &gtk::TextBuffer, text: &str) {
    let length = buffer.end_iter().offset();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let (Some(name), Some(start), Some(end)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if !DOCUMENT_TAGS.contains(&name) {
            continue;
        }
        let (Ok(start), Ok(end)) = (start.parse::<i32>(), end.parse::<i32>()) else {
            continue;
        };
        let (start, end) = (start.clamp(0, length), end.clamp(0, length));
        if start < end {
            buffer.apply_tag_by_name(
                name,
                &buffer.iter_at_offset(start),
                &buffer.iter_at_offset(end),
            );
        }
    }
}

/// Documents' real content: a word-processor-lite TextView with
/// Bold/Italic/Underline toggles applied live via GtkTextTag. The text
/// is saved as plain document.txt (readable anywhere) and the formatting
/// as ranges in a document.fmt sidecar, so both survive a reopen. No
/// ODF/DOCX import/export - there's no document-format library in this
/// image or workspace.
pub(crate) fn build_document_page(
    back_label: &str,
    on_back: impl Fn() + 'static,
    show_toast: Rc<dyn Fn(&str)>,
) -> Box {
    let path = document_path();

    let root = Box::new(Orientation::Vertical, 10);
    root.set_margin_top(16);
    root.set_margin_bottom(16);
    root.set_margin_start(16);
    root.set_margin_end(16);

    let title = Label::new(Some("Protea Documents"));
    title.add_css_class("title-2");
    root.append(&title);

    let toolbar = Box::new(Orientation::Horizontal, 6);
    let bold_button = ToggleButton::with_label("B");
    let italic_button = ToggleButton::with_label("I");
    let underline_button = ToggleButton::with_label("U");
    set_accessible_label(&bold_button, "Bold");
    set_accessible_label(&italic_button, "Italic");
    set_accessible_label(&underline_button, "Underline");
    toolbar.append(&bold_button);
    toolbar.append(&italic_button);
    toolbar.append(&underline_button);
    root.append(&toolbar);

    let scroller = gtk::ScrolledWindow::new();
    scroller.set_vexpand(true);
    let text_view = gtk::TextView::new();
    set_accessible_label(&text_view, "Document text");
    text_view.set_wrap_mode(gtk::WrapMode::WordChar);
    let buffer = text_view.buffer();
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    buffer.set_text(&existing);

    let tag_table = buffer.tag_table();
    let bold_tag = gtk::TextTag::builder().name("bold").weight(700).build();
    tag_table.add(&bold_tag);
    let italic_tag = gtk::TextTag::builder()
        .name("italic")
        .style(gtk::pango::Style::Italic)
        .build();
    tag_table.add(&italic_tag);
    let underline_tag = gtk::TextTag::builder()
        .name("underline")
        .underline(gtk::pango::Underline::Single)
        .build();
    tag_table.add(&underline_tag);
    if let Ok(format) = std::fs::read_to_string(document_format_path()) {
        apply_document_format(&buffer, &format);
    }

    for (button, tag) in [
        (&bold_button, &bold_tag),
        (&italic_button, &italic_tag),
        (&underline_button, &underline_tag),
    ] {
        let buffer = buffer.clone();
        let tag = tag.clone();
        button.connect_toggled(move |button| {
            if let Some((start, end)) = buffer.selection_bounds() {
                if button.is_active() {
                    buffer.apply_tag(&tag, &start, &end);
                } else {
                    buffer.remove_tag(&tag, &start, &end);
                }
            }
        });
    }

    scroller.set_child(Some(&text_view));
    root.append(&scroller);

    let status = Label::new(Some(
        "Select text, then use B / I / U. Text and formatting are both saved.",
    ));
    status.add_css_class("dim-label");
    status.set_wrap(true);
    root.append(&status);

    let actions = Box::new(Orientation::Horizontal, 8);
    let save = Button::with_label("Save");
    save.add_css_class("suggested-action");
    let back = Button::with_label(back_label);
    actions.append(&save);
    actions.append(&back);
    root.append(&actions);

    let save_path = path.clone();
    let save_buffer = buffer.clone();
    let save_status = status.clone();
    let toast_3 = show_toast.clone();
    save.connect_clicked(move |_| {
        let (start, end) = (save_buffer.start_iter(), save_buffer.end_iter());
        let text = save_buffer.text(&start, &end, false);
        if let Some(parent) = save_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let result = std::fs::write(&save_path, text.as_str()).and_then(|()| {
            std::fs::write(
                document_format_path(),
                serialize_document_format(&save_buffer),
            )
        });
        match result {
            Ok(()) => notify(&save_status, &*toast_3, "Saved.", false),
            Err(error) => save_status.set_text(&format!("Could not save: {error}")),
        }
    });

    back.connect_clicked(move |_| on_back());

    root
}

/// Standalone `protea-desktop --app documents` debug entry point.
pub(crate) fn open_document_window(app: &Application) {
    let window = ApplicationWindow::builder()
        .application(app)
        .title("Protea Documents")
        .default_width(560)
        .default_height(600)
        .build();

    let window_close = window.clone();
    let page = build_document_page("Close", move || window_close.close(), no_toast());
    window.set_child(Some(&page));
    window.present();
}
