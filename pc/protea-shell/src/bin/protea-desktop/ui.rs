use super::*;

/// A small solid-circle pointer cursor built from raw pixel data rather than
/// a themed Xcursor lookup (see the comment at window.set_cursor's call
/// site for why that lookup crashes on this image).
pub(crate) fn build_pointer_cursor() -> gtk::gdk::Cursor {
    const SIZE: usize = 20;
    let mut pixels = vec![0u8; SIZE * SIZE * 4];
    let center = SIZE as f64 / 2.0;
    let radius = SIZE as f64 / 2.6;

    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x as f64 - center;
            let dy = y as f64 - center;
            let dist = (dx * dx + dy * dy).sqrt();
            let idx = (y * SIZE + x) * 4;
            if dist <= radius {
                pixels[idx] = 255;
                pixels[idx + 1] = 255;
                pixels[idx + 2] = 255;
                pixels[idx + 3] = 255;
            } else if dist <= radius + 1.6 {
                pixels[idx] = 15;
                pixels[idx + 1] = 15;
                pixels[idx + 2] = 15;
                pixels[idx + 3] = 255;
            }
        }
    }

    let bytes = glib::Bytes::from_owned(pixels);
    let texture = gtk::gdk::MemoryTexture::new(
        SIZE as i32,
        SIZE as i32,
        gtk::gdk::MemoryFormat::R8g8b8a8,
        &bytes,
        SIZE * 4,
    );
    gtk::gdk::Cursor::from_texture(&texture, (SIZE / 2) as i32, (SIZE / 2) as i32, None)
}

/// Draws a simple abstract Protea-flower mark - a ring of petal circles
/// around a core circle, in the same cream/coral palette as the rest of
/// the UI (see apply_css). Plain Cairo arcs and solid fills only: no
/// text, no image codec, nothing that depends on gdk-pixbuf/JPEG/PNG or
/// Pango font shaping, which is exactly the class of dependency that
/// crashed this image's first graphical boot before DejaVu/fontconfig
/// and the JPEG/PNG codecs were added (see build/build-pc.sh). A plain
/// DrawingArea + Cairo draw_func is the same primitive rendering path
/// every other widget in this app already paints through.
pub(crate) fn draw_protea_mark(cr: &gtk::cairo::Context, width: i32, height: i32) {
    let size = width.min(height) as f64;
    let cx = width as f64 / 2.0;
    let cy = height as f64 / 2.0;
    let center_radius = size * 0.16;
    let petal_radius = size * 0.17;
    let petal_distance = size * 0.30;
    let petal_count = 6;

    for i in 0..petal_count {
        let angle =
            (i as f64) * std::f64::consts::TAU / (petal_count as f64) - std::f64::consts::FRAC_PI_2;
        let px = cx + angle.cos() * petal_distance;
        let py = cy + angle.sin() * petal_distance;
        cr.arc(px, py, petal_radius, 0.0, std::f64::consts::TAU);
        cr.set_source_rgba(0.7529, 0.2706, 0.2275, 0.88);
        let _ = cr.fill();
    }

    cr.arc(cx, cy, center_radius, 0.0, std::f64::consts::TAU);
    cr.set_source_rgba(0.9569, 0.9137, 0.7569, 1.0);
    let _ = cr.fill();
}

/// Draws a ring of dots with one highlighted "active" dot - the loading
/// screen's activity indicator. Deliberately NOT a GtkSpinner: Spinner's
/// internal animation implementation was the source of a real crash on
/// this image (repeated "g_object_ref: assertion G_IS_OBJECT (object)
/// failed" criticals right after the window presented, then a fatal Gdk
/// shared-memory error). This instead redraws plain Cairo arcs on a
/// timer tick, the same safe, primitive path as draw_protea_mark above.
pub(crate) fn draw_loading_ring(
    cr: &gtk::cairo::Context,
    width: i32,
    height: i32,
    active_index: usize,
) {
    let size = width.min(height) as f64;
    let cx = width as f64 / 2.0;
    let cy = height as f64 / 2.0;
    let ring_radius = size * 0.38;
    let dot_count = 10;

    for i in 0..dot_count {
        let angle = (i as f64) * std::f64::consts::TAU / (dot_count as f64);
        let x = cx + angle.cos() * ring_radius;
        let y = cy + angle.sin() * ring_radius;
        let is_active = i == active_index;
        let dot_radius = if is_active { size * 0.09 } else { size * 0.05 };
        let alpha = if is_active { 1.0 } else { 0.35 };
        cr.arc(x, y, dot_radius, 0.0, std::f64::consts::TAU);
        cr.set_source_rgba(0.9569, 0.9137, 0.7569, alpha);
        let _ = cr.fill();
    }
}

pub(crate) fn build_splash_page() -> (Box, glib::SourceId) {
    let page = Box::new(Orientation::Vertical, 0);
    page.add_css_class("protea-splash");
    page.set_hexpand(true);
    page.set_vexpand(true);

    let centered = Box::new(Orientation::Vertical, 16);
    centered.set_halign(gtk::Align::Center);
    centered.set_valign(gtk::Align::Center);
    centered.set_hexpand(true);
    centered.set_vexpand(true);

    let logo_area = gtk::DrawingArea::new();
    logo_area.set_size_request(96, 96);
    logo_area.set_halign(gtk::Align::Center);
    logo_area.set_draw_func(move |_area, cr, width, height| {
        draw_protea_mark(cr, width, height);
    });

    let wordmark = Label::new(Some("PROTEA"));
    wordmark.add_css_class("protea-logo");
    let tagline = Label::new(Some("One identity. One system. Adaptive everywhere."));
    tagline.add_css_class("dim-label");

    let ring_area = gtk::DrawingArea::new();
    ring_area.set_size_request(56, 56);
    ring_area.set_halign(gtk::Align::Center);
    let ring_index: Rc<RefCell<usize>> = Rc::new(RefCell::new(0));
    {
        let ring_index = ring_index.clone();
        ring_area.set_draw_func(move |_area, cr, width, height| {
            draw_loading_ring(cr, width, height, *ring_index.borrow());
        });
    }

    let status = Label::new(Some("Starting Protea"));
    status.add_css_class("dim-label");

    const RING_STEPS: usize = 10;
    let ring_timer = {
        let ring_area = ring_area.clone();
        let ring_index = ring_index.clone();
        let status = status.clone();
        glib::timeout_add_local(std::time::Duration::from_millis(90), move || {
            let step = {
                let mut idx = ring_index.borrow_mut();
                *idx = (*idx + 1) % RING_STEPS;
                *idx
            };
            ring_area.queue_draw();
            // Trailing dots advance on a slower beat than the ring itself
            // rotates, so the status line still reads as "working" rather
            // than flickering on every tick.
            if step % 3 == 0 {
                let dots = ".".repeat((step / 3) % 4);
                status.set_text(&format!("Starting Protea{dots}"));
            }
            glib::ControlFlow::Continue
        })
    };

    centered.append(&logo_area);
    centered.append(&wordmark);
    centered.append(&tagline);
    centered.append(&ring_area);
    centered.append(&status);
    page.append(&centered);
    (page, ring_timer)
}

pub(crate) fn build_lock_page(state: &ProteaState) -> (Box, Button) {
    let page = Box::new(Orientation::Vertical, 0);
    page.add_css_class("protea-lockscreen");
    page.set_hexpand(true);
    page.set_vexpand(true);

    let centered = Box::new(Orientation::Vertical, 14);
    centered.set_halign(gtk::Align::Center);
    centered.set_valign(gtk::Align::Center);
    centered.set_hexpand(true);
    centered.set_vexpand(true);

    let display_name = state
        .identity
        .as_ref()
        .map(|i| i.display_name.clone())
        .unwrap_or_else(|| "Protea User".to_string());
    let initial = display_name
        .chars()
        .next()
        .unwrap_or('P')
        .to_uppercase()
        .to_string();

    let avatar = Label::new(Some(&initial));
    avatar.add_css_class("protea-avatar");
    avatar.set_size_request(96, 96);
    avatar.set_halign(gtk::Align::Center);

    let name_label = Label::new(Some(&display_name));
    name_label.add_css_class("protea-lock-name");

    let subtext = Label::new(Some("Local account  •  no password required"));
    subtext.add_css_class("dim-label");

    let sign_in_button = Button::with_label("Sign In");
    sign_in_button.add_css_class("suggested-action");
    sign_in_button.set_halign(gtk::Align::Center);
    sign_in_button.set_margin_top(10);

    centered.append(&avatar);
    centered.append(&name_label);
    centered.append(&subtext);
    centered.append(&sign_in_button);
    page.append(&centered);

    (page, sign_in_button)
}

pub(crate) fn build_desktop_page(
    app_stack: &Stack,
    state: &ProteaState,
    tray_mode: &Label,
    show_toast: Rc<dyn Fn(&str)>,
) -> (Box, Button) {
    let content = Box::new(Orientation::Vertical, 18);
    content.set_vexpand(true);
    content.set_margin_top(32);
    content.set_margin_bottom(32);
    content.set_margin_start(32);
    content.set_margin_end(32);

    let title = Label::new(Some("PROTEA"));
    title.add_css_class("title-1");
    let subtitle = Label::new(Some("One identity. One system. Adaptive everywhere."));
    subtitle.add_css_class("dim-label");

    let welcome = Label::new(Some(
        "Hi, welcome to Protea. This is a new operating system — this is Protea OS.",
    ));
    welcome.add_css_class("protea-welcome");
    welcome.set_halign(gtk::Align::Start);
    welcome.set_wrap(true);

    let status = Label::new(Some(&format!(
        "Device: {:?}  •  Tier: {:?}  •  RAM: {} MB  •  Storage: {} MB  •  GPU: {}  •  Battery: {}  •  Mode: {:?}",
        state.device.class, state.device.tier, state.device.memory_mb, state.device.storage_mb,
        if state.device.has_gpu { "yes" } else { "no" },
        if state.device.has_battery { "yes" } else { "no" }, state.mode
    )));

    let start = Button::with_label("Start");
    start.add_css_class("suggested-action");

    let desktop_mode = ToggleButton::with_label("Desktop");
    desktop_mode.set_active(state.mode == ProteaMode::Desktop);
    let office = ToggleButton::with_label("Office");
    office.set_active(state.mode == ProteaMode::Office);
    let gaming = ToggleButton::with_label("Gaming");
    gaming.set_active(state.mode == ProteaMode::Gaming);
    let dev = ToggleButton::with_label("Dev");
    dev.set_active(state.mode == ProteaMode::Dev);
    office.set_group(Some(&desktop_mode));
    gaming.set_group(Some(&desktop_mode));
    dev.set_group(Some(&desktop_mode));

    let modes = Box::new(Orientation::Horizontal, 8);
    modes.append(&desktop_mode);
    modes.append(&office);
    modes.append(&gaming);
    modes.append(&dev);

    let identity = Label::new(Some(
        &state
            .identity
            .as_ref()
            .map(|i| format!("Signed in locally as {}", i.display_name))
            .unwrap_or_else(|| "No local identity".to_string()),
    ));

    let settings_count = Label::new(Some(&format!(
        "Settings stored locally: {}",
        state.settings.len()
    )));

    let separator = Separator::new(Orientation::Horizontal);

    // Only meaningful in Dev mode - visibility is toggled alongside the
    // mode buttons in wire_mode_button, not left as a permanent fixture.
    let dev_panel = Box::new(Orientation::Vertical, 4);
    dev_panel.set_visible(state.mode == ProteaMode::Dev);
    let dev_title = Label::new(Some("Developer diagnostics"));
    dev_title.add_css_class("dim-label");
    dev_title.set_halign(gtk::Align::Start);
    dev_panel.append(&dev_title);
    dev_panel.append(&Label::new(Some(&detect_network_status())));

    // Office mode's "productivity-oriented widgets and shortcuts" (see
    // docs/Protea-OS-Concept-Document.md) - same show/hide treatment as
    // dev_panel, just for Office instead of Dev.
    let office_panel = Box::new(Orientation::Vertical, 4);
    office_panel.set_visible(state.mode == ProteaMode::Office);
    let office_title = Label::new(Some("Productivity shortcuts"));
    office_title.add_css_class("dim-label");
    office_title.set_halign(gtk::Align::Start);
    office_panel.append(&office_title);
    let office_shortcuts = Box::new(Orientation::Horizontal, 8);
    let documents_shortcut = Button::with_label("Documents");
    let spreadsheet_shortcut = Button::with_label("Spreadsheet");
    office_shortcuts.append(&documents_shortcut);
    office_shortcuts.append(&spreadsheet_shortcut);
    office_panel.append(&office_shortcuts);

    let documents_app_stack = app_stack.clone();
    documents_shortcut.connect_clicked(move |_| {
        documents_app_stack.set_visible_child_name("documents");
    });
    let spreadsheet_app_stack = app_stack.clone();
    spreadsheet_shortcut.connect_clicked(move |_| {
        spreadsheet_app_stack.set_visible_child_name("spreadsheet");
    });

    content.append(&title);
    content.append(&subtitle);
    content.append(&welcome);
    content.append(&separator);
    content.append(&status);
    content.append(&identity);
    content.append(&settings_count);
    content.append(&office_panel);
    content.append(&dev_panel);
    content.append(&modes);
    content.append(&start);

    let system = Box::new(Orientation::Horizontal, 8);
    let settings_button = Button::with_label("Settings");
    let reboot_button = Button::with_label("Restart");
    let shutdown_button = Button::with_label("Shut down");
    system.append(&settings_button);
    system.append(&reboot_button);
    system.append(&shutdown_button);
    content.append(&system);

    let settings_app_stack = app_stack.clone();
    settings_button.connect_clicked(move |_| {
        settings_app_stack.set_visible_child_name("settings");
    });

    reboot_button.connect_clicked(move |_| {
        request_power_action("reboot");
    });

    shutdown_button.connect_clicked(move |_| {
        request_power_action("poweroff");
    });

    wire_mode_button(
        &desktop_mode,
        ProteaMode::Desktop,
        &status,
        tray_mode,
        &dev_panel,
        &office_panel,
        show_toast.clone(),
    );
    wire_mode_button(
        &office,
        ProteaMode::Office,
        &status,
        tray_mode,
        &dev_panel,
        &office_panel,
        show_toast.clone(),
    );
    wire_mode_button(
        &gaming,
        ProteaMode::Gaming,
        &status,
        tray_mode,
        &dev_panel,
        &office_panel,
        show_toast.clone(),
    );
    wire_mode_button(
        &dev,
        ProteaMode::Dev,
        &status,
        tray_mode,
        &dev_panel,
        &office_panel,
        show_toast,
    );

    apply_mode_policy(state.mode);

    (content, start)
}

/// Wires one mode's ToggleButton to switch Protea's active ProteaMode:
/// saves it, re-applies the matching power profile, and refreshes every
/// place the current mode is shown (the desktop status line, the
/// taskbar's tray label, and the Dev/Office-only panels).
pub(crate) fn wire_mode_button(
    button: &ToggleButton,
    mode: ProteaMode,
    status: &Label,
    tray_mode: &Label,
    dev_panel: &Box,
    office_panel: &Box,
    show_toast: Rc<dyn Fn(&str)>,
) {
    let store = StateStore::new(state_path());
    let status = status.clone();
    let tray_mode = tray_mode.clone();
    let dev_panel = dev_panel.clone();
    let office_panel = office_panel.clone();
    button.connect_toggled(move |button| {
        if button.is_active() {
            let mut current = load_or_initialize(&store);
            current.set_mode(mode);
            let _ = store.save(&current);
            apply_mode_policy(current.mode);
            status.set_text(&format!(
                "Device: {:?}  •  Tier: {:?}  •  RAM: {} MB  •  Storage: {} MB  •  GPU: {}  •  Battery: {}  •  Mode: {:?}",
                current.device.class, current.device.tier, current.device.memory_mb, current.device.storage_mb,
                if current.device.has_gpu { "yes" } else { "no" },
                if current.device.has_battery { "yes" } else { "no" }, current.mode
            ));
            tray_mode.set_text(&format!("{:?}", current.mode));
            dev_panel.set_visible(current.mode == ProteaMode::Dev);
            office_panel.set_visible(current.mode == ProteaMode::Office);
            // The policy check uses the NEW mode (just saved above), so
            // switching INTO Gaming/Dev never announces itself - only
            // switching OUT of them (into Desktop/Office) does.
            toast_if_allowed(&*show_toast, &format!("Switched to {:?} mode", current.mode));
        }
    });
}

/// The persistent, Windows-like shell shown after sign-in: an inner Stack
/// holding the desktop plus each bundled app as its own page, wrapped with
/// one taskbar that is never torn down when switching between them. This
/// replaces the old per-app `protea-desktop --app <name>` separate-process
/// windows as the primary way to use the bundled apps, trading per-app
/// process isolation for instant switching - Weston 14.0.1 has no
/// wlr-foreign-toplevel-management support, so a cross-process taskbar
/// could not focus/restore another client's window anyway (see
/// docs/IMPLEMENTATION-STATUS.md). The `--app` entry points still exist
/// standalone for debugging (see open_settings_window and friends).
pub(crate) fn build_shell_page(app: &Application, state: &ProteaState) -> gtk::Overlay {
    let page = Box::new(Orientation::Vertical, 0);
    page.set_hexpand(true);
    page.set_vexpand(true);

    // Toast overlay: a transient banner visible above whichever app
    // page is open - the real UI for suppress_nonessential_
    // notifications, which otherwise had nothing to render into. Built
    // first so show_toast can be cloned into every page builder below.
    let toast_label = Label::new(None);
    toast_label.add_css_class("protea-toast");
    let toast_revealer = Revealer::new();
    toast_revealer.set_transition_type(RevealerTransitionType::SlideDown);
    toast_revealer.set_transition_duration(200);
    toast_revealer.set_reveal_child(false);
    toast_revealer.set_child(Some(&toast_label));
    toast_revealer.set_valign(gtk::Align::Start);
    toast_revealer.set_halign(gtk::Align::Center);
    toast_revealer.set_margin_top(16);

    let toast_hide_timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
    // display_toast only shows the banner; show_toast (below) also files
    // the message in the notification centre's history. D-Bus
    // notifications from other apps record themselves separately, so
    // they take display_toast to avoid being recorded twice.
    let display_toast: DisplayToast = {
        let toast_label = toast_label.clone();
        let toast_revealer = toast_revealer.clone();
        let toast_hide_timer = toast_hide_timer.clone();
        Rc::new(move |message: &str, duration_ms: u64| {
            toast_label.set_text(message);
            toast_revealer.set_reveal_child(true);
            if let Some(previous) = toast_hide_timer.borrow_mut().take() {
                previous.remove();
            }
            let toast_revealer = toast_revealer.clone();
            let toast_hide_timer_for_tick = toast_hide_timer.clone();
            let source =
                glib::timeout_add_local(std::time::Duration::from_millis(duration_ms), move || {
                    toast_revealer.set_reveal_child(false);
                    *toast_hide_timer_for_tick.borrow_mut() = None;
                    glib::ControlFlow::Break
                });
            *toast_hide_timer.borrow_mut() = Some(source);
        })
    };

    let notification_center = NotificationCenter::new();
    let alerts_button = notification_center.button.clone();
    let show_toast: Rc<dyn Fn(&str)> = {
        let display_toast = display_toast.clone();
        let notification_center = notification_center.clone();
        Rc::new(move |message: &str| {
            display_toast(message, TOAST_DEFAULT_MS);
            notification_center.record(NotificationEntry::simple("Protea", message));
        })
    };
    start_notification_server(display_toast.clone(), notification_center.clone());
    start_calendar_reminders(notification_center.clone(), display_toast.clone());

    // The taskbar's running-apps row, created before the app pages so the
    // ones that open external windows (Browser, Dev Tools' terminal) can
    // list them there.
    let running_box = Box::new(Orientation::Horizontal, 6);
    running_box.set_hexpand(true);
    let running_apps: RunningApps = Rc::new(RefCell::new(Vec::new()));
    let external_launcher = tracking_launcher(running_apps.clone(), running_box.clone());

    let app_stack = Stack::new();
    app_stack.set_hexpand(true);
    app_stack.set_vexpand(true);
    app_stack.set_transition_type(StackTransitionType::Crossfade);
    app_stack.set_transition_duration(250);

    // Built now (not where it's placed in the tray below) so
    // build_desktop_page can wire the mode buttons to keep it live.
    let tray_mode = Label::new(Some(&format!("{:?}", state.mode)));

    let (desktop_page, desktop_start_button) =
        build_desktop_page(&app_stack, state, &tray_mode, show_toast.clone());
    app_stack.add_named(&desktop_page, Some("desktop"));

    {
        let back_stack = app_stack.clone();
        let settings_page = build_settings_page(
            "← Back",
            move || back_stack.set_visible_child_name("desktop"),
            show_toast.clone(),
        );
        app_stack.add_named(&settings_page, Some("settings"));
    }
    {
        let back_stack = app_stack.clone();
        let notes_page = build_notes_page(
            "← Back",
            move || back_stack.set_visible_child_name("desktop"),
            show_toast.clone(),
        );
        app_stack.add_named(&notes_page, Some("notes"));
    }
    {
        let back_stack = app_stack.clone();
        let calculator_page = build_calculator_page("← Back", move || {
            back_stack.set_visible_child_name("desktop");
        });
        app_stack.add_named(&calculator_page, Some("calculator"));
    }
    {
        let back_stack = app_stack.clone();
        let document_page = build_document_page(
            "← Back",
            move || back_stack.set_visible_child_name("desktop"),
            show_toast.clone(),
        );
        app_stack.add_named(&document_page, Some("documents"));
    }
    {
        let back_stack = app_stack.clone();
        let spreadsheet_page = build_spreadsheet_page(
            "← Back",
            move || back_stack.set_visible_child_name("desktop"),
            show_toast.clone(),
        );
        app_stack.add_named(&spreadsheet_page, Some("spreadsheet"));
    }
    {
        let back_stack = app_stack.clone();
        let mmino_page = build_mmino_page("← Back", move || {
            back_stack.set_visible_child_name("desktop");
        });
        app_stack.add_named(&mmino_page, Some("mmino"));
    }
    {
        let back_stack = app_stack.clone();
        let files_page = build_files_page(
            "← Back",
            move || back_stack.set_visible_child_name("desktop"),
            show_toast.clone(),
        );
        app_stack.add_named(&files_page, Some("files"));
    }
    {
        let back_stack = app_stack.clone();
        let calendar_page = build_calendar_page("← Back", move || {
            back_stack.set_visible_child_name("desktop");
        });
        app_stack.add_named(&calendar_page, Some("calendar"));
    }
    {
        let back_stack = app_stack.clone();
        let devtools_page = build_devtools_page(
            "← Back",
            move || back_stack.set_visible_child_name("desktop"),
            external_launcher.clone(),
        );
        app_stack.add_named(&devtools_page, Some("devtools"));
    }
    {
        let back_stack = app_stack.clone();
        let photos_page = build_photos_page(
            "← Back",
            move || back_stack.set_visible_child_name("desktop"),
            show_toast.clone(),
        );
        app_stack.add_named(&photos_page, Some("photos"));
    }
    {
        let back_stack = app_stack.clone();
        let pdf_viewer_page = build_pdf_viewer_page("← Back", move || {
            back_stack.set_visible_child_name("desktop");
        });
        app_stack.add_named(&pdf_viewer_page, Some("pdfviewer"));
    }
    {
        let back_stack = app_stack.clone();
        let browser_page = build_browser_page(
            "← Back",
            move || back_stack.set_visible_child_name("desktop"),
            external_launcher.clone(),
        );
        app_stack.add_named(&browser_page, Some("browser"));
    }

    app_stack.set_visible_child_name("desktop");

    // Bottom taskbar, Windows-style: wrapped in a Revealer so it can
    // auto-hide, placed after `app_stack` (which is vexpand) so it stays
    // flush against the bottom edge of the screen.
    let taskbar = Box::new(Orientation::Horizontal, 10);
    taskbar.add_css_class("protea-taskbar");
    taskbar.set_margin_start(12);
    taskbar.set_margin_end(12);
    taskbar.set_margin_top(8);
    taskbar.set_margin_bottom(8);

    let start_menu = Button::with_label("Protea");
    taskbar.append(&start_menu);

    // Pinned quick-switch buttons: the actual "taskbar can switch between
    // them" behaviour - instant, no process spawn, no window-manager
    // protocol needed since it's all one Stack in one process.
    let pinned = Box::new(Orientation::Horizontal, 4);
    let pinned_apps: [(&str, &str); 10] = [
        ("Desktop", "desktop"),
        ("Browser", "browser"),
        ("Files", "files"),
        ("Settings", "settings"),
        ("Notes", "notes"),
        ("Calculator", "calculator"),
        ("Documents", "documents"),
        ("Spreadsheet", "spreadsheet"),
        ("Calendar", "calendar"),
        ("Mmino", "mmino"),
    ];
    for (label, target) in pinned_apps {
        let button = Button::with_label(label);
        let app_stack_for_pin = app_stack.clone();
        button.connect_clicked(move |_| {
            app_stack_for_pin.set_visible_child_name(target);
        });
        pinned.append(&button);
    }
    // Same reason as app_scroller: the pinned row scrolls sideways on
    // narrow screens instead of widening the window past the display.
    let pinned_scroller = gtk::ScrolledWindow::new();
    pinned_scroller.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Never);
    pinned_scroller.set_propagate_natural_width(true);
    pinned_scroller.set_hexpand(true);
    pinned_scroller.set_child(Some(&pinned));
    taskbar.append(&pinned_scroller);

    taskbar.append(&running_box);

    {
        let running_apps = running_apps.clone();
        glib::timeout_add_seconds_local(2, move || {
            let mut apps = running_apps.borrow_mut();
            apps.retain_mut(|app| match app.child.try_wait() {
                Ok(Some(_status)) => {
                    app.button.unparent();
                    false
                }
                _ => true,
            });
            glib::ControlFlow::Continue
        });
    }

    let tray = Box::new(Orientation::Horizontal, 10);
    tray.append(&tray_mode);
    if state.device.has_battery {
        tray.append(&Label::new(Some("Battery")));
    }
    tray.append(&alerts_button);
    let clock = Label::new(Some(&current_datetime_string()));
    tray.append(&clock);
    taskbar.append(&tray);

    {
        let clock = clock.clone();
        // The one always-running, non-essential periodic timer in this
        // app (the running-apps reaper above is essential bookkeeping,
        // not optional) - allow_background_sync's real wiring. Ticks
        // every second either way; only the UPDATE is throttled to
        // every 30th tick when the current mode disables background
        // sync (Gaming), rather than freezing the clock outright.
        let tick: Rc<RefCell<u32>> = Rc::new(RefCell::new(0));
        glib::timeout_add_seconds_local(1, move || {
            let interval = if current_mode_policy().allow_background_sync {
                1
            } else {
                30
            };
            let mut count = tick.borrow_mut();
            *count += 1;
            if *count >= interval {
                clock.set_text(&current_datetime_string());
                *count = 0;
            }
            glib::ControlFlow::Continue
        });
    }

    let revealer = Revealer::new();
    revealer.set_transition_type(RevealerTransitionType::SlideUp);
    revealer.set_transition_duration(200);
    revealer.set_reveal_child(true);
    revealer.set_child(Some(&taskbar));
    revealer.set_valign(gtk::Align::End);

    // The shell must never ask for more space than the screen has.
    // Weston kills a fullscreen client whose surface is larger than the
    // configured fullscreen size (Wayland "Error 71 (Protocol error)"),
    // which is exactly how the QEMU boot test started failing once the
    // desktop page and pinned taskbar row grew past the 1280x800 test
    // display - and old PCs at 1366x768 or 1024x768 would hit it sooner.
    // A ScrolledWindow's minimum size is tiny regardless of its content,
    // so app pages scroll instead of forcing the window bigger.
    let app_scroller = gtk::ScrolledWindow::new();
    app_scroller.set_hexpand(true);
    app_scroller.set_vexpand(true);
    app_scroller.set_child(Some(&app_stack));
    page.append(&app_scroller);
    page.append(&revealer);

    install_taskbar_auto_hide(&page, &revealer);

    let start_menu_app = app.clone();
    let start_menu_running = running_apps.clone();
    let start_menu_running_box = running_box.clone();
    let start_menu_app_stack = app_stack.clone();
    start_menu.connect_clicked(move |_| {
        open_app_launcher(
            &start_menu_app,
            start_menu_running.clone(),
            &start_menu_running_box,
            &start_menu_app_stack,
        );
    });

    let start_app = app.clone();
    let start_running = running_apps.clone();
    let start_running_box = running_box.clone();
    let start_app_stack = app_stack.clone();
    desktop_start_button.connect_clicked(move |_| {
        open_app_launcher(
            &start_app,
            start_running.clone(),
            &start_running_box,
            &start_app_stack,
        );
    });

    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&page));
    overlay.add_overlay(&toast_revealer);
    overlay
}

/// Reveals the bottom taskbar while the pointer is near the bottom edge of
/// the shell, and hides it again a short moment after the pointer moves
/// away - the same "auto-hide" behaviour as the Windows taskbar.
pub(crate) fn install_taskbar_auto_hide(page: &Box, revealer: &Revealer) {
    const HOT_ZONE_PX: f64 = 56.0;
    const HIDE_DELAY_MS: u64 = 900;

    let hide_timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
    let motion = EventControllerMotion::new();

    {
        let revealer = revealer.clone();
        let hide_timer = hide_timer.clone();
        let page_for_height = page.clone();
        motion.connect_motion(move |_controller, _x, y| {
            let height = page_for_height.height() as f64;
            let near_bottom = height <= 0.0 || y >= height - HOT_ZONE_PX;

            if let Some(source) = hide_timer.borrow_mut().take() {
                source.remove();
            }

            if near_bottom {
                revealer.set_reveal_child(true);
            } else {
                let revealer = revealer.clone();
                let hide_timer_for_tick = hide_timer.clone();
                let source = glib::timeout_add_local(
                    std::time::Duration::from_millis(HIDE_DELAY_MS),
                    move || {
                        revealer.set_reveal_child(false);
                        *hide_timer_for_tick.borrow_mut() = None;
                        glib::ControlFlow::Break
                    },
                );
                *hide_timer.borrow_mut() = Some(source);
            }
        });
    }

    {
        let revealer = revealer.clone();
        let hide_timer = hide_timer.clone();
        motion.connect_leave(move |_controller| {
            if let Some(source) = hide_timer.borrow_mut().take() {
                source.remove();
            }
            let revealer = revealer.clone();
            let hide_timer_for_tick = hide_timer.clone();
            let source = glib::timeout_add_local(
                std::time::Duration::from_millis(HIDE_DELAY_MS),
                move || {
                    revealer.set_reveal_child(false);
                    *hide_timer_for_tick.borrow_mut() = None;
                    glib::ControlFlow::Break
                },
            );
            *hide_timer.borrow_mut() = Some(source);
        });
    }

    page.add_controller(motion);

    // Hide the taskbar automatically a few seconds after boot so the
    // "hidden by default, reveals on hover" behaviour is visible without
    // the user having to move the mouse away first.
    let revealer_for_initial_hide = revealer.clone();
    glib::timeout_add_local(std::time::Duration::from_millis(3000), move || {
        revealer_for_initial_hide.set_reveal_child(false);
        glib::ControlFlow::Break
    });
}

/// Real wall-clock date/time, shelled out to `date` (BusyBox on this image)
/// rather than hand-rolled calendar math. This image has no timezone
/// database configured, so the system clock is UTC - that is still the
/// correct, live, host-synced time (QEMU/the real hardware clock already
/// supplies it), just labelled honestly rather than implied to be a local
/// zone we have not actually configured.
pub(crate) fn current_datetime_string() -> String {
    std::process::Command::new("date")
        .arg("+%a %d %b %Y  %H:%M:%S")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|text| format!("{} UTC", text.trim()))
        .unwrap_or_else(|| "Time unavailable".to_string())
}
