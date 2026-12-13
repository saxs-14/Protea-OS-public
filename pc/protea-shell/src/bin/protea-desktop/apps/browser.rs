use super::*;

/// Browser's real content: an address bar and navigation controls that
/// drive cog (WPE WebKit) in its own window. WebKit renders the pages -
/// HTML5, CSS, JavaScript, HTTPS - and this page is its chrome, talking
/// to it through cogctl over the session bus. Weston has no taskbar
/// protocol, so the browser window can't be raised from here: Super+Tab
/// switches between it and the desktop.
pub(crate) fn build_browser_page(
    back_label: &str,
    on_back: impl Fn() + 'static,
    launch: ExternalLauncher,
) -> Box {
    let root = Box::new(Orientation::Vertical, 10);
    root.set_margin_top(16);
    root.set_margin_bottom(16);
    root.set_margin_start(16);
    root.set_margin_end(16);

    let title = Label::new(Some("Browser"));
    title.add_css_class("title-2");
    root.append(&title);

    let address_row = Box::new(Orientation::Horizontal, 8);
    let address = gtk::Entry::new();
    set_accessible_label(&address, "Web address");
    address.set_placeholder_text(Some("Search or enter an address"));
    address.set_hexpand(true);
    let go_button = Button::with_label("Go");
    go_button.add_css_class("suggested-action");
    address_row.append(&address);
    address_row.append(&go_button);
    root.append(&address_row);

    let nav_row = Box::new(Orientation::Horizontal, 8);
    let back_button = Button::with_label("Back");
    let forward_button = Button::with_label("Forward");
    let reload_button = Button::with_label("Reload");
    let home_button = Button::with_label("Home");
    let close_button = Button::with_label("Close Browser");
    for button in [
        &back_button,
        &forward_button,
        &reload_button,
        &home_button,
        &close_button,
    ] {
        nav_row.append(button);
    }
    root.append(&nav_row);

    let status = Label::new(Some(
        "Pages open in the Browser window. Super+Tab switches between it and the desktop; Close Browser ends it.",
    ));
    status.add_css_class("dim-label");
    status.set_wrap(true);
    status.set_xalign(0.0);
    root.append(&status);

    let spacer = Box::new(Orientation::Vertical, 0);
    spacer.set_vexpand(true);
    root.append(&spacer);

    let back = Button::with_label(back_label);
    root.append(&back);
    back.connect_clicked(move |_| on_back());

    if !program_in_path("cog") {
        status.set_text("The browser engine (cog / WPE WebKit) is not installed in this build.");
        for widget in [
            address.upcast_ref::<gtk::Widget>(),
            go_button.upcast_ref(),
            back_button.upcast_ref(),
            forward_button.upcast_ref(),
            reload_button.upcast_ref(),
            home_button.upcast_ref(),
            close_button.upcast_ref(),
        ] {
            widget.set_sensitive(false);
        }
        return root;
    }

    let browser_pid: Rc<Cell<Option<u32>>> = Rc::new(Cell::new(None));
    let running = {
        let browser_pid = browser_pid.clone();
        move || browser_pid.get().is_some_and(process_running)
    };

    let open_url: Rc<dyn Fn(&str)> = {
        let browser_pid = browser_pid.clone();
        let running = running.clone();
        let status = status.clone();
        let root = root.clone();
        Rc::new(move |text: &str| {
            let Some(url) = protea_core::web::normalize_url(text) else {
                status.set_text("Type an address or something to search for.");
                return;
            };
            if running() {
                match cogctl(&["open", url.as_str()]) {
                    Ok(()) => status.set_text(&format!(
                        "Opening {url} in the Browser window (Super+Tab to see it)."
                    )),
                    Err(error) => status.set_text(&format!("Could not reach the browser: {error}")),
                }
                return;
            }
            // Most of the screen, leaving room around it to click back
            // to the desktop.
            let size = root
                .root()
                .map(|window| (window.width() * 9 / 10, window.height() * 85 / 100))
                .filter(|(width, height)| *width > 200 && *height > 200);
            match launch("Browser", browser_command(&url, size)) {
                Ok(pid) => {
                    browser_pid.set(Some(pid));
                    status.set_text(&format!("Opening {url}..."));
                }
                Err(error) => status.set_text(&format!("Could not start the browser: {error}")),
            }
        })
    };

    {
        let open_url = open_url.clone();
        let address = address.clone();
        go_button.connect_clicked(move |_| open_url(&address.text()));
    }
    {
        let open_url = open_url.clone();
        address.connect_activate(move |entry| open_url(&entry.text()));
    }
    {
        let open_url = open_url.clone();
        home_button.connect_clicked(move |_| open_url(BROWSER_HOME));
    }

    for (button, action, label) in [
        (&back_button, "previous", "Back"),
        (&forward_button, "next", "Forward"),
        (&reload_button, "reload", "Reload"),
    ] {
        let running = running.clone();
        let status = status.clone();
        button.connect_clicked(move |_| {
            if !running() {
                status.set_text("The browser isn't open - type an address and press Go.");
                return;
            }
            if let Err(error) = cogctl(&[action]) {
                status.set_text(&format!("{label} failed: {error}"));
            }
        });
    }

    {
        let browser_pid = browser_pid.clone();
        let status = status.clone();
        close_button.connect_clicked(move |_| {
            let Some(pid) = browser_pid.get().filter(|pid| process_running(*pid)) else {
                status.set_text("The browser isn't open.");
                return;
            };
            let _ = cogctl(&["quit"]);
            // If it doesn't quit on request, end it.
            let status = status.clone();
            glib::timeout_add_seconds_local(3, move || {
                if process_running(pid) {
                    let _ = std::process::Command::new("kill")
                        .arg(pid.to_string())
                        .status();
                }
                status.set_text("Browser closed.");
                glib::ControlFlow::Break
            });
            browser_pid.set(None);
        });
    }

    root
}

/// Standalone `protea-desktop --app browser` debug entry point.
pub(crate) fn open_browser_window(app: &Application) {
    let window = ApplicationWindow::builder()
        .application(app)
        .title("Browser")
        .default_width(640)
        .default_height(320)
        .build();

    let window_close = window.clone();
    let page = build_browser_page("Close", move || window_close.close(), untracked_launcher());
    window.set_child(Some(&page));
    window.present();
}
