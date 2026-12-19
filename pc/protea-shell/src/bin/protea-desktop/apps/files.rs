use super::*;

pub(crate) fn files_home_dir() -> std::path::PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        return std::path::PathBuf::from(home);
    }
    std::path::PathBuf::from("/")
}

/// Lists one directory's immediate entries (not recursive), folders
/// first then files, both alphabetical case-insensitively. Silently
/// skips entries read_dir can't stat (permission issues, races) rather
/// than failing the whole listing.
pub(crate) fn list_directory(dir: &std::path::Path) -> Vec<(String, bool)> {
    let mut entries: Vec<(String, bool)> = std::fs::read_dir(dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().to_string();
            let is_dir = entry.file_type().ok()?.is_dir();
            Some((name, is_dir))
        })
        .collect();
    entries.sort_by(|a, b| match (a.1, b.1) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase()),
    });
    entries
}

/// Files' real content: browse/navigate the filesystem, rename, delete
/// (confirmed), copy/move single files, and preview plain-text files
/// inline. There is no desktop-wide "default app" handler in this
/// minimal image, and Notes/Documents are each hardcoded to their own
/// fixed file rather than an arbitrary path - so "open" here means an
/// inline read-only text preview, not handing the file to another
/// Protea app. Copy is files-only (std::fs::copy has no directory
/// form); move uses std::fs::rename, which also works on directories
/// but only within the same filesystem - both limitations are
/// disclosed in the status line when they're hit, not hidden.
pub(crate) fn build_files_page(
    back_label: &str,
    on_back: impl Fn() + 'static,
    show_toast: Rc<dyn Fn(&str)>,
) -> Box {
    let root = Box::new(Orientation::Vertical, 10);
    root.set_margin_top(16);
    root.set_margin_bottom(16);
    root.set_margin_start(16);
    root.set_margin_end(16);

    let title = Label::new(Some("Files"));
    title.add_css_class("title-2");
    root.append(&title);

    let current_dir: Rc<RefCell<std::path::PathBuf>> = Rc::new(RefCell::new(files_home_dir()));

    let nav_row = Box::new(Orientation::Horizontal, 6);
    let up_button = Button::with_label("Up");
    let home_button = Button::with_label("Home");
    let path_entry = gtk::Entry::new();
    set_accessible_label(&path_entry, "Folder path");
    path_entry.set_hexpand(true);
    path_entry.set_text(&current_dir.borrow().to_string_lossy());
    nav_row.append(&up_button);
    nav_row.append(&home_button);
    nav_row.append(&path_entry);
    root.append(&nav_row);

    // Quick-access shortcuts for removable media, only if something is
    // already mounted there. This image has no udisks2/automount
    // daemon, so there is no detection of newly inserted media - just
    // a shortcut to the standard mount points if they exist.
    let shortcuts = Box::new(Orientation::Horizontal, 6);
    for (label, path) in [
        ("Media", std::path::PathBuf::from("/media")),
        ("Run Media", std::path::PathBuf::from("/run/media")),
    ] {
        if path.is_dir() {
            let button = Button::with_label(label);
            button.set_widget_name(&path.to_string_lossy());
            shortcuts.append(&button);
        }
    }
    if shortcuts.first_child().is_some() {
        root.append(&shortcuts);
    }

    let search = SearchEntry::new();
    set_accessible_label(&search, "Search files");
    search.set_placeholder_text(Some("Filter this folder"));
    root.append(&search);

    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::Single);
    let scroller = gtk::ScrolledWindow::new();
    scroller.set_vexpand(true);
    scroller.set_child(Some(&list));
    root.append(&scroller);

    let preview = gtk::TextView::new();
    set_accessible_label(&preview, "File preview");
    preview.set_editable(false);
    preview.set_wrap_mode(gtk::WrapMode::WordChar);
    let preview_scroller = gtk::ScrolledWindow::new();
    preview_scroller.set_min_content_height(100);
    preview_scroller.set_child(Some(&preview));
    root.append(&preview_scroller);

    let status = Label::new(Some(
        "Double-click a folder to open it, a file to preview it.",
    ));
    status.add_css_class("dim-label");
    status.set_wrap(true);
    root.append(&status);

    let rename_row = Box::new(Orientation::Horizontal, 8);
    let rename_entry = gtk::Entry::new();
    set_accessible_label(&rename_entry, "New name");
    rename_entry.set_placeholder_text(Some("New name"));
    rename_entry.set_hexpand(true);
    let rename_button = Button::with_label("Rename");
    let delete_button = Button::with_label("Delete");
    let trash_button = Button::with_label("Trash");
    rename_row.append(&rename_entry);
    rename_row.append(&rename_button);
    rename_row.append(&delete_button);
    rename_row.append(&trash_button);
    root.append(&rename_row);

    let move_row = Box::new(Orientation::Horizontal, 8);
    let destination_entry = gtk::Entry::new();
    set_accessible_label(&destination_entry, "Destination folder");
    destination_entry.set_placeholder_text(Some("Destination folder"));
    destination_entry.set_hexpand(true);
    let copy_button = Button::with_label("Copy to");
    let move_button = Button::with_label("Move to");
    move_row.append(&destination_entry);
    move_row.append(&copy_button);
    move_row.append(&move_button);
    root.append(&move_row);

    let back = Button::with_label(back_label);
    root.append(&back);

    let selected_name: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));

    // Rebuilds the list for current_dir's current value - shared by
    // navigation, rename, delete, copy, and move. Must only be called
    // when no RefCell borrow on current_dir is still outstanding (it
    // takes its own immutable borrow internally).
    let refresh = {
        let current_dir = current_dir.clone();
        let list = list.clone();
        let path_entry = path_entry.clone();
        let selected_name = selected_name.clone();
        move || {
            *selected_name.borrow_mut() = None;
            path_entry.set_text(&current_dir.borrow().to_string_lossy());
            while let Some(row) = list.row_at_index(0) {
                list.remove(&row);
            }
            let entries = list_directory(&current_dir.borrow());
            if entries.is_empty() {
                list.append(&Label::new(Some("(empty folder)")));
            }
            for (name, is_dir) in entries {
                let text = if is_dir {
                    format!("[DIR] {name}")
                } else {
                    name.clone()
                };
                let row_label = Label::new(Some(&text));
                row_label.set_halign(gtk::Align::Start);
                let row = gtk::ListBoxRow::new();
                row.set_child(Some(&row_label));
                row.set_widget_name(&name);
                list.append(&row);
            }
        }
    };
    refresh();

    {
        let current_dir = current_dir.clone();
        let refresh = refresh.clone();
        up_button.connect_clicked(move |_| {
            {
                let mut dir = current_dir.borrow_mut();
                if let Some(parent) = dir.parent() {
                    *dir = parent.to_path_buf();
                }
            }
            refresh();
        });
    }

    {
        let current_dir = current_dir.clone();
        let refresh = refresh.clone();
        home_button.connect_clicked(move |_| {
            *current_dir.borrow_mut() = files_home_dir();
            refresh();
        });
    }

    let mut shortcut_child = shortcuts.first_child();
    while let Some(widget) = shortcut_child {
        let next = widget.next_sibling();
        if let Ok(button) = widget.downcast::<Button>() {
            let current_dir = current_dir.clone();
            let refresh = refresh.clone();
            button.connect_clicked(move |button| {
                *current_dir.borrow_mut() =
                    std::path::PathBuf::from(button.widget_name().to_string());
                refresh();
            });
        }
        shortcut_child = next;
    }

    {
        let current_dir = current_dir.clone();
        let refresh = refresh.clone();
        let status = status.clone();
        path_entry.connect_activate(move |entry| {
            let typed = std::path::PathBuf::from(entry.text().to_string());
            if typed.is_dir() {
                *current_dir.borrow_mut() = typed;
                refresh();
            } else {
                status.set_text("Not a folder.");
            }
        });
    }

    {
        let list_for_filter = list.clone();
        search.connect_search_changed(move |entry| {
            let query = entry.text().to_string().to_ascii_lowercase();
            list_for_filter.set_filter_func(move |row| {
                query.is_empty() || row.widget_name().to_ascii_lowercase().contains(&query)
            });
        });
    }

    {
        let current_dir = current_dir.clone();
        let selected_name = selected_name.clone();
        let preview = preview.clone();
        let status = status.clone();
        list.connect_row_selected(move |_, row| {
            let Some(row) = row else {
                *selected_name.borrow_mut() = None;
                return;
            };
            let name = row.widget_name().to_string();
            if name.is_empty() {
                return;
            }
            *selected_name.borrow_mut() = Some(name.clone());
            let full_path = current_dir.borrow().join(&name);
            if full_path.is_dir() {
                preview.buffer().set_text("(folder - double-click to open)");
            } else {
                match std::fs::read_to_string(&full_path) {
                    Ok(text) => preview.buffer().set_text(&text),
                    Err(_) => preview
                        .buffer()
                        .set_text("(no text preview available for this file)"),
                }
            }
            status.set_text(&format!("Selected: {name}"));
        });
    }

    {
        let current_dir = current_dir.clone();
        let refresh = refresh.clone();
        list.connect_row_activated(move |_, row| {
            let name = row.widget_name().to_string();
            if name.is_empty() {
                return;
            }
            let full_path = current_dir.borrow().join(&name);
            if full_path.is_dir() {
                *current_dir.borrow_mut() = full_path;
                refresh();
            }
        });
    }

    {
        let current_dir = current_dir.clone();
        let selected_name = selected_name.clone();
        let rename_entry = rename_entry.clone();
        let refresh = refresh.clone();
        let status = status.clone();
        rename_button.connect_clicked(move |_| {
            let Some(old_name) = selected_name.borrow().clone() else {
                status.set_text("Select something to rename first.");
                return;
            };
            let new_name = rename_entry.text().trim().to_string();
            if new_name.is_empty() {
                status.set_text("Enter a new name first.");
                return;
            }
            let dir = current_dir.borrow().clone();
            match std::fs::rename(dir.join(&old_name), dir.join(&new_name)) {
                Ok(()) => {
                    rename_entry.set_text("");
                    refresh();
                }
                Err(error) => status.set_text(&format!("Could not rename: {error}")),
            }
        });
    }

    {
        let current_dir = current_dir.clone();
        let selected_name = selected_name.clone();
        let refresh = refresh.clone();
        let status = status.clone();
        delete_button.connect_clicked(move |_| {
            let Some(name) = selected_name.borrow().clone() else {
                status.set_text("Select something to delete first.");
                return;
            };
            let target = current_dir.borrow().join(&name);

            let dialog = gtk::MessageDialog::builder()
                .text(format!("Move \"{name}\" to the Trash?"))
                .secondary_text("You can restore it from the Trash until the Trash is emptied.")
                .buttons(gtk::ButtonsType::Cancel)
                .build();
            dialog.add_button("Move to Trash", gtk::ResponseType::Accept);

            let refresh = refresh.clone();
            let status = status.clone();
            dialog.connect_response(move |dialog, response| {
                dialog.close();
                if response != gtk::ResponseType::Accept {
                    return;
                }
                match user_trash().trash(&target, unix_seconds()) {
                    Ok(_) => {
                        status.set_text("Moved to the Trash.");
                        refresh();
                    }
                    Err(error) => status.set_text(&format!("Could not move to the Trash: {error}")),
                }
            });
            dialog.present();
        });
    }

    // Trash: a popover listing what was deleted, with Restore per item
    // and Empty Trash (asks first; that one cannot be undone).
    {
        let popover = gtk::Popover::new();
        popover.set_parent(&trash_button);
        let refresh = refresh.clone();
        let status = status.clone();
        trash_button.connect_clicked(move |_| {
            let content = Box::new(Orientation::Vertical, 6);
            content.set_margin_top(8);
            content.set_margin_bottom(8);
            content.set_margin_start(8);
            content.set_margin_end(8);
            let items = user_trash().list().unwrap_or_default();
            if items.is_empty() {
                content.append(&Label::new(Some("The Trash is empty.")));
            }
            for item in items {
                let row = Box::new(Orientation::Horizontal, 8);
                let label = Label::new(Some(&format!(
                    "{}  ({})",
                    item.original_path.display(),
                    item.deleted_at.replace('T', " ")
                )));
                label.set_hexpand(true);
                label.set_xalign(0.0);
                label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
                label.set_max_width_chars(48);
                let restore = Button::with_label("Restore");
                set_accessible_label(
                    &restore,
                    &format!("Restore {}", item.original_path.display()),
                );
                let refresh = refresh.clone();
                let status = status.clone();
                let popover_for_restore = popover.clone();
                restore.connect_clicked(move |_| {
                    popover_for_restore.popdown();
                    match user_trash().restore(&item.trash_name) {
                        Ok(path) => {
                            status.set_text(&format!("Restored to {}.", path.display()));
                            refresh();
                        }
                        Err(error) => status.set_text(&format!("Could not restore: {error}")),
                    }
                });
                row.append(&label);
                row.append(&restore);
                content.append(&row);
            }
            let empty = Button::with_label("Empty Trash");
            empty.add_css_class("destructive-action");
            {
                let status = status.clone();
                let popover_for_empty = popover.clone();
                empty.connect_clicked(move |_| {
                    popover_for_empty.popdown();
                    let dialog = gtk::MessageDialog::builder()
                        .text("Empty the Trash?")
                        .secondary_text(
                            "Everything in it is deleted for good. This cannot be undone.",
                        )
                        .buttons(gtk::ButtonsType::Cancel)
                        .build();
                    dialog.add_button("Empty Trash", gtk::ResponseType::Accept);
                    let status = status.clone();
                    dialog.connect_response(move |dialog, response| {
                        dialog.close();
                        if response == gtk::ResponseType::Accept {
                            match user_trash().empty() {
                                Ok(()) => status.set_text("The Trash is empty."),
                                Err(error) => {
                                    status.set_text(&format!("Could not empty the Trash: {error}"))
                                }
                            }
                        }
                    });
                    dialog.present();
                });
            }
            content.append(&empty);
            let scroller = gtk::ScrolledWindow::new();
            scroller.set_propagate_natural_height(true);
            scroller.set_max_content_height(320);
            scroller.set_child(Some(&content));
            popover.set_child(Some(&scroller));
            popover.popup();
        });
    }

    {
        let current_dir = current_dir.clone();
        let selected_name = selected_name.clone();
        let destination_entry = destination_entry.clone();
        let status = status.clone();
        let toast_6 = show_toast.clone();
        copy_button.connect_clicked(move |_| {
            let Some(name) = selected_name.borrow().clone() else {
                status.set_text("Select something to copy first.");
                return;
            };
            let destination = destination_entry.text().trim().to_string();
            if destination.is_empty() {
                status.set_text("Enter a destination folder first.");
                return;
            }
            let source = current_dir.borrow().join(&name);
            if source.is_dir() {
                status.set_text("Copying folders isn't supported yet - only single files.");
                return;
            }
            let dest = std::path::PathBuf::from(&destination).join(&name);
            match std::fs::copy(&source, &dest) {
                Ok(_) => notify(
                    &status,
                    &*toast_6,
                    &format!("Copied to {}", dest.display()),
                    false,
                ),
                Err(error) => status.set_text(&format!("Could not copy: {error}")),
            }
        });
    }

    {
        let current_dir = current_dir.clone();
        let selected_name = selected_name.clone();
        let destination_entry = destination_entry.clone();
        let refresh = refresh.clone();
        let status = status.clone();
        let toast_7 = show_toast.clone();
        move_button.connect_clicked(move |_| {
            let Some(name) = selected_name.borrow().clone() else {
                status.set_text("Select something to move first.");
                return;
            };
            let destination = destination_entry.text().trim().to_string();
            if destination.is_empty() {
                status.set_text("Enter a destination folder first.");
                return;
            }
            let source = current_dir.borrow().join(&name);
            let dest = std::path::PathBuf::from(&destination).join(&name);
            match std::fs::rename(&source, &dest) {
                Ok(()) => {
                    notify(
                        &status,
                        &*toast_7,
                        &format!("Moved to {}", dest.display()),
                        false,
                    );
                    refresh();
                }
                Err(error) => status.set_text(&format!(
                    "Could not move (works best within the same drive): {error}"
                )),
            }
        });
    }

    back.connect_clicked(move |_| on_back());

    root
}

/// Standalone `protea-desktop --app files` debug entry point.
pub(crate) fn open_files_window(app: &Application) {
    let window = ApplicationWindow::builder()
        .application(app)
        .title("Files")
        .default_width(560)
        .default_height(640)
        .build();

    let window_close = window.clone();
    let page = build_files_page("Close", move || window_close.close(), no_toast());
    window.set_child(Some(&page));
    window.present();
}

/// The user's freedesktop.org Trash (shared with other file managers).
pub(crate) fn user_trash() -> protea_core::files::Trash {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    protea_core::files::Trash::new(std::path::PathBuf::from(home).join(".local/share/Trash"))
}

pub(crate) fn unix_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Test mode only: moves a new file into the user's real Trash, checks it
/// is listed with where it came from, restores it and checks its content.
/// Prints PROTEA_DESKTOP_TRASH_OK or PROTEA_DESKTOP_TRASH_FAILED.
pub(crate) fn run_trash_self_test() {
    run_in_background(
        || -> Result<(), String> {
            let home = std::env::var("HOME").map_err(|_| "HOME is not set".to_string())?;
            let dir = std::path::PathBuf::from(home).join(".cache/protea-selftest");
            std::fs::create_dir_all(&dir).map_err(|e| format!("create folder: {e}"))?;
            let file = dir.join(format!("trash-check-{}.txt", std::process::id()));
            let content = "Protea Trash self-test";
            std::fs::write(&file, content).map_err(|e| format!("write: {e}"))?;
            let trash = user_trash();
            let name = trash
                .trash(&file, unix_seconds())
                .map_err(|e| format!("trash: {e}"))?;
            if file.exists() {
                return Err("file still in place after moving it to the Trash".to_string());
            }
            let listed = trash.list().map_err(|e| format!("list: {e}"))?;
            if !listed
                .iter()
                .any(|item| item.trash_name == name && item.original_path == file)
            {
                return Err("trashed file not listed with its original path".to_string());
            }
            let restored = trash.restore(&name).map_err(|e| format!("restore: {e}"))?;
            let back = std::fs::read_to_string(&restored).map_err(|e| format!("read: {e}"))?;
            let _ = std::fs::remove_file(&restored);
            if restored != file || back != content {
                return Err(format!(
                    "restored to {} with other content",
                    restored.display()
                ));
            }
            Ok(())
        },
        |result| match result {
            Ok(()) => eprintln!("PROTEA_DESKTOP_TRASH_OK"),
            Err(error) => eprintln!("PROTEA_DESKTOP_TRASH_FAILED {error}"),
        },
    );
}
