use super::*;

pub(crate) fn pdf_documents_dir() -> std::path::PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        return std::path::PathBuf::from(home).join("Documents");
    }
    std::path::PathBuf::from("Documents")
}

pub(crate) fn scan_pdfs() -> Vec<std::path::PathBuf> {
    let mut pdfs: Vec<std::path::PathBuf> = std::fs::read_dir(pdf_documents_dir())
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| ext.to_ascii_lowercase())
                == Some("pdf".to_string())
        })
        .collect();
    pdfs.sort();
    pdfs
}

pub(crate) fn pdf_preview_path() -> std::path::PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        return std::path::PathBuf::from(home).join(".cache/protea/pdf-preview");
    }
    std::path::PathBuf::from(".protea/pdf-preview")
}

/// Rasterises one page of `pdf` to a fixed-path PNG via poppler-utils'
/// `pdftoppm`, overwriting it each time. `-singlefile` is what makes
/// the output name predictable: without it, pdftoppm appends a
/// page-number suffix whose padding depends on the document's total
/// page count, which would have to be parsed from pdfinfo's output
/// first - this sidesteps that entirely. Returns Err("no such page")
/// (not a crash) when the page doesn't exist, which is how page
/// navigation knows it's gone past the end.
pub(crate) fn render_pdf_page(
    pdf: &std::path::Path,
    page: u32,
    dpi: u32,
) -> Result<std::path::PathBuf, String> {
    let output_base = pdf_preview_path();
    if let Some(parent) = output_base.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let output = std::process::Command::new("pdftoppm")
        .args([
            "-singlefile",
            "-png",
            "-f",
            &page.to_string(),
            "-l",
            &page.to_string(),
            "-r",
            &dpi.to_string(),
        ])
        .arg(pdf)
        .arg(&output_base)
        .output()
        .map_err(|e| format!("could not run pdftoppm: {e}"))?;

    let png_path = output_base.with_extension("png");
    if output.status.success() && png_path.is_file() {
        Ok(png_path)
    } else {
        Err("no such page".to_string())
    }
}

/// Total page count from poppler-utils' `pdfinfo` ("Pages: N").
pub(crate) fn pdf_page_count(pdf: &std::path::Path) -> Option<u32> {
    let output = std::process::Command::new("pdfinfo")
        .arg(pdf)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .find_map(|line| line.strip_prefix("Pages:"))
        .and_then(|value| value.trim().parse().ok())
}

/// Text of every page via poppler-utils' `pdftotext`, which separates
/// pages with a form feed. Index 0 is page 1.
pub(crate) fn pdf_page_texts(pdf: &std::path::Path) -> Result<Vec<String>, String> {
    let output = std::process::Command::new("pdftotext")
        .arg(pdf)
        .arg("-")
        .output()
        .map_err(|e| format!("could not run pdftotext: {e}"))?;
    if !output.status.success() {
        return Err("pdftotext could not read this file".to_string());
    }
    let text = String::from_utf8_lossy(&output.stdout);
    Ok(text
        .split('\u{c}')
        .map(|page| page.to_lowercase())
        .collect())
}

/// First page after `from_page` (wrapping around) whose text contains
/// `needle` (already lowercased).
pub(crate) fn find_in_pages(pages: &[String], needle: &str, from_page: u32) -> Option<u32> {
    let count = pages.len() as u32;
    (1..=count)
        .map(|step| (from_page + step - 1) % count + 1)
        .find(|page| pages[(*page - 1) as usize].contains(needle))
}

pub(crate) const PDF_DEFAULT_DPI: u32 = 100;

/// PDF Viewer's real content: lists ~/Documents/*.pdf and renders the
/// current page as a PNG via pdftoppm - not poppler-glib bound into
/// Rust, a far less-proven dependency than gstreamer-rs already is
/// here. Page X of N (pdfinfo), go-to-page, zoom (re-renders at a
/// different DPI inside a scrolled view), and Find (pdftotext, case-
/// insensitive, jumps to the next page containing the text). One page
/// at a time - no continuous scroll or text selection.
pub(crate) fn build_pdf_viewer_page(back_label: &str, on_back: impl Fn() + 'static) -> Box {
    let root = Box::new(Orientation::Vertical, 10);
    root.set_margin_top(16);
    root.set_margin_bottom(16);
    root.set_margin_start(16);
    root.set_margin_end(16);

    let title = Label::new(Some("PDF Viewer"));
    title.add_css_class("title-2");
    root.append(&title);

    let pdfs = scan_pdfs();
    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::Single);
    if pdfs.is_empty() {
        list.append(&Label::new(Some(&format!(
            "No PDF files found in {}.",
            pdf_documents_dir().display()
        ))));
    } else {
        for path in &pdfs {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("?")
                .to_string();
            let row_label = Label::new(Some(&name));
            row_label.set_halign(gtk::Align::Start);
            let row = gtk::ListBoxRow::new();
            row.set_child(Some(&row_label));
            row.set_widget_name(&path.to_string_lossy());
            list.append(&row);
        }
    }
    let list_scroller = gtk::ScrolledWindow::new();
    list_scroller.set_min_content_height(120);
    list_scroller.set_child(Some(&list));
    root.append(&list_scroller);

    let picture = gtk::Picture::new();
    // Shown at its rendered size (the DPI decides that) and scrolled,
    // so zooming in actually enlarges the page.
    picture.set_can_shrink(false);
    picture.set_halign(gtk::Align::Center);
    let page_scroller = gtk::ScrolledWindow::new();
    page_scroller.set_vexpand(true);
    page_scroller.set_child(Some(&picture));
    root.append(&page_scroller);

    let page_label = Label::new(Some("No document open."));
    page_label.add_css_class("dim-label");
    page_label.set_wrap(true);
    root.append(&page_label);

    let nav_row = Box::new(Orientation::Horizontal, 8);
    let prev_button = Button::with_label("Previous Page");
    let next_button = Button::with_label("Next Page");
    let page_entry = gtk::Entry::new();
    set_accessible_label(&page_entry, "Page number");
    page_entry.set_placeholder_text(Some("Page"));
    page_entry.set_width_chars(5);
    let go_button = Button::with_label("Go");
    let zoom_out_button = Button::with_label("Zoom Out");
    let zoom_in_button = Button::with_label("Zoom In");
    nav_row.append(&prev_button);
    nav_row.append(&next_button);
    nav_row.append(&page_entry);
    nav_row.append(&go_button);
    nav_row.append(&zoom_out_button);
    nav_row.append(&zoom_in_button);
    root.append(&nav_row);

    let find_row = Box::new(Orientation::Horizontal, 8);
    let find_entry = gtk::Entry::new();
    set_accessible_label(&find_entry, "Find in document");
    find_entry.set_placeholder_text(Some("Find text in this document"));
    find_entry.set_hexpand(true);
    let find_button = Button::with_label("Find Next");
    find_row.append(&find_entry);
    find_row.append(&find_button);
    root.append(&find_row);

    let back = Button::with_label(back_label);
    root.append(&back);

    let current_pdf: Rc<RefCell<Option<std::path::PathBuf>>> = Rc::new(RefCell::new(None));
    let current_page: Rc<RefCell<u32>> = Rc::new(RefCell::new(1));
    let page_count: Rc<Cell<Option<u32>>> = Rc::new(Cell::new(None));
    let dpi: Rc<Cell<u32>> = Rc::new(Cell::new(PDF_DEFAULT_DPI));
    // pdftotext output for the open document, extracted on first Find.
    let page_texts: Rc<RefCell<Option<Vec<String>>>> = Rc::new(RefCell::new(None));

    let show_page = {
        let current_pdf = current_pdf.clone();
        let current_page = current_page.clone();
        let page_count = page_count.clone();
        let dpi = dpi.clone();
        let picture = picture.clone();
        let page_label = page_label.clone();
        move || {
            let Some(pdf) = current_pdf.borrow().clone() else {
                return;
            };
            let page = *current_page.borrow();
            match render_pdf_page(&pdf, page, dpi.get()) {
                Ok(png_path) => match gtk::gdk_pixbuf::Pixbuf::from_file(&png_path) {
                    Ok(pixbuf) => {
                        display_pixbuf(&picture, &pixbuf);
                        let of_total = page_count
                            .get()
                            .map(|n| format!(" of {n}"))
                            .unwrap_or_default();
                        page_label.set_text(&format!(
                            "{} - page {}{} - zoom {}%",
                            pdf.file_name().and_then(|n| n.to_str()).unwrap_or("?"),
                            page,
                            of_total,
                            dpi.get() * 100 / PDF_DEFAULT_DPI
                        ));
                    }
                    Err(error) => page_label
                        .set_text(&format!("Rendered page but could not display it: {error}")),
                },
                Err(error) => {
                    page_label.set_text(&format!("Could not render page {page}: {error}"))
                }
            }
        }
    };

    {
        let current_pdf = current_pdf.clone();
        let current_page = current_page.clone();
        let show_page = show_page.clone();
        let page_count = page_count.clone();
        let page_texts = page_texts.clone();
        list.connect_row_activated(move |_, row| {
            let path_text = row.widget_name().to_string();
            if path_text.is_empty() {
                return;
            }
            let path = std::path::PathBuf::from(path_text);
            page_count.set(pdf_page_count(&path));
            *page_texts.borrow_mut() = None;
            *current_pdf.borrow_mut() = Some(path);
            *current_page.borrow_mut() = 1;
            show_page();
        });
    }

    {
        let current_page = current_page.clone();
        let show_page = show_page.clone();
        let page_label = page_label.clone();
        prev_button.connect_clicked(move |_| {
            let mut page = current_page.borrow_mut();
            if *page > 1 {
                *page -= 1;
                drop(page);
                show_page();
            } else {
                drop(page);
                page_label.set_text("Already at the first page.");
            }
        });
    }

    {
        let current_pdf = current_pdf.clone();
        let current_page = current_page.clone();
        let show_page = show_page.clone();
        let page_label = page_label.clone();
        let page_count = page_count.clone();
        let dpi = dpi.clone();
        next_button.connect_clicked(move |_| {
            let Some(pdf) = current_pdf.borrow().clone() else {
                page_label.set_text("Open a document first.");
                return;
            };
            let next_page = *current_page.borrow() + 1;
            let past_end = match page_count.get() {
                Some(total) => next_page > total,
                // No pdfinfo answer: probe by rendering.
                None => render_pdf_page(&pdf, next_page, dpi.get()).is_err(),
            };
            if past_end {
                page_label.set_text("Already at the last page.");
            } else {
                *current_page.borrow_mut() = next_page;
                show_page();
            }
        });
    }

    let go_to_page: Rc<dyn Fn()> = {
        let current_pdf = current_pdf.clone();
        let current_page = current_page.clone();
        let page_count = page_count.clone();
        let page_entry = page_entry.clone();
        let page_label = page_label.clone();
        let show_page = show_page.clone();
        Rc::new(move || {
            if current_pdf.borrow().is_none() {
                page_label.set_text("Open a document first.");
                return;
            }
            let Ok(page) = page_entry.text().trim().parse::<u32>() else {
                page_label.set_text("Enter a page number.");
                return;
            };
            let total = page_count.get().unwrap_or(u32::MAX);
            if page == 0 || page > total {
                page_label.set_text(&format!("There is no page {page}."));
                return;
            }
            *current_page.borrow_mut() = page;
            show_page();
        })
    };
    {
        let go_to_page = go_to_page.clone();
        go_button.connect_clicked(move |_| go_to_page());
    }
    page_entry.connect_activate(move |_| go_to_page());

    for (button, step) in [(&zoom_out_button, -25i32), (&zoom_in_button, 25i32)] {
        let dpi = dpi.clone();
        let current_pdf = current_pdf.clone();
        let show_page = show_page.clone();
        button.connect_clicked(move |_| {
            let next = (dpi.get() as i32 + step).clamp(50, 300) as u32;
            dpi.set(next);
            if current_pdf.borrow().is_some() {
                show_page();
            }
        });
    }

    let find_next: Rc<dyn Fn()> = {
        let current_pdf = current_pdf.clone();
        let current_page = current_page.clone();
        let page_texts = page_texts.clone();
        let find_entry = find_entry.clone();
        let page_label = page_label.clone();
        let show_page = show_page.clone();
        Rc::new(move || {
            let Some(pdf) = current_pdf.borrow().clone() else {
                page_label.set_text("Open a document first.");
                return;
            };
            let needle = find_entry.text().trim().to_lowercase();
            if needle.is_empty() {
                page_label.set_text("Type something to find.");
                return;
            }
            if page_texts.borrow().is_none() {
                match pdf_page_texts(&pdf) {
                    Ok(texts) => *page_texts.borrow_mut() = Some(texts),
                    Err(error) => {
                        page_label.set_text(&format!("Search unavailable: {error}"));
                        return;
                    }
                }
            }
            let found = page_texts
                .borrow()
                .as_ref()
                .and_then(|pages| find_in_pages(pages, &needle, *current_page.borrow()));
            match found {
                Some(page) => {
                    *current_page.borrow_mut() = page;
                    show_page();
                    page_label.set_text(&format!("{} - found on page {page}", page_label.text()));
                }
                None => {
                    page_label.set_text(&format!("\"{needle}\" was not found in this document."))
                }
            }
        })
    };
    {
        let find_next = find_next.clone();
        find_button.connect_clicked(move |_| find_next());
    }
    find_entry.connect_activate(move |_| find_next());

    back.connect_clicked(move |_| on_back());

    root
}

/// Standalone `protea-desktop --app pdfviewer` debug entry point.
pub(crate) fn open_pdf_viewer_window(app: &Application) {
    let window = ApplicationWindow::builder()
        .application(app)
        .title("PDF Viewer")
        .default_width(560)
        .default_height(680)
        .build();

    let window_close = window.clone();
    let page = build_pdf_viewer_page("Close", move || window_close.close());
    window.set_child(Some(&page));
    window.present();
}
