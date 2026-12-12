use super::*;

/// Settings' real content, shared by the in-shell "settings" stack page and
/// the standalone `--app settings` debug window - `back_label`/`on_back`
/// are the only difference between the two (switch the shell's app_stack
/// back vs. close a real window).
pub(crate) fn build_settings_page(
    back_label: &str,
    on_back: impl Fn() + 'static,
    show_toast: Rc<dyn Fn(&str)>,
) -> Box {
    let store = StateStore::new(state_path());
    let state = load_or_initialize(&store);

    let root = Box::new(Orientation::Vertical, 14);
    root.set_margin_top(24);
    root.set_margin_bottom(24);
    root.set_margin_start(24);
    root.set_margin_end(24);

    let title = Label::new(Some("Protea Settings"));
    title.add_css_class("title-2");
    root.append(&title);

    root.append(&Label::new(Some(&format!(
        "Device: {:?}  •  Tier: {:?}  •  RAM: {} MB  •  Storage: {} MB  •  GPU: {}  •  Battery: {}  •  Mode: {:?}",
        state.device.class, state.device.tier, state.device.memory_mb, state.device.storage_mb,
        if state.device.has_gpu { "yes" } else { "no" },
        if state.device.has_battery { "yes" } else { "no" }, state.mode
    ))));

    root.append(&Label::new(Some(&detect_network_status())));
    root.append(&Separator::new(Orientation::Horizontal));

    let name_row = Box::new(Orientation::Horizontal, 10);
    let name_label = Label::new(Some("Display name"));
    name_label.set_width_chars(12);
    let name_entry = gtk::Entry::new();
    name_entry.set_hexpand(true);
    name_entry.set_text(
        state
            .identity
            .as_ref()
            .map(|identity| identity.display_name.as_str())
            .unwrap_or("Protea User"),
    );
    name_row.append(&name_label);
    name_row.append(&name_entry);
    root.append(&name_row);

    let theme_row = Box::new(Orientation::Horizontal, 10);
    let theme_label = Label::new(Some("Theme"));
    theme_label.set_width_chars(12);
    let theme_entry = gtk::Entry::new();
    theme_entry.set_hexpand(true);
    theme_entry.set_text(state.settings.get("theme").unwrap_or("coral"));
    theme_row.append(&theme_label);
    theme_row.append(&theme_entry);
    root.append(&theme_row);

    // "Random" is always index 0, so an unset/empty "wallpaper" setting
    // (see select_wallpaper) maps straight back to it.
    let mut wallpaper_options: Vec<String> = vec!["Random".to_string()];
    wallpaper_options.extend(list_wallpapers().iter().filter_map(|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .map(String::from)
    }));
    let option_refs: Vec<&str> = wallpaper_options.iter().map(String::as_str).collect();

    let wallpaper_row = Box::new(Orientation::Horizontal, 10);
    let wallpaper_label = Label::new(Some("Wallpaper"));
    wallpaper_label.set_width_chars(12);
    let wallpaper_dropdown = gtk::DropDown::from_strings(&option_refs);
    wallpaper_dropdown.set_hexpand(true);
    let current_wallpaper = state.settings.get("wallpaper").unwrap_or("");
    let initial_index = if current_wallpaper.is_empty() {
        0
    } else {
        wallpaper_options
            .iter()
            .position(|name| name == current_wallpaper)
            .unwrap_or(0) as u32
    };
    wallpaper_dropdown.set_selected(initial_index);
    wallpaper_row.append(&wallpaper_label);
    wallpaper_row.append(&wallpaper_dropdown);
    root.append(&wallpaper_row);

    let info = Label::new(Some(&format!(
        "{} local settings. Changes are written to the local Protea state file.",
        state.settings.len()
    )));
    info.add_css_class("dim-label");
    root.append(&info);

    let actions = Box::new(Orientation::Horizontal, 10);
    let save = Button::with_label("Save");
    save.add_css_class("suggested-action");
    let back = Button::with_label(back_label);
    actions.append(&save);
    actions.append(&back);
    root.append(&actions);

    let save_store = StateStore::new(state_path());
    let save_name_entry = name_entry.clone();
    let save_theme_entry = theme_entry.clone();
    let save_info = info.clone();
    let toast_1 = show_toast.clone();
    save.connect_clicked(move |_| {
        let mut current = load_or_initialize(&save_store);

        let display_name = save_name_entry.text().trim().to_string();
        if display_name.is_empty() {
            save_info.set_text("Display name cannot be empty.");
            return;
        }
        let theme = save_theme_entry.text().trim().to_string();
        if theme.is_empty() {
            save_info.set_text("Theme cannot be empty.");
            return;
        }

        let local_id = current
            .identity
            .as_ref()
            .map(|identity| identity.local_id.clone())
            .unwrap_or_else(|| "local-0001".to_string());
        current.set_identity(ProteaIdentity::new(local_id, display_name));
        current.settings.set("theme", theme);

        let selected_wallpaper = wallpaper_options
            .get(wallpaper_dropdown.selected() as usize)
            .cloned()
            .unwrap_or_else(|| "Random".to_string());
        current.settings.set(
            "wallpaper",
            if selected_wallpaper == "Random" {
                String::new()
            } else {
                selected_wallpaper
            },
        );

        match save_store.save(&current) {
            Ok(()) => {
                notify(&save_info, &*toast_1, "Settings saved locally.", false);
                apply_css();
            }
            Err(error) => save_info.set_text(&format!("Could not save settings: {error:?}")),
        }
    });

    back.connect_clicked(move |_| on_back());

    root
}

/// Standalone `protea-desktop --app settings` debug entry point: wraps the
/// shared page in a real window instead of switching the shell's app_stack.
pub(crate) fn open_settings_window(app: &Application) {
    let window = ApplicationWindow::builder()
        .application(app)
        .title("Protea Settings")
        .default_width(600)
        .default_height(520)
        .build();

    let window_close = window.clone();
    let page = build_settings_page("Close", move || window_close.close(), no_toast());
    window.set_child(Some(&page));
    window.present();
}

