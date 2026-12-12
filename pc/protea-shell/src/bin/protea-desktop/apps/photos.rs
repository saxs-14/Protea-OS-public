use super::*;

/// A crop selection in widget coordinates: (start x, start y, end x, end y).
type DragRect = (f64, f64, f64, f64);

pub(crate) fn photos_dir() -> std::path::PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        return std::path::PathBuf::from(home).join("Pictures");
    }
    std::path::PathBuf::from("Pictures")
}

pub(crate) fn scan_photos() -> Vec<std::path::PathBuf> {
    let mut photos: Vec<std::path::PathBuf> = std::fs::read_dir(photos_dir())
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            matches!(
                path.extension()
                    .and_then(|ext| ext.to_str())
                    .map(|ext| ext.to_ascii_lowercase())
                    .as_deref(),
                Some("jpg") | Some("jpeg") | Some("png")
            )
        })
        .collect();
    photos.sort();
    photos
}

pub(crate) fn display_pixbuf(picture: &gtk::Picture, pixbuf: &gtk::gdk_pixbuf::Pixbuf) {
    let texture = gtk::gdk::Texture::for_pixbuf(pixbuf);
    picture.set_paintable(Some(&texture));
}

/// Where the image is drawn inside a gtk::Picture of the given size:
/// (x offset, y offset, scale). Picture's default content-fit is
/// "contain" - scaled to fit, aspect kept, centred - so selection
/// coordinates on the widget map back to image pixels through this.
pub(crate) fn picture_image_placement(
    widget_w: f64,
    widget_h: f64,
    image_w: f64,
    image_h: f64,
) -> (f64, f64, f64) {
    if image_w <= 0.0 || image_h <= 0.0 || widget_w <= 0.0 || widget_h <= 0.0 {
        return (0.0, 0.0, 1.0);
    }
    let scale = (widget_w / image_w).min(widget_h / image_h);
    let (drawn_w, drawn_h) = (image_w * scale, image_h * scale);
    (
        (widget_w - drawn_w) / 2.0,
        (widget_h - drawn_h) / 2.0,
        scale,
    )
}

/// Photos' real content: browse ~/Pictures, view the selected image,
/// rotate it 90 degrees at a time, drag on the image to select a region
/// and crop to it, and export the result as a new file - never
/// overwriting the original. The selection rectangle is drawn with
/// plain Cairo on a DrawingArea overlaid on the picture (no text in
/// the draw func, same safe path as the splash screen).
///
/// gdk-pixbuf is a more C-shaped API than the rest of GTK4; if
/// exporting doesn't work on the device, check save_edited_copy first.
pub(crate) fn build_photos_page(
    back_label: &str,
    on_back: impl Fn() + 'static,
    show_toast: Rc<dyn Fn(&str)>,
) -> Box {
    let root = Box::new(Orientation::Vertical, 10);
    root.set_margin_top(16);
    root.set_margin_bottom(16);
    root.set_margin_start(16);
    root.set_margin_end(16);

    let title = Label::new(Some("Photos"));
    title.add_css_class("title-2");
    root.append(&title);

    let photos = scan_photos();
    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::Single);
    if photos.is_empty() {
        list.append(&Label::new(Some(&format!(
            "No JPEG/PNG images found in {}.",
            photos_dir().display()
        ))));
    } else {
        for path in &photos {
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
    picture.set_vexpand(true);
    // Selection in widget coordinates: (start x, start y, end x, end y).
    let selection: Rc<Cell<Option<DragRect>>> = Rc::new(Cell::new(None));
    let selection_area = gtk::DrawingArea::new();
    {
        let selection = selection.clone();
        selection_area.set_draw_func(move |_area, cr, width, height| {
            let Some((x0, y0, x1, y1)) = selection.get() else {
                return;
            };
            let (left, top) = (x0.min(x1), y0.min(y1));
            let (sel_w, sel_h) = ((x1 - x0).abs(), (y1 - y0).abs());
            // Dim everything outside the selection, then outline it.
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.45);
            cr.rectangle(0.0, 0.0, width as f64, height as f64);
            cr.rectangle(left, top, sel_w, sel_h);
            cr.set_fill_rule(gtk::cairo::FillRule::EvenOdd);
            let _ = cr.fill();
            cr.set_source_rgba(0.9569, 0.9137, 0.7569, 1.0);
            cr.set_line_width(2.0);
            cr.rectangle(left, top, sel_w, sel_h);
            let _ = cr.stroke();
        });
    }
    {
        let drag = gtk::GestureDrag::new();
        let start: Rc<Cell<(f64, f64)>> = Rc::new(Cell::new((0.0, 0.0)));
        {
            let start = start.clone();
            let selection = selection.clone();
            let selection_area = selection_area.clone();
            drag.connect_drag_begin(move |_, x, y| {
                start.set((x, y));
                selection.set(None);
                selection_area.queue_draw();
            });
        }
        {
            let selection = selection.clone();
            let selection_area = selection_area.clone();
            drag.connect_drag_update(move |_, dx, dy| {
                let (x, y) = start.get();
                selection.set(Some((x, y, x + dx, y + dy)));
                selection_area.queue_draw();
            });
        }
        selection_area.add_controller(drag);
    }
    let picture_overlay = gtk::Overlay::new();
    picture_overlay.set_vexpand(true);
    picture_overlay.set_child(Some(&picture));
    picture_overlay.add_overlay(&selection_area);
    root.append(&picture_overlay);

    let status = Label::new(Some("Select an image to view it."));
    status.add_css_class("dim-label");
    status.set_wrap(true);
    root.append(&status);

    let actions = Box::new(Orientation::Horizontal, 8);
    let rotate_left_button = Button::with_label("Rotate Left");
    let rotate_right_button = Button::with_label("Rotate Right");
    let crop_button = Button::with_label("Crop to Selection");
    let save_copy_button = Button::with_label("Save Edited Copy");
    save_copy_button.add_css_class("suggested-action");
    actions.append(&rotate_left_button);
    actions.append(&rotate_right_button);
    actions.append(&crop_button);
    actions.append(&save_copy_button);
    root.append(&actions);

    let back = Button::with_label(back_label);
    root.append(&back);

    let current_path: Rc<RefCell<Option<std::path::PathBuf>>> = Rc::new(RefCell::new(None));
    let current_pixbuf: Rc<RefCell<Option<gtk::gdk_pixbuf::Pixbuf>>> = Rc::new(RefCell::new(None));

    {
        let current_path = current_path.clone();
        let current_pixbuf = current_pixbuf.clone();
        let picture = picture.clone();
        let status = status.clone();
        let selection = selection.clone();
        let selection_area = selection_area.clone();
        list.connect_row_activated(move |_, row| {
            selection.set(None);
            selection_area.queue_draw();
            let path_text = row.widget_name().to_string();
            if path_text.is_empty() {
                return;
            }
            let path = std::path::PathBuf::from(&path_text);
            match gtk::gdk_pixbuf::Pixbuf::from_file(&path) {
                Ok(pixbuf) => {
                    display_pixbuf(&picture, &pixbuf);
                    *current_pixbuf.borrow_mut() = Some(pixbuf);
                    *current_path.borrow_mut() = Some(path.clone());
                    status.set_text(&format!(
                        "Viewing: {} - drag on the image to select an area to crop.",
                        path.file_name().and_then(|n| n.to_str()).unwrap_or("?")
                    ));
                }
                Err(error) => status.set_text(&format!("Could not open image: {error}")),
            }
        });
    }

    for (button, rotation) in [
        (
            &rotate_left_button,
            gtk::gdk_pixbuf::PixbufRotation::Counterclockwise,
        ),
        (
            &rotate_right_button,
            gtk::gdk_pixbuf::PixbufRotation::Clockwise,
        ),
    ] {
        let current_pixbuf = current_pixbuf.clone();
        let picture = picture.clone();
        let status = status.clone();
        let selection = selection.clone();
        let selection_area = selection_area.clone();
        button.connect_clicked(move |_| {
            selection.set(None);
            selection_area.queue_draw();
            let rotated = {
                let current = current_pixbuf.borrow();
                match current.as_ref() {
                    Some(pixbuf) => pixbuf.rotate_simple(rotation),
                    None => {
                        status.set_text("Select an image first.");
                        None
                    }
                }
            };
            if let Some(rotated) = rotated {
                display_pixbuf(&picture, &rotated);
                *current_pixbuf.borrow_mut() = Some(rotated);
            }
        });
    }

    {
        let current_pixbuf = current_pixbuf.clone();
        let picture = picture.clone();
        let status = status.clone();
        let selection = selection.clone();
        let selection_area = selection_area.clone();
        crop_button.connect_clicked(move |_| {
            let Some(pixbuf) = current_pixbuf.borrow().clone() else {
                status.set_text("Select an image first.");
                return;
            };
            let Some((x0, y0, x1, y1)) = selection.get() else {
                status.set_text("Drag on the image to select the area to keep first.");
                return;
            };
            let (image_w, image_h) = (pixbuf.width() as f64, pixbuf.height() as f64);
            let (offset_x, offset_y, scale) = picture_image_placement(
                picture.width() as f64,
                picture.height() as f64,
                image_w,
                image_h,
            );
            let to_image_x = |x: f64| ((x - offset_x) / scale).clamp(0.0, image_w);
            let to_image_y = |y: f64| ((y - offset_y) / scale).clamp(0.0, image_h);
            let (left, right) = (to_image_x(x0.min(x1)), to_image_x(x0.max(x1)));
            let (top, bottom) = (to_image_y(y0.min(y1)), to_image_y(y0.max(y1)));
            let (crop_x, crop_y) = (left.floor() as i32, top.floor() as i32);
            let crop_w = (right.ceil() as i32 - crop_x).min(pixbuf.width() - crop_x);
            let crop_h = (bottom.ceil() as i32 - crop_y).min(pixbuf.height() - crop_y);
            if crop_w < 2 || crop_h < 2 {
                status.set_text(
                    "Selection is too small (or outside the image) - drag a larger area.",
                );
                return;
            }
            // new_subpixbuf shares the parent's pixels; copy() detaches it
            // so later rotations/crops don't keep the full original alive.
            let cropped = pixbuf.new_subpixbuf(crop_x, crop_y, crop_w, crop_h);
            let cropped = cropped.copy().unwrap_or(cropped);
            display_pixbuf(&picture, &cropped);
            *current_pixbuf.borrow_mut() = Some(cropped);
            selection.set(None);
            selection_area.queue_draw();
            status.set_text(&format!(
                "Cropped to {crop_w} x {crop_h}. Use Save Edited Copy to keep it."
            ));
        });
    }

    {
        let current_path = current_path.clone();
        let current_pixbuf = current_pixbuf.clone();
        let status = status.clone();
        let toast_8 = show_toast.clone();
        save_copy_button.connect_clicked(move |_| {
            let Some(original) = current_path.borrow().clone() else {
                status.set_text("Select an image first.");
                return;
            };
            let Some(pixbuf) = current_pixbuf.borrow().clone() else {
                status.set_text("Select an image first.");
                return;
            };
            match save_edited_copy(&original, &pixbuf) {
                Ok(new_path) => notify(
                    &status,
                    &*toast_8,
                    &format!("Saved edited copy: {}", new_path.display()),
                    false,
                ),
                Err(error) => status.set_text(&format!("Could not save copy: {error}")),
            }
        });
    }

    back.connect_clicked(move |_| on_back());

    root
}

/// Saves `pixbuf` as a new file next to `original`, named
/// "<stem>-edited.<ext>" so the original is never overwritten. Picks
/// jpeg/png for gdk-pixbuf's `type_` argument from the original's own
/// extension, defaulting to png for anything else.
pub(crate) fn save_edited_copy(
    original: &std::path::Path,
    pixbuf: &gtk::gdk_pixbuf::Pixbuf,
) -> Result<std::path::PathBuf, String> {
    let stem = original
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("photo");
    let ext = original
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("png")
        .to_ascii_lowercase();
    let format = if ext == "jpg" || ext == "jpeg" {
        "jpeg"
    } else {
        "png"
    };
    let new_name = format!("{stem}-edited.{ext}");
    let new_path = original.with_file_name(new_name);

    pixbuf
        .savev(&new_path, format, &[])
        .map_err(|error| error.to_string())?;
    Ok(new_path)
}

/// Standalone `protea-desktop --app photos` debug entry point.
pub(crate) fn open_photos_window(app: &Application) {
    let window = ApplicationWindow::builder()
        .application(app)
        .title("Photos")
        .default_width(560)
        .default_height(640)
        .build();

    let window_close = window.clone();
    let page = build_photos_page("Close", move || window_close.close(), no_toast());
    window.set_child(Some(&page));
    window.present();
}
