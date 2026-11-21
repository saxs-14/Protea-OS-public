use gstreamer::prelude::*;
use gtk::prelude::*;
use gtk::{
    glib, Application, ApplicationWindow, Box, Button, EventControllerMotion, Label, Orientation,
    Revealer, RevealerTransitionType, SearchEntry, Separator, Stack, StackTransitionType,
    ToggleButton,
};
use protea_core::{
    AudioFormat, AudioTrack, DeviceClass, DeviceProfile, HardwareTier, ModePolicy, Permission,
    PlaybackQueue, PlaybackState, ProteaIdentity, ProteaMode, ProteaState, StateStore,
};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

/// A spawned application tracked in the taskbar. Protea has no compositor-level
/// window management yet (see docs/IMPLEMENTATION-STATUS.md), so a taskbar entry
/// can report whether its app is still running and let the user end it, but it
/// cannot focus/restore the app's actual window - that needs real Wayland
/// shell-protocol integration with Weston, which does not exist yet.
struct RunningApp {
    child: std::process::Child,
    button: Button,
}

type RunningApps = Rc<RefCell<Vec<RunningApp>>>;

const APP_ID: &str = "org.protea.os.desktop";

fn main() -> glib::ExitCode {
    // Must happen before any gstreamer:: call (ElementFactory::make would
    // fail otherwise). A failure here is not fatal to the rest of the
    // shell - Mmino just reports playback as unavailable (see
    // build_mmino_page) rather than the whole app refusing to start.
    let _ = gstreamer::init();

    // protea-desktop doubles as the launcher for the handful of bundled
    // apps (see discover_applications/the .desktop files in the overlay):
    // each one is just `protea-desktop --app <name>`, a second, independent
    // process. GApplication's single-instance enforcement needs a D-Bus
    // session bus to detect the existing instance, and this image has none
    // (no machine-id - see S99protea's "Unable to acquire session bus"
    // warning), so every spawned process runs its own real, local Activate
    // regardless of sharing the same application_id (and NON_UNIQUE below
    // preserves that now that the image does start a session bus). That is relied upon
    // here: read our own "--app" flag from the real argv before GApplication
    // gets anywhere near it, then hand GApplication an argv containing only
    // the program name so it never tries to interpret "--app" itself as an
    // (unregistered) GOption and fail the process before activation.
    let args: Vec<String> = std::env::args().collect();
    let app_mode = args
        .iter()
        .position(|a| a == "--app")
        .and_then(|i| args.get(i + 1))
        .cloned();
    let argv0 = args
        .first()
        .cloned()
        .unwrap_or_else(|| "protea-desktop".to_string());

    // The image now runs the shell under a real session bus (for the
    // org.freedesktop.Notifications daemon), so GApplication's
    // single-instance enforcement would kick in: a `--app files` process
    // would just forward "activate" to the running shell and exit without
    // ever opening its window. NON_UNIQUE keeps each `--app` process an
    // independent local instance, exactly as it behaved with no bus.
    let flags = if app_mode.is_some() {
        gtk::gio::ApplicationFlags::NON_UNIQUE
    } else {
        gtk::gio::ApplicationFlags::empty()
    };
    let app = Application::builder()
        .application_id(APP_ID)
        .flags(flags)
        .build();

    app.connect_activate(move |app| {
        match app_mode.as_deref() {
            Some("settings") => {
                open_settings_window(app);
                return;
            }
            Some("notes") => {
                open_notes_window(app);
                return;
            }
            Some("calculator") => {
                open_calculator_window(app);
                return;
            }
            Some("documents") => {
                open_document_window(app);
                return;
            }
            Some("spreadsheet") => {
                open_spreadsheet_window(app);
                return;
            }
            Some("mmino") => {
                open_mmino_window(app);
                return;
            }
            Some("files") => {
                open_files_window(app);
                return;
            }
            Some("calendar") => {
                open_calendar_window(app);
                return;
            }
            Some("devtools") => {
                open_devtools_window(app);
                return;
            }
            Some("photos") => {
                open_photos_window(app);
                return;
            }
            Some("pdfviewer") => {
                open_pdf_viewer_window(app);
                return;
            }
            Some("browser") => {
                open_browser_window(app);
                return;
            }
            _ => {}
        }

        let store = StateStore::new(state_path());
        let state = load_or_initialize(&store);

        let window = ApplicationWindow::builder()
            .application(app)
            .title("Protea OS")
            .default_width(1100)
            .default_height(700)
            .build();
        // GTK draws its own client-side title bar (with minimize/maximize/
        // close icon buttons) unless told not to. This image has no icon
        // theme installed, so those icon lookups were failing - producing
        // "GtkImage ... reported baselines of minimum -2147483648" warnings
        // that then fed garbage sizing into the render pipeline and crashed
        // it. Protea is a fullscreen single-app shell with no need for a
        // window title bar at all, so just turn decorations off outright.
        window.set_decorated(false);
        // This image has no Xcursor theme installed (pulling one in via
        // Buildroot means enabling the whole X.org subsystem just for cursor
        // data files on a pure-Wayland system - not worth it). Without an
        // explicit cursor, GDK's Wayland backend tries to look up the
        // themed default cursor itself, gets back a garbage/uninitialised
        // size, and crashes trying to allocate the shared-memory buffer for
        // it ("Truncating shared memory file failed: Invalid argument").
        // A texture-based cursor needs no theme lookup at all.
        window.set_cursor(Some(&build_pointer_cursor()));

        let stack = Stack::new();
        stack.set_hexpand(true);
        stack.set_vexpand(true);
        stack.set_transition_type(StackTransitionType::Crossfade);
        stack.set_transition_duration(500);

        let (splash, splash_pulse_timer) = build_splash_page();
        stack.add_named(&splash, Some("splash"));

        let (lock_page, sign_in_button) = build_lock_page(&state);
        stack.add_named(&lock_page, Some("lock"));

        let shell_page = build_shell_page(app, &state);
        stack.add_named(&shell_page, Some("shell"));

        stack.set_visible_child_name("splash");

        {
            let stack = stack.clone();
            // RefCell so the closure (Fn, called at most once since it
            // returns Break) can still move the SourceId out to cancel it -
            // leaving the splash page's pulse timer running forever after
            // we switch away from it was a real, previously-unnoticed bug:
            // it kept calling progress.pulse() on an off-screen widget for
            // the rest of the process's life, landing squarely in the
            // window where every crash this session has consistently
            // happened (~4-5s after present, a fixed g_object_ref count,
            // identical regardless of app content) - a background timer
            // repeatedly invalidating a hidden widget is a much better fit
            // for "content-independent, timing-dependent" than anything
            // content-related tried before.
            let splash_pulse_timer = std::cell::RefCell::new(Some(splash_pulse_timer));
            glib::timeout_add_local(std::time::Duration::from_millis(2200), move || {
                stack.set_visible_child_name("lock");
                eprintln!("PROTEA_DESKTOP_LOCK_READY");
                if let Some(timer) = splash_pulse_timer.borrow_mut().take() {
                    timer.remove();
                }
                glib::ControlFlow::Break
            });
        }

        {
            let stack = stack.clone();
            sign_in_button.connect_clicked(move |_| {
                stack.set_visible_child_name("shell");
                eprintln!("PROTEA_DESKTOP_SIGNED_IN");
            });
        }

        if std::env::var("PROTEA_QEMU_TEST")
            .map(|value| value == "1")
            .unwrap_or(false)
        {
            eprintln!("PROTEA_DESKTOP_TEST_MODE");
            // A few seconds after the scripted sign-in: start the real
            // terminal and browser and report whether they stay up.
            glib::timeout_add_seconds_local(16, || {
                run_external_app_self_test();
                glib::ControlFlow::Break
            });
            let sign_in_button = sign_in_button.clone();
            glib::timeout_add_seconds_local(3, move || {
                eprintln!("PROTEA_DESKTOP_TEST_SIGN_IN_ACTIVATING");
                sign_in_button.emit_clicked();
                glib::ControlFlow::Break
            });

            let stack = stack.clone();
            glib::timeout_add_seconds_local(2, move || {
                if stack.visible_child_name().as_deref() == Some("shell") {
                    let uptime = std::fs::read_to_string("/proc/uptime").unwrap_or_default();
                    eprintln!(
                        "PROTEA_DESKTOP_HEARTBEAT uptime={}",
                        uptime.split_whitespace().next().unwrap_or("?")
                    );
                }
                glib::ControlFlow::Continue
            });
        }

        window.set_child(Some(&stack));
        apply_css();
        window.present();
        eprintln!("PROTEA_DESKTOP_WINDOW_PRESENTED");

        // Requesting fullscreen before the compositor has done its first
        // configure/commit round-trip on this surface can hand GDK's
        // Wayland backend an invalid (effectively garbage) buffer size for
        // its very first frame, which crashes outright trying to create
        // the backing Cairo surface. Let the window complete one normal
        // frame first, then ask to go fullscreen.
        {
            let window = window.clone();
            glib::timeout_add_local(std::time::Duration::from_millis(400), move || {
                window.fullscreen();
                glib::ControlFlow::Break
            });
        }
    });

    app.run_with_args(&[argv0])
}

/// A small solid-circle pointer cursor built from raw pixel data rather than
/// a themed Xcursor lookup (see the comment at window.set_cursor's call
/// site for why that lookup crashes on this image).
fn build_pointer_cursor() -> gtk::gdk::Cursor {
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
fn draw_protea_mark(cr: &gtk::cairo::Context, width: i32, height: i32) {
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
fn draw_loading_ring(cr: &gtk::cairo::Context, width: i32, height: i32, active_index: usize) {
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

fn build_splash_page() -> (Box, glib::SourceId) {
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

fn build_lock_page(state: &ProteaState) -> (Box, Button) {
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

fn build_desktop_page(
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
fn wire_mode_button(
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
fn build_shell_page(app: &Application, state: &ProteaState) -> gtk::Overlay {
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
fn install_taskbar_auto_hide(page: &Box, revealer: &Revealer) {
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
fn current_datetime_string() -> String {
    std::process::Command::new("date")
        .arg("+%a %d %b %Y  %H:%M:%S")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|text| format!("{} UTC", text.trim()))
        .unwrap_or_else(|| "Time unavailable".to_string())
}

fn state_path() -> std::path::PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        return std::path::PathBuf::from(home).join(".local/share/protea/state");
    }
    std::path::PathBuf::from(".protea/state")
}

fn load_or_initialize(store: &StateStore) -> ProteaState {
    if let Ok(state) = store.load() {
        return state;
    }

    let memory_mb = detect_memory_mb();
    let mut state = ProteaState::new(DeviceProfile::new(
        DeviceClass::Pc,
        HardwareTier::from_memory_mb(memory_mb),
        memory_mb,
        detect_storage_mb(),
        detect_gpu(),
        detect_battery(),
    ));
    state.set_identity(ProteaIdentity::new("local-0001", "Protea User"));
    state.settings.set("theme", "coral");
    state.permissions.grant(Permission::DeviceInformation);
    state.permissions.grant(Permission::Network);
    let _ = store.save(&state);
    state
}

/// Reads the saved state fresh (same pattern as everywhere else in this
/// file - there is no shared in-memory "current mode" to consult) and
/// returns its ModePolicy. Defaults to Desktop's policy if the state
/// file can't be read, rather than guessing performance/battery bias.
fn current_mode_policy() -> ModePolicy {
    StateStore::new(state_path())
        .load()
        .map(|state| state.mode_policy())
        .unwrap_or_else(|_| ModePolicy::for_mode(ProteaMode::Desktop))
}

/// Shows `message` on `status` unless the *current* mode's policy
/// suppresses non-essential notifications (Gaming/Dev) - the real
/// wiring for ModePolicy::suppress_nonessential_notifications, which
/// otherwise has nothing in this app to act on it. Pass
/// `essential: true` for errors and action-required prompts ("Select
/// something first") - those always show regardless of mode, since
/// suppressing them would make an app wrongly look broken or silently
/// do nothing. Pass `false` only for routine "it worked" confirmations
/// ("Saved.", "Copied to X").
fn notify(status: &Label, show_toast: &dyn Fn(&str), message: &str, essential: bool) {
    if essential {
        status.set_text(message);
        return;
    }
    if !current_mode_policy().suppress_nonessential_notifications {
        status.set_text(message);
        show_toast(message);
    }
}

/// One entry in the notification centre.
struct NotificationEntry {
    /// The D-Bus notification id, for entries posted over the bus - lets
    /// a later Notify with replaces_id swap the entry in place and
    /// CloseNotification remove it. None for Protea-internal entries.
    id: Option<u32>,
    app: String,
    summary: String,
    body: String,
    /// (action key, button label) pairs from the sender. The spec's
    /// special "default" key (activate the notification itself) has no
    /// button of its own here.
    actions: Vec<(String, String)>,
    /// Called with the action key when one of the action buttons is used.
    on_action: Option<Rc<dyn Fn(&str)>>,
    /// Called once when the entry leaves the centre (Dismiss, Clear all,
    /// an action, or being pushed out by the history limit).
    on_closed: Option<Rc<dyn Fn()>>,
    /// Body uses the spec's markup subset (sanitised before display).
    body_markup: bool,
    /// Sender's image: image-data, image-path or a file app_icon.
    icon: Option<gtk::gdk_pixbuf::Pixbuf>,
}

impl NotificationEntry {
    /// A Protea-internal entry: no actions, nobody to tell when it closes.
    fn simple(app: &str, summary: &str) -> Self {
        NotificationEntry {
            id: None,
            app: app.to_string(),
            summary: summary.to_string(),
            body: String::new(),
            actions: Vec::new(),
            on_action: None,
            on_closed: None,
            body_markup: false,
            icon: None,
        }
    }
}

/// Shows the toast banner with a message for the given number of ms.
type DisplayToast = Rc<dyn Fn(&str, u64)>;

/// Default toast duration, and the cap applied to a sender's own
/// expire_timeout so a notification can't pin the banner on screen.
const TOAST_DEFAULT_MS: u64 = 3000;
const TOAST_MAX_MS: u64 = 10_000;

/// Oldest entries beyond this are dropped from the centre.
const NOTIFICATION_HISTORY_LIMIT: usize = 50;

const NOTIFICATIONS_BUS_NAME: &str = "org.freedesktop.Notifications";
const NOTIFICATIONS_OBJECT_PATH: &str = "/org/freedesktop/Notifications";
const NOTIFICATIONS_INTERFACE: &str = "org.freedesktop.Notifications";

/// NotificationClosed reasons from the Desktop Notifications spec.
const CLOSED_DISMISSED_BY_USER: u32 = 2;
const CLOSED_BY_CALL: u32 = 3;

/// Introspection data for the freedesktop Desktop Notifications spec
/// (version 1.2) - the interface libnotify/notify-send, GLib's
/// GNotification fallback, browsers and most Linux apps call to post a
/// notification.
const NOTIFICATIONS_INTROSPECTION_XML: &str = r#"<node>
  <interface name="org.freedesktop.Notifications">
    <method name="GetCapabilities">
      <arg direction="out" type="as" name="capabilities"/>
    </method>
    <method name="Notify">
      <arg direction="in" type="s" name="app_name"/>
      <arg direction="in" type="u" name="replaces_id"/>
      <arg direction="in" type="s" name="app_icon"/>
      <arg direction="in" type="s" name="summary"/>
      <arg direction="in" type="s" name="body"/>
      <arg direction="in" type="as" name="actions"/>
      <arg direction="in" type="a{sv}" name="hints"/>
      <arg direction="in" type="i" name="expire_timeout"/>
      <arg direction="out" type="u" name="id"/>
    </method>
    <method name="CloseNotification">
      <arg direction="in" type="u" name="id"/>
    </method>
    <method name="GetServerInformation">
      <arg direction="out" type="s" name="name"/>
      <arg direction="out" type="s" name="vendor"/>
      <arg direction="out" type="s" name="version"/>
      <arg direction="out" type="s" name="spec_version"/>
    </method>
    <signal name="NotificationClosed">
      <arg type="u" name="id"/>
      <arg type="u" name="reason"/>
    </signal>
    <signal name="ActionInvoked">
      <arg type="u" name="id"/>
      <arg type="s" name="action_key"/>
    </signal>
  </interface>
</node>"#;

/// One row currently shown in the notification centre.
struct NotificationRow {
    widget: Box,
    id: Option<u32>,
    on_closed: Option<Rc<dyn Fn()>>,
}

/// The notification centre: the taskbar "Alerts" button, its popover
/// list, and the bookkeeping behind them. Newest first, capped at
/// NOTIFICATION_HISTORY_LIMIT, with an unread count on the button that
/// resets when the centre is opened. Each row has a Dismiss button plus
/// any action buttons its sender asked for. History is in-memory only
/// (cleared on restart).
struct NotificationCenter {
    button: Button,
    popover: gtk::Popover,
    list: Box,
    empty: Label,
    rows: RefCell<Vec<NotificationRow>>,
    unread: Cell<u32>,
}

impl NotificationCenter {
    /// Builds the centre. A plain Button + Popover rather than
    /// gtk::MenuButton, because MenuButton adds a themed arrow icon next
    /// to its label, and icon-theme lookups are one of the paths avoided
    /// throughout this shell.
    fn new() -> Rc<Self> {
        let button = Button::with_label("Alerts");

        let popover = gtk::Popover::new();
        popover.set_parent(&button);
        popover.set_has_arrow(false);

        let content = Box::new(Orientation::Vertical, 8);
        content.set_margin_top(10);
        content.set_margin_bottom(10);
        content.set_margin_start(10);
        content.set_margin_end(10);

        let header = Box::new(Orientation::Horizontal, 8);
        let heading = Label::new(Some("Notifications"));
        heading.add_css_class("heading");
        heading.set_hexpand(true);
        heading.set_halign(gtk::Align::Start);
        let clear = Button::with_label("Clear all");
        header.append(&heading);
        header.append(&clear);
        content.append(&header);

        let empty = Label::new(Some("No notifications yet."));
        empty.add_css_class("dim-label");
        content.append(&empty);

        let list = Box::new(Orientation::Vertical, 6);
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_min_content_width(340);
        scroller.set_min_content_height(320);
        scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroller.set_child(Some(&list));
        content.append(&scroller);
        popover.set_child(Some(&content));

        let center = Rc::new(NotificationCenter {
            button,
            popover,
            list,
            empty,
            rows: RefCell::new(Vec::new()),
            unread: Cell::new(0),
        });

        {
            let popover = center.popover.clone();
            center.button.connect_clicked(move |_| popover.popup());
        }
        {
            // Opening the centre marks everything as read. Weak refs:
            // these handlers live inside widgets the centre itself owns,
            // so strong Rcs here would form a reference cycle.
            let weak = Rc::downgrade(&center);
            center.popover.connect_show(move |_| {
                if let Some(center) = weak.upgrade() {
                    center.mark_read();
                }
            });
        }
        {
            let weak = Rc::downgrade(&center);
            clear.connect_clicked(move |_| {
                if let Some(center) = weak.upgrade() {
                    center.clear();
                    center.mark_read();
                }
            });
        }

        center
    }

    fn mark_read(&self) {
        self.unread.set(0);
        self.button.set_label("Alerts");
    }

    fn refresh_empty(&self) {
        self.empty.set_visible(self.rows.borrow().is_empty());
    }

    /// Takes a row out of the list and bookkeeping, returning its
    /// on_closed callback (not yet called).
    fn take_row(&self, index: usize) -> Option<Rc<dyn Fn()>> {
        let row = self.rows.borrow_mut().remove(index);
        self.list.remove(&row.widget);
        row.on_closed
    }

    /// Removes a row because the user (or the history cap) closed it,
    /// telling its sender.
    fn dismiss_row(&self, widget: &Box) {
        let index = self
            .rows
            .borrow()
            .iter()
            .position(|row| &row.widget == widget);
        if let Some(index) = index {
            if let Some(on_closed) = self.take_row(index) {
                on_closed();
            }
        }
        self.refresh_empty();
    }

    /// Removes the row for a D-Bus id without calling its on_closed -
    /// for CloseNotification (the server reports that close itself) and
    /// for replaces_id (the spec says a replaced notification is not
    /// "closed"). Returns whether a row was found.
    fn remove_id(&self, id: u32) -> bool {
        let index = self.rows.borrow().iter().position(|row| row.id == Some(id));
        let found = index.is_some();
        if let Some(index) = index {
            let _ = self.take_row(index);
        }
        self.refresh_empty();
        found
    }

    fn clear(&self) {
        let rows: Vec<NotificationRow> = self.rows.borrow_mut().drain(..).collect();
        for row in rows {
            self.list.remove(&row.widget);
            if let Some(on_closed) = row.on_closed {
                on_closed();
            }
        }
        self.refresh_empty();
    }

    /// Files an entry, newest first.
    fn record(self: &Rc<Self>, entry: NotificationEntry) {
        if let Some(id) = entry.id {
            self.remove_id(id);
        }

        let row = Box::new(Orientation::Vertical, 2);
        row.add_css_class("protea-notification");

        let meta = Label::new(Some(&format!(
            "{}  |  {}",
            entry.app,
            current_datetime_string()
        )));
        meta.add_css_class("dim-label");
        meta.set_halign(gtk::Align::Start);
        row.append(&meta);

        let summary_label = Label::new(Some(&entry.summary));
        summary_label.add_css_class("heading");
        summary_label.set_halign(gtk::Align::Start);
        summary_label.set_wrap(true);
        summary_label.set_xalign(0.0);
        summary_label.set_hexpand(true);
        let head = Box::new(Orientation::Horizontal, 8);
        if let Some(icon) = &entry.icon {
            let picture = gtk::Picture::new();
            display_pixbuf(&picture, icon);
            picture.set_size_request(NOTIFICATION_ICON_SIZE, NOTIFICATION_ICON_SIZE);
            picture.set_valign(gtk::Align::Start);
            head.append(&picture);
        }
        head.append(&summary_label);
        row.append(&head);

        if !entry.body.is_empty() {
            let body_label = Label::new(None);
            if entry.body_markup {
                // Always valid Pango markup - see protea_core::markup.
                body_label.set_markup(&protea_core::markup::sanitize_body(&entry.body));
            } else {
                body_label.set_text(&entry.body);
            }
            body_label.set_halign(gtk::Align::Start);
            body_label.set_wrap(true);
            body_label.set_xalign(0.0);
            row.append(&body_label);
        }

        let buttons = Box::new(Orientation::Horizontal, 6);
        buttons.set_halign(gtk::Align::End);
        for (key, label) in &entry.actions {
            if key == "default" {
                continue;
            }
            let action_button = Button::with_label(label);
            let key = key.clone();
            let on_action = entry.on_action.clone();
            let weak = Rc::downgrade(self);
            let row_for_action = row.clone();
            action_button.connect_clicked(move |_| {
                if let Some(on_action) = &on_action {
                    on_action(&key);
                }
                if let Some(center) = weak.upgrade() {
                    center.dismiss_row(&row_for_action);
                }
            });
            buttons.append(&action_button);
        }
        let dismiss = Button::with_label("Dismiss");
        {
            let weak = Rc::downgrade(self);
            let row_for_dismiss = row.clone();
            dismiss.connect_clicked(move |_| {
                if let Some(center) = weak.upgrade() {
                    center.dismiss_row(&row_for_dismiss);
                }
            });
        }
        buttons.append(&dismiss);
        row.append(&buttons);

        self.list.prepend(&row);
        self.rows.borrow_mut().insert(
            0,
            NotificationRow {
                widget: row,
                id: entry.id,
                on_closed: entry.on_closed,
            },
        );
        let oldest = {
            let rows = self.rows.borrow();
            if rows.len() > NOTIFICATION_HISTORY_LIMIT {
                rows.last().map(|row| row.widget.clone())
            } else {
                None
            }
        };
        if let Some(oldest) = oldest {
            self.dismiss_row(&oldest);
        }
        self.refresh_empty();

        if !self.popover.is_visible() {
            self.unread.set(self.unread.get() + 1);
            self.button
                .set_label(&format!("Alerts ({})", self.unread.get()));
        }
    }
}

/// Makes the shell the session's notification daemon by owning
/// org.freedesktop.Notifications on the session D-Bus, so any app -
/// not just Protea's own pages - can post notifications into the
/// centre and the toast. Needs a session bus (the image launches the
/// shell under dbus-run-session); without one this logs a line to
/// stderr and the shell carries on with in-process toasts only.
fn start_notification_server(display_toast: DisplayToast, center: Rc<NotificationCenter>) {
    use gtk::gio;

    let node = match gio::DBusNodeInfo::for_xml(NOTIFICATIONS_INTROSPECTION_XML) {
        Ok(node) => node,
        Err(error) => {
            eprintln!("protea-desktop: bad notification introspection XML: {error}");
            return;
        }
    };
    let Some(interface) = node.lookup_interface(NOTIFICATIONS_INTERFACE) else {
        eprintln!("protea-desktop: notification interface missing from introspection XML");
        return;
    };
    let next_id = Rc::new(Cell::new(1u32));

    let _owner = gio::bus_own_name(
        gio::BusType::Session,
        NOTIFICATIONS_BUS_NAME,
        gio::BusNameOwnerFlags::REPLACE,
        move |connection, _name| {
            let display_toast = display_toast.clone();
            let center = center.clone();
            let next_id = next_id.clone();
            let registration = connection
                .register_object(NOTIFICATIONS_OBJECT_PATH, &interface)
                .method_call(
                    move |connection, _sender, _path, _interface, method, params, invocation| {
                        handle_notifications_call(
                            &connection,
                            method,
                            &params,
                            invocation,
                            &display_toast,
                            &center,
                            &next_id,
                        );
                    },
                )
                .build();
            if let Err(error) = registration {
                eprintln!("protea-desktop: could not register notification server: {error}");
            }
        },
        |_connection, _name| {},
        |_connection, name| {
            eprintln!(
                "protea-desktop: could not own {name} (no session bus, or another notification daemon holds it) - in-process toasts only"
            );
        },
    );
}

fn emit_notification_closed(connection: &gtk::gio::DBusConnection, id: u32, reason: u32) {
    let _ = connection.emit_signal(
        None,
        NOTIFICATIONS_OBJECT_PATH,
        NOTIFICATIONS_INTERFACE,
        "NotificationClosed",
        Some(&(id, reason).to_variant()),
    );
}

/// Toast duration for a sender's expire_timeout: -1 means "server
/// default", 0 means "never expire" (the entry stays in the centre, so
/// the banner just uses the cap), positive values are milliseconds.
fn toast_duration_ms(expire_timeout: i32) -> u64 {
    match expire_timeout {
        t if t < 0 => TOAST_DEFAULT_MS,
        0 => TOAST_MAX_MS,
        t => (t as u64).clamp(1000, TOAST_MAX_MS),
    }
}

const NOTIFICATION_ICON_SIZE: i32 = 40;

/// The notification's image, by the spec's priority: image-data,
/// image-path, app_icon, then the deprecated icon_data. Only raw pixel
/// data and file paths/file:// URIs are used; themed icon names are
/// skipped (icon-theme lookups are kept off this image).
fn notification_icon(
    hints: &HashMap<String, glib::Variant>,
    app_icon: &str,
) -> Option<gtk::gdk_pixbuf::Pixbuf> {
    let from_data = |key: &str| hints.get(key).and_then(pixbuf_from_image_data);
    let from_path = |key: &str| {
        hints
            .get(key)
            .and_then(|value| value.get::<String>())
            .and_then(|path| pixbuf_from_icon_path(&path))
    };
    from_data("image-data")
        .or_else(|| from_data("image_data"))
        .or_else(|| from_path("image-path"))
        .or_else(|| from_path("image_path"))
        .or_else(|| pixbuf_from_icon_path(app_icon))
        .or_else(|| from_data("icon_data"))
}

/// An image-data hint: (width, height, rowstride, has_alpha,
/// bits_per_sample, channels, data). Every field is checked before the
/// pixels are handed to gdk-pixbuf, which trusts them completely.
fn pixbuf_from_image_data(value: &glib::Variant) -> Option<gtk::gdk_pixbuf::Pixbuf> {
    if value.n_children() != 7 {
        return None;
    }
    let width = value.child_value(0).get::<i32>()?;
    let height = value.child_value(1).get::<i32>()?;
    let rowstride = value.child_value(2).get::<i32>()?;
    let has_alpha = value.child_value(3).get::<bool>()?;
    let bits = value.child_value(4).get::<i32>()?;
    let channels = value.child_value(5).get::<i32>()?;
    let data = value.child_value(6).get::<Vec<u8>>()?;
    let expected_channels = if has_alpha { 4 } else { 3 };
    if !(1..=1024).contains(&width)
        || !(1..=1024).contains(&height)
        || bits != 8
        || channels != expected_channels
        || rowstride < width * channels
    {
        return None;
    }
    // The last row only needs width*channels bytes, not a full stride.
    let needed = (rowstride as usize) * (height as usize - 1) + (width * channels) as usize;
    if data.len() < needed {
        return None;
    }
    let bytes = glib::Bytes::from_owned(data);
    let pixbuf = gtk::gdk_pixbuf::Pixbuf::from_bytes(
        &bytes,
        gtk::gdk_pixbuf::Colorspace::Rgb,
        has_alpha,
        8,
        width,
        height,
        rowstride,
    );
    pixbuf.scale_simple(
        NOTIFICATION_ICON_SIZE,
        NOTIFICATION_ICON_SIZE,
        gtk::gdk_pixbuf::InterpType::Bilinear,
    )
}

fn pixbuf_from_icon_path(path: &str) -> Option<gtk::gdk_pixbuf::Pixbuf> {
    let path = path.strip_prefix("file://").unwrap_or(path);
    if !path.starts_with('/') || !std::path::Path::new(path).is_file() {
        return None;
    }
    gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(
        path,
        NOTIFICATION_ICON_SIZE,
        NOTIFICATION_ICON_SIZE,
        true,
    )
    .ok()
}

fn handle_notifications_call(
    connection: &gtk::gio::DBusConnection,
    method: &str,
    params: &glib::Variant,
    invocation: gtk::gio::DBusMethodInvocation,
    display_toast: &DisplayToast,
    center: &Rc<NotificationCenter>,
    next_id: &Cell<u32>,
) {
    match method {
        "GetCapabilities" => {
            // "persistence": notifications stay in the centre until
            // dismissed. "actions": senders' action buttons are shown.
            // "body-markup": <b> <i> <u> are rendered, links/images are
            // flattened to text. "icon-static": image-data, image-path and
            // file-path app icons are shown (themed icon names are not -
            // icon-theme lookups are avoided on this image).
            let capabilities = vec![
                "actions".to_string(),
                "body".to_string(),
                "body-markup".to_string(),
                "icon-static".to_string(),
                "persistence".to_string(),
            ];
            invocation.return_value(Some(&(capabilities,).to_variant()));
        }
        "GetServerInformation" => {
            let info = (
                "Protea".to_string(),
                "Protea OS".to_string(),
                env!("CARGO_PKG_VERSION").to_string(),
                "1.2".to_string(),
            );
            invocation.return_value(Some(&info.to_variant()));
        }
        "Notify" => {
            let text = |index: usize| {
                params
                    .child_value(index)
                    .get::<String>()
                    .unwrap_or_default()
            };
            let app_name = text(0);
            let replaces_id = params.child_value(1).get::<u32>().unwrap_or(0);
            let app_icon = text(2);
            let summary = text(3);
            let body = text(4);
            // Flat list of alternating key, label.
            let action_list = params
                .child_value(5)
                .get::<Vec<String>>()
                .unwrap_or_default();
            let actions: Vec<(String, String)> = action_list
                .chunks(2)
                .filter(|pair| pair.len() == 2)
                .map(|pair| (pair[0].clone(), pair[1].clone()))
                .collect();
            let hints = params
                .child_value(6)
                .get::<HashMap<String, glib::Variant>>()
                .unwrap_or_default();
            // Urgency hint: 0 low, 1 normal, 2 critical.
            let urgency = hints
                .get("urgency")
                .and_then(|value| value.get::<u8>())
                .unwrap_or(1);
            let icon = notification_icon(&hints, &app_icon);
            let expire_timeout = params.child_value(7).get::<i32>().unwrap_or(-1);

            let id = if replaces_id != 0 {
                replaces_id
            } else {
                let id = next_id.get();
                next_id.set(id.wrapping_add(1).max(1));
                id
            };

            let app = if app_name.is_empty() {
                "Unknown app".to_string()
            } else {
                app_name
            };

            let on_action: Rc<dyn Fn(&str)> = {
                let connection = connection.clone();
                Rc::new(move |key: &str| {
                    let _ = connection.emit_signal(
                        None,
                        NOTIFICATIONS_OBJECT_PATH,
                        NOTIFICATIONS_INTERFACE,
                        "ActionInvoked",
                        Some(&(id, key.to_string()).to_variant()),
                    );
                })
            };
            let on_closed: Rc<dyn Fn()> = {
                let connection = connection.clone();
                Rc::new(move || emit_notification_closed(&connection, id, CLOSED_DISMISSED_BY_USER))
            };

            let plain_body = protea_core::markup::strip_markup(&body);
            let toast_line = if plain_body.is_empty() {
                format!("{app}: {summary}")
            } else {
                format!("{app}: {summary} - {plain_body}")
            };

            // Always kept in the centre - in Gaming/Dev mode that's where
            // you find what you missed. Only the banner is suppressed,
            // and critical notifications break through regardless.
            center.record(NotificationEntry {
                id: Some(id),
                app,
                summary,
                body,
                actions,
                on_action: Some(on_action),
                on_closed: Some(on_closed),
                body_markup: true,
                icon,
            });
            if urgency >= 2 || !current_mode_policy().suppress_nonessential_notifications {
                display_toast(&toast_line, toast_duration_ms(expire_timeout));
            }
            invocation.return_value(Some(&(id,).to_variant()));
        }
        "CloseNotification" => {
            let id = params.child_value(0).get::<u32>().unwrap_or(0);
            center.remove_id(id);
            emit_notification_closed(connection, id, CLOSED_BY_CALL);
            invocation.return_value(None);
        }
        _ => invocation.return_dbus_error(
            "org.freedesktop.DBus.Error.UnknownMethod",
            &format!("Unknown method {method}"),
        ),
    }
}

/// Toast sink for the standalone `--app <name>` debug windows, which have
/// no shell overlay to show a toast in.
fn no_toast() -> Rc<dyn Fn(&str)> {
    Rc::new(|_: &str| {})
}

/// Like notify(), for events with no natural status label to update
/// (mode switching) - just the toast, same suppression rule.
fn toast_if_allowed(show_toast: &dyn Fn(&str), message: &str) {
    if !current_mode_policy().suppress_nonessential_notifications {
        show_toast(message);
    }
}

fn detect_memory_mb() -> u64 {
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|text| {
            text.lines()
                .find(|line| line.starts_with("MemTotal:"))
                .and_then(|line| line.split_whitespace().nth(1))
                .and_then(|value| value.parse::<u64>().ok())
                .map(|kb| kb / 1024)
        })
        .unwrap_or(0)
}

const WALLPAPER_DIR: &str = "/usr/share/protea/wallpapers";

/// Bundled wallpapers (licensed South African heritage photography plus
/// Protea branding art - see assets/wallpapers/CREDITS.md), sorted for a
/// stable, predictable order wherever they're listed (here and in the
/// Settings wallpaper picker). Empty when the directory is absent, e.g.
/// running the shell outside the built Protea image during development.
fn list_wallpapers() -> Vec<std::path::PathBuf> {
    let mut entries: Vec<_> = std::fs::read_dir(WALLPAPER_DIR)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            matches!(
                path.extension().and_then(|ext| ext.to_str()),
                Some("jpg") | Some("jpeg") | Some("png")
            )
        })
        .collect();
    entries.sort();
    entries
}

/// Picks the wallpaper to show: the user's saved choice from Settings if
/// one is set (an empty "wallpaper" setting means "no preference"), else
/// falls back to the current time as a cheap, dependency-free source of
/// variety. Returns None when there are no bundled wallpapers at all.
fn select_wallpaper() -> Option<std::path::PathBuf> {
    // Confirmed by direct test: the crash still happens identically with
    // this returning None unconditionally (see git history for the
    // temporary diagnostic that proved it) - and separately, the CI boot
    // test never clicks "Sign In" so it never even reaches the desktop
    // page this CSS applies to. Wallpaper loading was never the cause;
    // restored to real behaviour.
    let entries = list_wallpapers();
    if entries.is_empty() {
        return None;
    }

    if let Ok(state) = StateStore::new(state_path()).load() {
        if let Some(chosen) = state.settings.get("wallpaper") {
            if !chosen.is_empty() {
                if let Some(path) = entries
                    .iter()
                    .find(|path| path.file_name().and_then(|name| name.to_str()) == Some(chosen))
                {
                    return Some(path.clone());
                }
            }
        }
    }

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let index = (nanos as usize) % entries.len();
    Some(entries[index].clone())
}

fn apply_css() {
    let provider = gtk::CssProvider::new();
    let background = match select_wallpaper() {
        Some(path) => format!(
            // "contain" rather than "cover": one bundled wallpaper
            // (richtersveld.jpg) has an extreme ~7:1 banner aspect ratio.
            // "cover" would need to scale that up enormously to fill a
            // normal screen height, which is a strong candidate for the
            // "too big" Cairo surface crash that started appearing the
            // moment wallpapers and JPEG decoding both actually started
            // working for the first time. "contain" never scales up
            // anywhere near as aggressively regardless of source aspect
            // ratio, at the cost of occasional letterboxing.
            "window {{ background-image: url(\"{}\"); background-size: contain; background-position: center; background-repeat: no-repeat; }}",
            path.display()
        ),
        None => "window { background: #17120f; }".to_string(),
    };
    provider.load_from_data(&format!(
        "{background}
        .title-1 {{ font-weight: 800; font-size: 34px; }}
        .protea-logo {{ font-weight: 900; font-size: 56px; letter-spacing: 4px; color: #f4e9c1; }}
        .protea-splash {{ background-color: #17120f; }}
        .protea-notification {{ padding: 8px; border-radius: 8px; background-color: rgba(255,255,255,0.06); }}
        .protea-toast {{ background-color: rgba(23,18,15,0.92); color: #f4e9c1; padding: 10px 18px; border-radius: 10px; font-weight: 600; }}
        .protea-lockscreen {{ background-color: rgba(0,0,0,0.45); }}
        .protea-lock-name {{ font-weight: 700; font-size: 22px; }}
        .protea-avatar {{ background-color: #c0453a; border-radius: 48px; color: white; font-weight: 700; font-size: 34px; }}
        .protea-welcome {{ font-size: 15px; font-style: italic; color: #f4e9c1; }}
        .protea-taskbar {{ background-color: rgba(23,18,15,0.78); }}
        "
    ));
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

fn detect_storage_mb() -> u64 {
    std::process::Command::new("df")
        .args(["-Pm", "/"])
        .output()
        .ok()
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .and_then(|text| text.lines().nth(1).map(str::to_string))
        .and_then(|line| {
            line.split_whitespace()
                .nth(1)
                .and_then(|v| v.parse::<u64>().ok())
        })
        .unwrap_or(0)
}

fn detect_gpu() -> bool {
    std::fs::read_dir("/sys/class/drm")
        .ok()
        .map(|entries| {
            entries
                .flatten()
                .any(|entry| entry.file_name().to_string_lossy().starts_with("card"))
        })
        .unwrap_or(false)
}

fn detect_battery() -> bool {
    std::fs::read_dir("/sys/class/power_supply")
        .ok()
        .map(|entries| {
            entries.flatten().any(|entry| {
                let name = entry.file_name().to_string_lossy().to_ascii_uppercase();
                name.starts_with("BAT")
            })
        })
        .unwrap_or(false)
}

/// Wired interfaces as S20network sees them: real network devices that
/// aren't loopback or wireless (real PCs name theirs enp3s0/eno1, not
/// eth0). There is no Wi-Fi stack and no static-IP configuration, so
/// this is a status readout, not a settings surface.
fn wired_interfaces() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir("/sys/class/net")
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| {
                    let path = entry.path();
                    entry.file_name() != "lo"
                        && !path.join("wireless").exists()
                        && !path.join("phy80211").exists()
                        && path.join("device").exists()
                })
                .map(|entry| entry.file_name().to_string_lossy().to_string())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

fn detect_network_status() -> String {
    let interfaces = wired_interfaces();
    if interfaces.is_empty() {
        return "No wired network adapter found".to_string();
    }
    let mut lines = Vec::new();
    for iface in interfaces {
        let operstate = std::fs::read_to_string(format!("/sys/class/net/{iface}/operstate"))
            .map(|value| value.trim().to_string())
            .unwrap_or_else(|_| "unknown".to_string());
        if operstate != "up" {
            lines.push(format!("{iface}: not connected"));
            continue;
        }
        let address = std::process::Command::new("ip")
            .args(["-4", "-o", "addr", "show", &iface])
            .output()
            .ok()
            .filter(|output| output.status.success())
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .and_then(|text| {
                let mut words = text.split_whitespace();
                words.find(|&word| word == "inet")?;
                words
                    .next()
                    .map(|cidr| cidr.split('/').next().unwrap_or(cidr).to_string())
            });
        lines.push(match address {
            Some(ip) => format!("{iface}: {ip} (DHCP)"),
            None => format!("{iface}: connected, no address yet"),
        });
    }
    lines.join("\n")
}

/// Where a launcher entry's Exec command should go. Protea's own bundled
/// apps are all `protea-desktop --app <name>`; recognising that pattern
/// lets the launcher switch the shell's app_stack in place instead of
/// spawning a second process - the one piece of real window management
/// Protea has without compositor-level foreign-toplevel support (see
/// docs/IMPLEMENTATION-STATUS.md). Anything else falls back to a real
/// spawned process, same as before.
fn classify_internal_app(command: &[String]) -> Option<&'static str> {
    let pos = command.iter().position(|arg| arg == "--app")?;
    match command.get(pos + 1)?.as_str() {
        "settings" => Some("settings"),
        "notes" => Some("notes"),
        "calculator" => Some("calculator"),
        "documents" => Some("documents"),
        "spreadsheet" => Some("spreadsheet"),
        "mmino" => Some("mmino"),
        "files" => Some("files"),
        "calendar" => Some("calendar"),
        "devtools" => Some("devtools"),
        "photos" => Some("photos"),
        "pdfviewer" => Some("pdfviewer"),
        "browser" => Some("browser"),
        _ => None,
    }
}

fn open_app_launcher(
    app: &Application,
    running_apps: RunningApps,
    running_box: &Box,
    app_stack: &Stack,
) {
    let window = ApplicationWindow::builder()
        .application(app)
        .title("Protea Start Menu")
        .default_width(520)
        .default_height(620)
        .build();

    let root = Box::new(Orientation::Vertical, 12);
    root.set_margin_top(20);
    root.set_margin_bottom(20);
    root.set_margin_start(20);
    root.set_margin_end(20);

    let title = Label::new(Some("Protea"));
    title.add_css_class("title-2");
    root.append(&title);

    let search = SearchEntry::new();
    search.set_placeholder_text(Some("Search applications"));
    root.append(&search);

    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::None);

    let applications = discover_applications();
    if applications.is_empty() {
        list.append(&Label::new(Some("No desktop applications were found.")));
    } else {
        for (name, command) in applications {
            let button = Button::with_label(&name);
            button.set_halign(gtk::Align::Fill);
            button.set_hexpand(true);
            let launch_command = command.clone();
            let launch_name = name.clone();
            let running_apps = running_apps.clone();
            let running_box = running_box.clone();
            let window_for_launch = window.clone();
            let app_stack_for_launch = app_stack.clone();
            button.connect_clicked(move |_| {
                if let Some(page_name) = classify_internal_app(&launch_command) {
                    window_for_launch.close();
                    app_stack_for_launch.set_visible_child_name(page_name);
                    return;
                }

                match launch_application(&launch_command) {
                    Ok(child) => {
                        spawn_tracked(child, &launch_name, running_apps.clone(), &running_box);
                        window_for_launch.close();
                    }
                    Err(error) => {
                        eprintln!("Protea: could not launch {launch_name}: {error}");
                    }
                }
            });

            let row = gtk::ListBoxRow::new();
            row.set_child(Some(&button));
            row.set_widget_name(&name.to_ascii_lowercase());
            list.append(&row);
        }
    }

    let list_for_filter = list.clone();
    search.connect_search_changed(move |entry| {
        let query = entry.text().to_string().to_ascii_lowercase();
        list_for_filter.set_filter_func(move |row| {
            query.is_empty() || row.widget_name().to_ascii_lowercase().contains(&query)
        });
    });

    root.append(&list);
    window.set_child(Some(&root));
    window.present();
    search.grab_focus();
}

/// Adds a taskbar entry for a just-launched app. Protea cannot focus or
/// restore the app's real window yet (no compositor shell-protocol
/// integration), so the entry's one honest action is ending the process.
/// Starts a program that opens its own Wayland window (terminal,
/// browser) and returns its pid. The shell's launcher also lists it in
/// the taskbar's running-apps row so it can be ended from there.
type ExternalLauncher = Rc<dyn Fn(&str, std::process::Command) -> std::io::Result<u32>>;

fn tracking_launcher(running_apps: RunningApps, running_box: Box) -> ExternalLauncher {
    Rc::new(move |name: &str, mut command: std::process::Command| {
        let child = command.spawn()?;
        let pid = child.id();
        spawn_tracked(child, name, running_apps.clone(), &running_box);
        Ok(pid)
    })
}

/// For the standalone `--app` windows, which have no taskbar: the child
/// is reaped on a thread so it never lingers as a zombie.
fn untracked_launcher() -> ExternalLauncher {
    Rc::new(|_name: &str, mut command: std::process::Command| {
        let mut child = command.spawn()?;
        let pid = child.id();
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(pid)
    })
}

/// True while `pid` exists and isn't a zombie (taskbar children are
/// reaped every 2 s, so a finished app turns false within that).
fn process_running(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| {
            stat.rsplit_once(')').and_then(|(_, rest)| {
                rest.split_whitespace()
                    .next()
                    .map(|state| state != "Z" && state != "X")
            })
        })
        .unwrap_or(false)
}

fn program_in_path(program: &str) -> bool {
    std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
        .unwrap_or(false)
}

/// foot: a native Wayland terminal (real PTY, colours, full-screen
/// programs like vi/top). Optionally runs `program` instead of a shell.
fn terminal_command(program: &[String]) -> std::process::Command {
    let mut command = std::process::Command::new("foot");
    if let Ok(home) = std::env::var("HOME") {
        command.current_dir(home);
    }
    // foot needs a UTF-8 locale; S99protea sets LANG, this is a fallback.
    if std::env::var_os("LANG").is_none() {
        command.env("LANG", "C.UTF-8");
    }
    if !program.is_empty() {
        command.arg("--");
        command.args(program);
    }
    command
}

const BROWSER_HOME: &str = "file:///usr/share/protea/browser-home.html";

/// cog: the WPE WebKit browser shell, on its Wayland platform plug-in.
/// `size` sets its window size (it has no decorations to resize with).
fn browser_command(url: &str, size: Option<(i32, i32)>) -> std::process::Command {
    let mut command = std::process::Command::new("cog");
    command.arg("--platform=wl").arg(url);
    if let Some((width, height)) = size {
        command.env("COG_PLATFORM_WL_VIEW_WIDTH", width.to_string());
        command.env("COG_PLATFORM_WL_VIEW_HEIGHT", height.to_string());
    }
    command
}

/// Sends a command to the running cog over D-Bus (open/previous/next/
/// reload/quit) without blocking the UI.
fn cogctl(args: &[&str]) -> std::io::Result<()> {
    let mut child = std::process::Command::new("cogctl").args(args).spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// QEMU test mode only: starts the terminal and the browser exactly as
/// the shell does, then reports whether each was still running 15 s
/// later, with the tail of its output. Both are closed afterwards.
fn run_external_app_self_test() {
    let tests = [
        (
            "terminal",
            "PROTEA_TERMINAL",
            terminal_command(&["sleep".to_string(), "120".to_string()]),
        ),
        (
            "browser",
            "PROTEA_BROWSER",
            browser_command(BROWSER_HOME, Some((800, 560))),
        ),
    ];
    let mut started = Vec::new();
    for (name, marker, mut command) in tests {
        let log_path = format!("/tmp/protea-{name}-test.log");
        if let Ok(file) = std::fs::File::create(&log_path) {
            if let Ok(copy) = file.try_clone() {
                command.stdout(copy);
            }
            command.stderr(file);
        }
        match command.spawn() {
            Ok(child) => {
                eprintln!("{marker}_STARTED");
                started.push((marker, log_path, child));
            }
            Err(error) => eprintln!("{marker}_FAILED could not start: {error}"),
        }
    }
    let started = RefCell::new(started);
    glib::timeout_add_seconds_local(15, move || {
        for (marker, log_path, mut child) in started.borrow_mut().drain(..) {
            let verdict = match child.try_wait() {
                Ok(None) => format!("{marker}_OK"),
                Ok(Some(status)) => format!("{marker}_FAILED exited early ({status})"),
                Err(error) => format!("{marker}_FAILED {error}"),
            };
            let log = std::fs::read_to_string(&log_path).unwrap_or_default();
            let lines: Vec<&str> = log.lines().collect();
            for line in &lines[lines.len().saturating_sub(25)..] {
                eprintln!("[{marker} log] {line}");
            }
            eprintln!("{verdict}");
            let _ = child.kill();
            let _ = child.wait();
        }
        let load = std::fs::read_to_string("/proc/loadavg").unwrap_or_default();
        eprintln!("[self-test] loadavg {}", load.trim());
        let weston = std::fs::read_to_string("/var/log/weston.log").unwrap_or_default();
        let lines: Vec<&str> = weston.lines().collect();
        for line in &lines[lines.len().saturating_sub(30)..] {
            eprintln!("[weston] {line}");
        }
        glib::ControlFlow::Break
    });
}

/// Browser's real content: an address bar and navigation controls that
/// drive cog (WPE WebKit) in its own window. WebKit renders the pages -
/// HTML5, CSS, JavaScript, HTTPS - and this page is its chrome, talking
/// to it through cogctl over the session bus. Weston has no taskbar
/// protocol, so the browser window can't be raised from here: Super+Tab
/// switches between it and the desktop.
fn build_browser_page(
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
fn open_browser_window(app: &Application) {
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

fn spawn_tracked(
    child: std::process::Child,
    name: &str,
    running_apps: RunningApps,
    running_box: &Box,
) {
    let kill_button = Button::with_label(name);
    kill_button.set_tooltip_text(Some("Running - click to end this application"));
    running_box.append(&kill_button);
    running_apps.borrow_mut().push(RunningApp {
        child,
        button: kill_button.clone(),
    });

    let running_apps_for_kill = running_apps.clone();
    let name_for_kill = name.to_string();
    kill_button.connect_clicked(move |button| {
        let mut apps = running_apps_for_kill.borrow_mut();
        if let Some(pos) = apps.iter().position(|running| &running.button == button) {
            let mut running = apps.remove(pos);
            if let Err(error) = running.child.kill() {
                eprintln!("Protea: could not stop {name_for_kill}: {error}");
            }
            running.button.unparent();
        }
    });
}

fn discover_applications() -> Vec<(String, Vec<String>)> {
    let mut apps = BTreeMap::<String, Vec<String>>::new();
    let mut directories = vec![std::path::PathBuf::from("/usr/share/applications")];

    if let Ok(home) = std::env::var("HOME") {
        directories.push(std::path::PathBuf::from(home).join(".local/share/applications"));
    }

    for directory in directories {
        let Ok(entries) = std::fs::read_dir(directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|v| v.to_str()) != Some("desktop") {
                continue;
            }

            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let Some((name, exec, hidden, no_display, try_exec, terminal)) =
                parse_desktop_entry(&text)
            else {
                continue;
            };

            if hidden || no_display || !desktop_entry_supported(&try_exec) {
                continue;
            }
            // foot's client/server pair needs a running foot server, which
            // Protea doesn't start; plain "foot" is the terminal entry.
            let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if file_name == "footclient.desktop" || file_name == "foot-server.desktop" {
                continue;
            }

            let Some(mut command) = parse_exec_command(&exec) else {
                continue;
            };
            // Terminal=true programs run inside foot when it's installed.
            if terminal {
                if !program_in_path("foot") {
                    continue;
                }
                let mut wrapped = vec!["foot".to_string(), "--".to_string()];
                wrapped.append(&mut command);
                command = wrapped;
            }

            apps.entry(name).or_insert(command);
        }
    }

    apps.into_iter().collect()
}

fn parse_desktop_entry(text: &str) -> Option<(String, String, bool, bool, Option<String>, bool)> {
    let mut in_entry = false;
    let mut name = None;
    let mut exec = None;
    let mut hidden = false;
    let mut no_display = false;
    let mut try_exec = None;
    let mut terminal = false;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line == "[Desktop Entry]" {
            in_entry = true;
            continue;
        }
        if !in_entry {
            continue;
        }
        if line.starts_with('[') {
            break;
        }

        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();

        match key {
            "Type" if value != "Application" => return None,
            "Name" if name.is_none() => name = Some(value.to_string()),
            "Exec" if exec.is_none() => exec = Some(value.to_string()),
            "Hidden" => hidden = value.eq_ignore_ascii_case("true"),
            "NoDisplay" => no_display = value.eq_ignore_ascii_case("true"),
            "TryExec" if !value.is_empty() => try_exec = Some(value.to_string()),
            "Terminal" => terminal = value.eq_ignore_ascii_case("true"),
            _ => {}
        }
    }

    Some((name?, exec?, hidden, no_display, try_exec, terminal))
}

fn desktop_entry_supported(try_exec: &Option<String>) -> bool {
    let Some(program) = try_exec else {
        return true;
    };

    if program.contains('/') {
        return std::path::Path::new(program).is_file();
    }

    std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
        .unwrap_or(false)
}

fn parse_exec_command(exec: &str) -> Option<Vec<String>> {
    let tokens = shell_like_tokens(exec)?;
    let mut command = Vec::with_capacity(tokens.len());

    for token in tokens {
        if token.starts_with('%') {
            continue;
        }

        let cleaned = token
            .replace("%u", "")
            .replace("%U", "")
            .replace("%f", "")
            .replace("%F", "");
        if !cleaned.is_empty() {
            command.push(cleaned);
        }
    }

    if command.is_empty() {
        None
    } else {
        Some(command)
    }
}

fn shell_like_tokens(input: &str) -> Option<Vec<String>> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut chars = input.chars().peekable();
    let mut quote: Option<char> = None;

    while let Some(ch) = chars.next() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else if q == '"' && ch == '\\' {
                let next = chars.next()?;
                current.push(next);
            } else {
                current.push(ch);
            }
            continue;
        }

        match ch {
            '"' | '\'' => quote = Some(ch),
            '\\' => {
                let next = chars.next()?;
                current.push(next);
            }
            c if c.is_whitespace() => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }

    if quote.is_some() {
        return None;
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    Some(tokens)
}

fn launch_application(command: &[String]) -> std::io::Result<std::process::Child> {
    let Some(program) = command.first() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "empty command",
        ));
    };

    let mut process = std::process::Command::new(program);
    if command.len() > 1 {
        process.args(&command[1..]);
    }
    process.spawn()
}

/// Settings' real content, shared by the in-shell "settings" stack page and
/// the standalone `--app settings` debug window - `back_label`/`on_back`
/// are the only difference between the two (switch the shell's app_stack
/// back vs. close a real window).
fn build_settings_page(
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
fn open_settings_window(app: &Application) {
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

fn notes_path() -> std::path::PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        return std::path::PathBuf::from(home).join(".local/share/protea/notes.txt");
    }
    std::path::PathBuf::from(".protea/notes.txt")
}

/// Notes' real content, shared by the in-shell "notes" stack page and the
/// standalone `--app notes` debug window.
fn build_notes_page(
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
fn open_notes_window(app: &Application) {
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

type CalculatorState = Rc<RefCell<(f64, Option<char>, String)>>;

/// Calculator's real content, shared by the in-shell "calculator" stack
/// page and the standalone `--app calculator` debug window.
fn build_calculator_page(back_label: &str, on_back: impl Fn() + 'static) -> Box {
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
fn open_calculator_window(app: &Application) {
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

fn document_path() -> std::path::PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        return std::path::PathBuf::from(home).join(".local/share/protea/document.txt");
    }
    std::path::PathBuf::from(".protea/document.txt")
}

/// Formatting sidecar for document.txt: one "<tag> <start> <end>" line
/// per bold/italic/underline range, in character offsets.
fn document_format_path() -> std::path::PathBuf {
    document_path().with_extension("fmt")
}

const DOCUMENT_TAGS: [&str; 3] = ["bold", "italic", "underline"];

/// Character-offset ranges covered by a tag, in buffer order.
fn tag_ranges(buffer: &gtk::TextBuffer, tag: &gtk::TextTag) -> Vec<(i32, i32)> {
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

fn serialize_document_format(buffer: &gtk::TextBuffer) -> String {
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
fn apply_document_format(buffer: &gtk::TextBuffer, text: &str) {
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
fn build_document_page(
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
    toolbar.append(&bold_button);
    toolbar.append(&italic_button);
    toolbar.append(&underline_button);
    root.append(&toolbar);

    let scroller = gtk::ScrolledWindow::new();
    scroller.set_vexpand(true);
    let text_view = gtk::TextView::new();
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
fn open_document_window(app: &Application) {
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

type SpreadsheetGrid = Vec<Vec<gtk::Entry>>;
const SPREADSHEET_COLS: usize = 8;
const SPREADSHEET_ROWS: usize = 15;
const SPREADSHEET_TIP: &str =
    "Type a value or a formula like =A1+B2*2 or =SUM(A1:A10). Formulas update when you leave a cell or press Enter.";

fn spreadsheet_path() -> std::path::PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        return std::path::PathBuf::from(home).join(".local/share/protea/spreadsheet.csv");
    }
    std::path::PathBuf::from(".protea/spreadsheet.csv")
}

/// Raw contents of every cell: the stored formula where a cell has one
/// (and is still showing that formula's last result), otherwise the
/// cell's own text. Also forgets a formula once the user has typed a
/// plain value over its result.
fn spreadsheet_raw(
    cells: &SpreadsheetGrid,
    formulas: &RefCell<Vec<Vec<Option<String>>>>,
    shown: &RefCell<Vec<Vec<String>>>,
) -> Vec<Vec<String>> {
    let mut formulas = formulas.borrow_mut();
    let shown = shown.borrow();
    let mut raw = Vec::with_capacity(SPREADSHEET_ROWS);
    for row in 0..SPREADSHEET_ROWS {
        let mut raw_row = Vec::with_capacity(SPREADSHEET_COLS);
        for col in 0..SPREADSHEET_COLS {
            let text = cells[row][col].text().to_string();
            if text.trim().starts_with('=') {
                formulas[row][col] = Some(text.clone());
                raw_row.push(text);
            } else if formulas[row][col].is_some() && text == shown[row][col] {
                raw_row.push(formulas[row][col].clone().unwrap_or_default());
            } else {
                formulas[row][col] = None;
                raw_row.push(text);
            }
        }
        raw.push(raw_row);
    }
    raw
}

/// Spreadsheet's real content: a fixed 8x15 grid of Entry cells, saved
/// and loaded as CSV (formulas are saved as formulas). Formulas use
/// protea_core::formula - precedence, parentheses, SUM/AVERAGE/MIN/MAX/
/// COUNT over ranges, formulas referencing formulas, cycle detection -
/// and recalculate when a cell loses focus, on Enter, or on Recalculate.
/// A formula cell shows its result; focusing it shows the formula again
/// for editing.
fn build_spreadsheet_page(
    back_label: &str,
    on_back: impl Fn() + 'static,
    show_toast: Rc<dyn Fn(&str)>,
) -> Box {
    let root = Box::new(Orientation::Vertical, 10);
    root.set_margin_top(16);
    root.set_margin_bottom(16);
    root.set_margin_start(16);
    root.set_margin_end(16);

    let title = Label::new(Some("Protea Spreadsheet"));
    title.add_css_class("title-2");
    root.append(&title);

    let scroller = gtk::ScrolledWindow::new();
    scroller.set_vexpand(true);
    let grid = gtk::Grid::new();
    grid.set_row_spacing(2);
    grid.set_column_spacing(2);

    for col in 0..SPREADSHEET_COLS {
        let letter = (b'A' + col as u8) as char;
        let header = Label::new(Some(&letter.to_string()));
        header.add_css_class("dim-label");
        grid.attach(&header, (col + 1) as i32, 0, 1, 1);
    }

    let mut cells: SpreadsheetGrid = Vec::with_capacity(SPREADSHEET_ROWS);
    for row in 0..SPREADSHEET_ROWS {
        let row_header = Label::new(Some(&(row + 1).to_string()));
        row_header.add_css_class("dim-label");
        grid.attach(&row_header, 0, (row + 1) as i32, 1, 1);

        let mut row_cells = Vec::with_capacity(SPREADSHEET_COLS);
        for col in 0..SPREADSHEET_COLS {
            let entry = gtk::Entry::new();
            entry.set_width_chars(8);
            grid.attach(&entry, (col + 1) as i32, (row + 1) as i32, 1, 1);
            row_cells.push(entry);
        }
        cells.push(row_cells);
    }

    scroller.set_child(Some(&grid));
    root.append(&scroller);

    let status = Label::new(Some(SPREADSHEET_TIP));
    status.add_css_class("dim-label");
    status.set_wrap(true);
    root.append(&status);

    let formulas: Rc<RefCell<Vec<Vec<Option<String>>>>> = Rc::new(RefCell::new(vec![
            vec![None; SPREADSHEET_COLS];
            SPREADSHEET_ROWS
        ]));
    let shown: Rc<RefCell<Vec<Vec<String>>>> =
        Rc::new(RefCell::new(vec![
            vec![String::new(); SPREADSHEET_COLS];
            SPREADSHEET_ROWS
        ]));

    let load_path = spreadsheet_path();
    if let Ok(text) = std::fs::read_to_string(&load_path) {
        for (row, line) in text.lines().enumerate().take(SPREADSHEET_ROWS) {
            let fields = csv_parse_line(line);
            for (col, field) in fields.into_iter().enumerate().take(SPREADSHEET_COLS) {
                cells[row][col].set_text(&field);
            }
        }
    }

    let actions = Box::new(Orientation::Horizontal, 8);
    let recalculate = Button::with_label("Recalculate");
    let save = Button::with_label("Save");
    save.add_css_class("suggested-action");
    let back = Button::with_label(back_label);
    actions.append(&recalculate);
    actions.append(&save);
    actions.append(&back);
    root.append(&actions);

    // Which cell is being edited (Entry::has_focus is false while typing,
    // since focus sits on the Entry's internal text widget).
    let editing: Rc<Cell<Option<(usize, usize)>>> = Rc::new(Cell::new(None));
    // Recalculates every formula. `announce` is true only for the
    // Recalculate button - the automatic recalcs on focus-out/Enter
    // stay quiet unless something errors.
    let recalc: Rc<dyn Fn(bool)> = {
        let editing = editing.clone();
        let cells = cells.clone();
        let formulas = formulas.clone();
        let shown = shown.clone();
        let status = status.clone();
        let toast_4 = show_toast.clone();
        Rc::new(move |announce: bool| {
            let raw = spreadsheet_raw(&cells, &formulas, &shown);
            let results = protea_core::formula::evaluate_sheet(&raw);
            let mut errors = 0;
            let mut shown = shown.borrow_mut();
            for row in 0..SPREADSHEET_ROWS {
                for col in 0..SPREADSHEET_COLS {
                    let Some(result) = results[row][col] else {
                        shown[row][col].clear();
                        continue;
                    };
                    let display = match result {
                        Ok(value) => format_number(value),
                        Err(error) => {
                            errors += 1;
                            error.to_string()
                        }
                    };
                    // Leave the formula visible in the cell being edited.
                    if editing.get() != Some((row, col)) {
                        cells[row][col].set_text(&display);
                    }
                    shown[row][col] = display;
                }
            }
            if errors > 0 {
                status.set_text(&format!(
                    "{errors} formula(s) could not be calculated: #ERR syntax, #REF! bad cell, #DIV/0! divide by zero, #VALUE! text in a sum, #CYCLE! circular reference."
                ));
            } else if announce {
                notify(&status, &*toast_4, "Recalculated.", false);
            } else if status.text().contains("could not be calculated") {
                status.set_text(SPREADSHEET_TIP);
            }
        })
    };

    for row in 0..SPREADSHEET_ROWS {
        for col in 0..SPREADSHEET_COLS {
            let entry = cells[row][col].clone();
            let focus = gtk::EventControllerFocus::new();
            {
                // Focusing a formula cell swaps its result back to the
                // formula so it can be edited.
                let entry = entry.clone();
                let formulas = formulas.clone();
                let shown = shown.clone();
                let editing = editing.clone();
                focus.connect_enter(move |_| {
                    editing.set(Some((row, col)));
                    let formula = formulas.borrow()[row][col].clone();
                    if let Some(formula) = formula {
                        if entry.text() == shown.borrow()[row][col] {
                            entry.set_text(&formula);
                        }
                    }
                });
            }
            {
                let recalc = recalc.clone();
                let editing = editing.clone();
                focus.connect_leave(move |_| {
                    editing.set(None);
                    recalc(false);
                });
            }
            entry.add_controller(focus);
            let recalc = recalc.clone();
            entry.connect_activate(move |_| recalc(false));
        }
    }
    recalc(false);

    {
        let recalc = recalc.clone();
        recalculate.connect_clicked(move |_| recalc(true));
    }

    let save_cells = cells.clone();
    let save_formulas = formulas.clone();
    let save_shown = shown.clone();
    let save_status = status.clone();
    let toast_5 = show_toast.clone();
    save.connect_clicked(move |_| {
        // Formulas are saved as formulas, not their last results.
        let raw = spreadsheet_raw(&save_cells, &save_formulas, &save_shown);
        let lines: Vec<String> = raw
            .iter()
            .map(|row| {
                row.iter()
                    .map(|field| csv_escape(field))
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .collect();
        let text = lines.join("\n");
        let save_path = spreadsheet_path();
        if let Some(parent) = save_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::write(&save_path, text) {
            Ok(()) => notify(&save_status, &*toast_5, "Saved.", false),
            Err(error) => save_status.set_text(&format!("Could not save: {error}")),
        }
    });

    back.connect_clicked(move |_| on_back());

    root
}

/// Standalone `protea-desktop --app spreadsheet` debug entry point.
fn open_spreadsheet_window(app: &Application) {
    let window = ApplicationWindow::builder()
        .application(app)
        .title("Protea Spreadsheet")
        .default_width(640)
        .default_height(560)
        .build();

    let window_close = window.clone();
    let page = build_spreadsheet_page("Close", move || window_close.close(), no_toast());
    window.set_child(Some(&page));
    window.present();
}

fn csv_escape(field: &str) -> String {
    if field.contains(',') || field.contains('"') {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

fn csv_parse_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    current.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                }
            } else {
                current.push(ch);
            }
        } else {
            match ch {
                '"' => in_quotes = true,
                ',' => fields.push(std::mem::take(&mut current)),
                _ => current.push(ch),
            }
        }
    }
    fields.push(current);
    fields
}

fn mmino_library_dir() -> std::path::PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        return std::path::PathBuf::from(home).join("Music");
    }
    std::path::PathBuf::from("Music")
}

/// Minimal path-to-URI conversion for playbin's "uri" property: only
/// escapes spaces, the overwhelmingly common special character in real
/// music filenames. Not a full RFC 3986 percent-encoder - filenames with
/// other unusual characters may not load correctly. A disclosed v1
/// simplification, same as Documents/Spreadsheet's scope cuts.
fn path_to_file_uri(path: &std::path::Path) -> String {
    let display = path.to_string_lossy().replace(' ', "%20");
    format!("file://{display}")
}

/// Scans ~/Music (non-recursive) for files with a format mmino::AudioFormat
/// recognises. No real duration/artist metadata is read - Mmino has no
/// tag-reading library, so title falls back to the filename and artist to
/// "Unknown Artist" until real tag reading is built.
fn scan_mmino_library() -> Vec<AudioTrack> {
    let dir = mmino_library_dir();
    let mut tracks = Vec::new();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return tracks;
    };
    for (index, entry) in entries.flatten().enumerate() {
        let path = entry.path();
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        let format = AudioFormat::from_extension(ext);
        if !format.is_supported() {
            continue;
        }
        let title = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Unknown")
            .to_string();
        tracks.push(AudioTrack::new(
            format!("track-{index}"),
            title,
            "Unknown Artist",
            path.to_string_lossy().to_string(),
            format,
            0,
        ));
    }
    tracks.sort_by(|a, b| a.title.cmp(&b.title));
    tracks
}

/// Brings the real GStreamer playbin element into sync with queue's
/// logical state (set beforehand by the caller via queue.play()/.pause()/
/// .stop()/.next()/.previous()/.jump_to()). Only reloads playbin's URI
/// when the current track actually changed, tracked via loaded_path, so
/// pausing and resuming the same track doesn't restart it from zero.
fn sync_player_to_queue(
    player: &Option<gstreamer::Element>,
    queue: &PlaybackQueue,
    loaded_path: &Rc<RefCell<Option<String>>>,
) {
    let Some(player) = player else { return };
    match (queue.current_track(), queue.state()) {
        (Some(track), PlaybackState::Playing) => {
            let mut loaded = loaded_path.borrow_mut();
            if loaded.as_deref() != Some(track.file_path.as_str()) {
                let _ = player.set_state(gstreamer::State::Null);
                let uri = path_to_file_uri(std::path::Path::new(&track.file_path));
                player.set_property("uri", uri.as_str());
                *loaded = Some(track.file_path.clone());
            }
            let _ = player.set_state(gstreamer::State::Playing);
        }
        (Some(_), PlaybackState::Paused) => {
            let _ = player.set_state(gstreamer::State::Paused);
        }
        _ => {
            let _ = player.set_state(gstreamer::State::Null);
            *loaded_path.borrow_mut() = None;
        }
    }
}

fn describe_queue(queue: &PlaybackQueue) -> String {
    match queue.current_track() {
        Some(track) => format!(
            "{} — {} [{}]",
            track.title,
            track.artist,
            match queue.state() {
                PlaybackState::Playing => "Playing",
                PlaybackState::Paused => "Paused",
                PlaybackState::Stopped => "Stopped",
            }
        ),
        None => "Nothing selected.".to_string(),
    }
}

/// Mmino's real content: lists audio files found in ~/Music and plays
/// the selected one via a GStreamer `playbin` element - the standard,
/// simplest GStreamer element for "give it a URI, it picks the right
/// decoder and audio sink automatically," deliberately not a
/// hand-built pipeline. protea_core::mmino's PlaybackQueue already has
/// the full play/pause/next/previous/repeat state machine (tested in
/// core/protea-core/src/mmino.rs); this only keeps playbin's actual
/// audio output in sync with it via sync_player_to_queue.
///
/// This is the least-verified code in Protea OS: every other app this
/// session reused an already-proven GTK pattern from elsewhere in this
/// file, but gstreamer-rs has no prior usage here to pattern-match
/// against, and the Buildroot/kernel audio stack it depends on
/// (gstreamer1 + ALSA plugin + CONFIG_SND_HDA_INTEL, see build-pc.sh
/// and protea-linux.fragment) has never booted. If Mmino doesn't play
/// audio in December, start here, not in the GTK-level code elsewhere.
fn build_mmino_page(back_label: &str, on_back: impl Fn() + 'static) -> Box {
    let root = Box::new(Orientation::Vertical, 10);
    root.set_margin_top(16);
    root.set_margin_bottom(16);
    root.set_margin_start(16);
    root.set_margin_end(16);

    let title = Label::new(Some("Mmino"));
    title.add_css_class("title-2");
    root.append(&title);

    let player: Option<gstreamer::Element> =
        gstreamer::ElementFactory::make("playbin").build().ok();
    let loaded_path: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));

    let tracks = scan_mmino_library();
    let queue: Rc<RefCell<PlaybackQueue>> = Rc::new(RefCell::new(PlaybackQueue::new()));
    if !tracks.is_empty() {
        let mut q = queue.borrow_mut();
        q.load_tracks(tracks, Some(0));
        q.stop();
    }

    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::Single);
    {
        let q = queue.borrow();
        if q.is_empty() {
            list.append(&Label::new(Some(&format!(
                "No supported audio files found in {}.",
                mmino_library_dir().display()
            ))));
        } else {
            for track in q.tracks() {
                let row_label = Label::new(Some(&format!("{} — {}", track.title, track.artist)));
                row_label.set_halign(gtk::Align::Start);
                let row = gtk::ListBoxRow::new();
                row.set_child(Some(&row_label));
                list.append(&row);
            }
        }
    }

    let scroller = gtk::ScrolledWindow::new();
    scroller.set_vexpand(true);
    scroller.set_child(Some(&list));
    root.append(&scroller);

    let now_playing = Label::new(Some(&describe_queue(&queue.borrow())));
    now_playing.set_wrap(true);
    root.append(&now_playing);

    let position_label = Label::new(Some("0:00 / 0:00"));
    position_label.add_css_class("dim-label");
    root.append(&position_label);

    let controls = Box::new(Orientation::Horizontal, 8);
    let previous_button = Button::with_label("Previous");
    let play_button = Button::with_label("Play");
    play_button.add_css_class("suggested-action");
    let pause_button = Button::with_label("Pause");
    let stop_button = Button::with_label("Stop");
    let next_button = Button::with_label("Next");
    controls.append(&previous_button);
    controls.append(&play_button);
    controls.append(&pause_button);
    controls.append(&stop_button);
    controls.append(&next_button);
    root.append(&controls);

    let status = Label::new(Some(if player.is_some() {
        "Double-click a track to play it, or use the transport buttons."
    } else {
        "Mmino could not start its audio engine (GStreamer playbin unavailable) - the track list still works, but nothing will play."
    }));
    status.add_css_class("dim-label");
    status.set_wrap(true);
    root.append(&status);

    let actions = Box::new(Orientation::Horizontal, 8);
    let back = Button::with_label(back_label);
    actions.append(&back);
    root.append(&actions);

    {
        let player = player.clone();
        let queue = queue.clone();
        let loaded_path = loaded_path.clone();
        list.connect_row_activated(move |_, row| {
            let mut q = queue.borrow_mut();
            q.jump_to(row.index() as usize);
            sync_player_to_queue(&player, &q, &loaded_path);
        });
    }

    for (button, action) in [
        (&previous_button, 0u8),
        (&play_button, 1u8),
        (&pause_button, 2u8),
        (&stop_button, 3u8),
        (&next_button, 4u8),
    ] {
        let player = player.clone();
        let queue = queue.clone();
        let loaded_path = loaded_path.clone();
        let now_playing = now_playing.clone();
        button.connect_clicked(move |_| {
            let mut q = queue.borrow_mut();
            match action {
                0 => {
                    q.previous();
                }
                1 => {
                    if q.state() == PlaybackState::Paused {
                        let _ = q.resume();
                    } else {
                        let _ = q.play();
                    }
                }
                2 => {
                    let _ = q.pause();
                }
                3 => {
                    q.stop();
                }
                _ => {
                    q.next();
                }
            }
            sync_player_to_queue(&player, &q, &loaded_path);
            now_playing.set_text(&describe_queue(&q));
        });
    }

    // Position/duration display, and end-of-track auto-advance - polled
    // rather than driven by the GStreamer bus, to avoid needing bus
    // message matching on top of everything else in this file that is
    // already new, unverified GStreamer surface.
    {
        let player = player.clone();
        let queue = queue.clone();
        let loaded_path = loaded_path.clone();
        let now_playing = now_playing.clone();
        let position_label = position_label.clone();
        glib::timeout_add_local(std::time::Duration::from_millis(500), move || {
            let Some(player) = player.as_ref() else {
                return glib::ControlFlow::Continue;
            };
            let mut q = queue.borrow_mut();
            if q.state() != PlaybackState::Playing {
                return glib::ControlFlow::Continue;
            }

            let position = player
                .query_position::<gstreamer::ClockTime>()
                .map(|t| t.seconds())
                .unwrap_or(0);
            let duration = player
                .query_duration::<gstreamer::ClockTime>()
                .map(|t| t.seconds());

            if let Some(duration) = duration {
                position_label.set_text(&format!(
                    "{}:{:02} / {}:{:02}",
                    position / 60,
                    position % 60,
                    duration / 60,
                    duration % 60
                ));
                if duration > 0 && position >= duration {
                    q.next();
                    sync_player_to_queue(&Some(player.clone()), &q, &loaded_path);
                    now_playing.set_text(&describe_queue(&q));
                }
            } else {
                position_label.set_text(&format!("{}:{:02} / --:--", position / 60, position % 60));
            }

            glib::ControlFlow::Continue
        });
    }

    back.connect_clicked(move |_| on_back());

    root
}

/// Standalone `protea-desktop --app mmino` debug entry point.
fn open_mmino_window(app: &Application) {
    let window = ApplicationWindow::builder()
        .application(app)
        .title("Mmino")
        .default_width(420)
        .default_height(560)
        .build();

    let window_close = window.clone();
    let page = build_mmino_page("Close", move || window_close.close());
    window.set_child(Some(&page));
    window.present();
}

fn files_home_dir() -> std::path::PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        return std::path::PathBuf::from(home);
    }
    std::path::PathBuf::from("/")
}

/// Lists one directory's immediate entries (not recursive), folders
/// first then files, both alphabetical case-insensitively. Silently
/// skips entries read_dir can't stat (permission issues, races) rather
/// than failing the whole listing.
fn list_directory(dir: &std::path::Path) -> Vec<(String, bool)> {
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
fn build_files_page(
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
    search.set_placeholder_text(Some("Filter this folder"));
    root.append(&search);

    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::Single);
    let scroller = gtk::ScrolledWindow::new();
    scroller.set_vexpand(true);
    scroller.set_child(Some(&list));
    root.append(&scroller);

    let preview = gtk::TextView::new();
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
    rename_entry.set_placeholder_text(Some("New name"));
    rename_entry.set_hexpand(true);
    let rename_button = Button::with_label("Rename");
    let delete_button = Button::with_label("Delete");
    rename_row.append(&rename_entry);
    rename_row.append(&rename_button);
    rename_row.append(&delete_button);
    root.append(&rename_row);

    let move_row = Box::new(Orientation::Horizontal, 8);
    let destination_entry = gtk::Entry::new();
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
                .text(format!("Delete \"{name}\"?"))
                .secondary_text("This cannot be undone.")
                .buttons(gtk::ButtonsType::Cancel)
                .build();
            dialog.add_button("Delete", gtk::ResponseType::Accept);

            let refresh = refresh.clone();
            let status = status.clone();
            dialog.connect_response(move |dialog, response| {
                dialog.close();
                if response != gtk::ResponseType::Accept {
                    return;
                }
                let result = if target.is_dir() {
                    std::fs::remove_dir_all(&target)
                } else {
                    std::fs::remove_file(&target)
                };
                match result {
                    Ok(()) => refresh(),
                    Err(error) => status.set_text(&format!("Could not delete: {error}")),
                }
            });
            dialog.present();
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
fn open_files_window(app: &Application) {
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

fn calendar_events_path() -> std::path::PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        return std::path::PathBuf::from(home).join(".local/share/protea/calendar.txt");
    }
    std::path::PathBuf::from(".protea/calendar.txt")
}

fn load_calendar_events() -> BTreeMap<String, Vec<String>> {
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

fn save_calendar_events(events: &BTreeMap<String, Vec<String>>) -> std::io::Result<()> {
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

fn parse_date_key(key: &str) -> Option<(i32, i32, i32)> {
    let mut parts = key.split('-');
    let year: i32 = parts.next()?.parse().ok()?;
    let month: i32 = parts.next()?.parse().ok()?;
    let day: i32 = parts.next()?.parse().ok()?;
    Some((year, month, day))
}

/// South African public holiday for a parsed date key, from
/// protea_core::holidays (fixed dates, Good Friday, Family Day, and the
/// Sunday-to-Monday rule - unit-tested in the core crate).
fn sa_public_holiday_for(year: i32, month: i32, day: i32) -> Option<String> {
    if !(1..=12).contains(&month) || day < 1 {
        return None;
    }
    protea_core::holidays::sa_public_holiday(year, month as u32, day as u32)
}

/// Calendar reminders: once per day (shortly after the shell starts,
/// then whenever the date rolls over) files today's public holiday and
/// events in the notification centre and shows a summary toast. Events
/// are date-only (no times), so "today" is the only reminder granularity.
fn start_calendar_reminders(center: Rc<NotificationCenter>, display_toast: DisplayToast) {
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

fn check_calendar_reminders(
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
fn mark_holidays(calendar: &gtk::Calendar) {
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
fn build_calendar_page(back_label: &str, on_back: impl Fn() + 'static) -> Box {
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
fn open_calendar_window(app: &Application) {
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

fn detect_kernel_version() -> String {
    std::process::Command::new("uname")
        .arg("-r")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|text| text.trim().to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

fn detect_uptime() -> String {
    std::fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|text| text.split_whitespace().next().map(str::to_string))
        .and_then(|text| text.parse::<f64>().ok())
        .map(|secs| {
            let total = secs as u64;
            format!("{}h {}m", total / 3600, (total % 3600) / 60)
        })
        .unwrap_or_else(|| "unknown".to_string())
}

/// Dev Tools' real content: device/OS diagnostics plus a one-shot shell
/// command runner (type a command, see its combined stdout/stderr) -
/// not an interactive terminal emulator. VTE (the library real
/// terminal widgets use) is not in this image, and adding it is
/// exactly the kind of new OS-level package decision that deserves its
/// own careful pass, not a few lines added here. Running arbitrary
/// shell commands typed by the device's own owner, with no remote
/// input involved, is the same trust model as any terminal app - this
/// is not treated as a sandboxing problem for that reason.
fn build_devtools_page(
    back_label: &str,
    on_back: impl Fn() + 'static,
    launch: ExternalLauncher,
) -> Box {
    let root = Box::new(Orientation::Vertical, 10);
    root.set_margin_top(16);
    root.set_margin_bottom(16);
    root.set_margin_start(16);
    root.set_margin_end(16);

    let title = Label::new(Some("Dev Tools"));
    title.add_css_class("title-2");
    root.append(&title);

    let store = StateStore::new(state_path());
    let state = load_or_initialize(&store);

    let diagnostics = Label::new(Some(&format!(
        "Device: {:?}  •  Tier: {:?}  •  RAM: {} MB  •  Storage: {} MB  •  GPU: {}  •  Battery: {}\nKernel: {}  •  Uptime: {}\n{}",
        state.device.class, state.device.tier, state.device.memory_mb, state.device.storage_mb,
        if state.device.has_gpu { "yes" } else { "no" },
        if state.device.has_battery { "yes" } else { "no" },
        detect_kernel_version(), detect_uptime(),
        detect_network_status()
    )));
    diagnostics.set_halign(gtk::Align::Start);
    diagnostics.set_wrap(true);
    root.append(&diagnostics);

    root.append(&Separator::new(Orientation::Horizontal));

    let command_row = Box::new(Orientation::Horizontal, 8);
    let command_entry = gtk::Entry::new();
    command_entry.set_placeholder_text(Some("Shell command, e.g. ls -la ~"));
    command_entry.set_hexpand(true);
    let run_button = Button::with_label("Run");
    run_button.add_css_class("suggested-action");
    let restart_button = Button::with_label("Restart Shell");
    command_row.append(&command_entry);
    command_row.append(&run_button);
    command_row.append(&restart_button);
    // A real terminal (foot) in its own window, for full-screen programs
    // and anything needing a TTY - the session above is not a terminal.
    let terminal_button = Button::with_label("Open Terminal");
    command_row.append(&terminal_button);
    root.append(&command_row);

    let notify_test = Button::with_label("Send test notification over D-Bus");
    notify_test.set_halign(gtk::Align::Start);
    root.append(&notify_test);

    let output_view = gtk::TextView::new();
    output_view.set_editable(false);
    output_view.set_wrap_mode(gtk::WrapMode::WordChar);
    output_view.set_monospace(true);
    let output_scroller = gtk::ScrolledWindow::new();
    output_scroller.set_vexpand(true);
    output_scroller.set_child(Some(&output_view));
    root.append(&output_scroller);

    let status = Label::new(Some(
        "A persistent shell session as the Protea user (cd and variables carry over) - not a sandbox. Press Enter to run.",
    ));
    status.add_css_class("dim-label");
    status.set_wrap(true);
    root.append(&status);

    let back = Button::with_label(back_label);
    root.append(&back);

    // A persistent `sh` session rather than one process per command:
    // `cd`, exported variables and shell functions carry over between
    // commands, and output streams in from reader threads instead of
    // blocking the UI until the command finishes. Not a terminal
    // emulator - no PTY, so full-screen programs (vi, top) won't work;
    // VTE, the usual terminal widget, needs X11 + GTK3 at the pinned
    // Buildroot tag, which this Wayland/GTK4-only image doesn't have.
    let session: Rc<RefCell<Option<ShellSession>>> = Rc::new(RefCell::new(None));

    let append_output = {
        let output_view = output_view.clone();
        move |text: &str| {
            let buffer = output_view.buffer();
            let mut end = buffer.end_iter();
            buffer.insert(&mut end, text);
            // Keep the buffer bounded on long-running output.
            const MAX_CHARS: i32 = 200_000;
            let length = buffer.char_count();
            if length > MAX_CHARS {
                let mut start = buffer.start_iter();
                let mut cut = buffer.iter_at_offset(length - MAX_CHARS);
                buffer.delete(&mut start, &mut cut);
            }
            let mut end = buffer.end_iter();
            output_view.scroll_to_iter(&mut end, 0.0, false, 0.0, 1.0);
        }
    };

    {
        let session = session.clone();
        let append_output = append_output.clone();
        glib::timeout_add_local(std::time::Duration::from_millis(60), move || {
            let mut guard = session.borrow_mut();
            if let Some(active) = guard.as_mut() {
                let mut chunk = String::new();
                while let Ok(line) = active.output.try_recv() {
                    chunk.push_str(&line);
                    chunk.push('\n');
                }
                if !chunk.is_empty() {
                    append_output(&chunk);
                }
                if let Ok(Some(exit)) = active.child.try_wait() {
                    append_output(&format!(
                        "[shell exited: {exit} - the next command starts a new one]\n"
                    ));
                    *guard = None;
                }
            }
            glib::ControlFlow::Continue
        });
    }

    let run_command: Rc<dyn Fn()> = {
        let command_entry = command_entry.clone();
        let status = status.clone();
        let session = session.clone();
        let append_output = append_output.clone();
        Rc::new(move || {
            let command_text = command_entry.text().trim().to_string();
            if command_text.is_empty() {
                status.set_text("Enter a command first.");
                return;
            }
            let mut guard = session.borrow_mut();
            if guard.is_none() {
                match ShellSession::start() {
                    Ok(started) => *guard = Some(started),
                    Err(error) => {
                        status.set_text(&format!("Could not start a shell: {error}"));
                        return;
                    }
                }
            }
            let Some(active) = guard.as_mut() else {
                return;
            };
            append_output(&format!("$ {command_text}\n"));
            if let Err(error) = active.send(&command_text) {
                status.set_text(&format!("Could not send the command: {error}"));
                *guard = None;
                return;
            }
            command_entry.set_text("");
        })
    };
    {
        let run_command = run_command.clone();
        run_button.connect_clicked(move |_| run_command());
    }
    {
        let run_command = run_command.clone();
        command_entry.connect_activate(move |_| run_command());
    }
    {
        let session = session.clone();
        let output_view = output_view.clone();
        restart_button.connect_clicked(move |_| {
            if let Some(mut active) = session.borrow_mut().take() {
                let _ = active.child.kill();
                let _ = active.child.wait();
            }
            output_view.buffer().set_text("[shell restarted]\n");
        });
    }
    {
        let status = status.clone();
        terminal_button.connect_clicked(move |_| {
            if !program_in_path("foot") {
                status.set_text("The terminal app (foot) is not installed in this build.");
                return;
            }
            match launch("Terminal", terminal_command(&[])) {
                Ok(_) => status
                    .set_text("Terminal opened in its own window (Super+Tab switches windows)."),
                Err(error) => status.set_text(&format!("Could not open the terminal: {error}")),
            }
        });
    }

    {
        // Goes out over the real session bus and back into the shell's
        // own notification server - the same path any other app's
        // notification takes, so this proves the daemon end to end.
        // Must stay async: the server runs on this same main loop, so a
        // blocking call here would deadlock waiting for itself.
        let status = status.clone();
        notify_test.connect_clicked(move |_| {
            use gtk::gio;
            let connection = match gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
            {
                Ok(connection) => connection,
                Err(error) => {
                    status.set_text(&format!("No session D-Bus: {error}"));
                    return;
                }
            };
            let hints: HashMap<String, glib::Variant> = HashMap::new();
            let params = (
                "Dev Tools".to_string(),
                0u32,
                String::new(),
                "Test notification".to_string(),
                "Delivered over the session D-Bus to org.freedesktop.Notifications.".to_string(),
                Vec::<String>::new(),
                hints,
                -1i32,
            )
                .to_variant();
            let status = status.clone();
            connection.call(
                Some(NOTIFICATIONS_BUS_NAME),
                NOTIFICATIONS_OBJECT_PATH,
                NOTIFICATIONS_INTERFACE,
                "Notify",
                Some(&params),
                glib::VariantTy::new("(u)").ok(),
                gio::DBusCallFlags::NONE,
                5000,
                gio::Cancellable::NONE,
                move |result| match result {
                    Ok(reply) => status.set_text(&format!(
                        "Notification server accepted it (id {}). Check Alerts on the taskbar.",
                        reply.child_value(0).get::<u32>().unwrap_or(0)
                    )),
                    Err(error) => status.set_text(&format!("D-Bus call failed: {error}")),
                },
            );
        });
    }

    back.connect_clicked(move |_| on_back());

    root
}

/// A long-lived `sh` child for Dev Tools. stdout and stderr are read on
/// two background threads and forwarded line by line over a channel,
/// which the UI drains on a timer - the GTK main loop never blocks on
/// the child.
struct ShellSession {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    output: std::sync::mpsc::Receiver<String>,
}

impl ShellSession {
    fn start() -> std::io::Result<Self> {
        use std::process::{Command, Stdio};
        let mut child = Command::new("sh")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| std::io::Error::other("no stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| std::io::Error::other("no stdout"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| std::io::Error::other("no stderr"))?;
        let (sender, output) = std::sync::mpsc::channel();
        let stderr_sender = sender.clone();
        std::thread::spawn(move || {
            use std::io::BufRead;
            for line in std::io::BufReader::new(stdout)
                .lines()
                .map_while(Result::ok)
            {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        std::thread::spawn(move || {
            use std::io::BufRead;
            for line in std::io::BufReader::new(stderr)
                .lines()
                .map_while(Result::ok)
            {
                if stderr_sender.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(ShellSession {
            child,
            stdin,
            output,
        })
    }

    fn send(&mut self, command: &str) -> std::io::Result<()> {
        use std::io::Write;
        writeln!(self.stdin, "{command}")?;
        self.stdin.flush()
    }
}

impl Drop for ShellSession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Standalone `protea-desktop --app devtools` debug entry point.
fn open_devtools_window(app: &Application) {
    let window = ApplicationWindow::builder()
        .application(app)
        .title("Dev Tools")
        .default_width(560)
        .default_height(560)
        .build();

    let window_close = window.clone();
    let page = build_devtools_page("Close", move || window_close.close(), untracked_launcher());
    window.set_child(Some(&page));
    window.present();
}

fn photos_dir() -> std::path::PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        return std::path::PathBuf::from(home).join("Pictures");
    }
    std::path::PathBuf::from("Pictures")
}

fn scan_photos() -> Vec<std::path::PathBuf> {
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

fn display_pixbuf(picture: &gtk::Picture, pixbuf: &gtk::gdk_pixbuf::Pixbuf) {
    let texture = gtk::gdk::Texture::for_pixbuf(pixbuf);
    picture.set_paintable(Some(&texture));
}

/// Where the image is drawn inside a gtk::Picture of the given size:
/// (x offset, y offset, scale). Picture's default content-fit is
/// "contain" - scaled to fit, aspect kept, centred - so selection
/// coordinates on the widget map back to image pixels through this.
fn picture_image_placement(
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
fn build_photos_page(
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
    let selection: Rc<Cell<Option<(f64, f64, f64, f64)>>> = Rc::new(Cell::new(None));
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
fn save_edited_copy(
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
fn open_photos_window(app: &Application) {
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

fn pdf_documents_dir() -> std::path::PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        return std::path::PathBuf::from(home).join("Documents");
    }
    std::path::PathBuf::from("Documents")
}

fn scan_pdfs() -> Vec<std::path::PathBuf> {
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

fn pdf_preview_path() -> std::path::PathBuf {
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
fn render_pdf_page(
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
fn pdf_page_count(pdf: &std::path::Path) -> Option<u32> {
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
fn pdf_page_texts(pdf: &std::path::Path) -> Result<Vec<String>, String> {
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
fn find_in_pages(pages: &[String], needle: &str, from_page: u32) -> Option<u32> {
    let count = pages.len() as u32;
    (1..=count)
        .map(|step| (from_page + step - 1) % count + 1)
        .find(|page| pages[(*page - 1) as usize].contains(needle))
}

const PDF_DEFAULT_DPI: u32 = 100;

/// PDF Viewer's real content: lists ~/Documents/*.pdf and renders the
/// current page as a PNG via pdftoppm - not poppler-glib bound into
/// Rust, a far less-proven dependency than gstreamer-rs already is
/// here. Page X of N (pdfinfo), go-to-page, zoom (re-renders at a
/// different DPI inside a scrolled view), and Find (pdftotext, case-
/// insensitive, jumps to the next page containing the text). One page
/// at a time - no continuous scroll or text selection.
fn build_pdf_viewer_page(back_label: &str, on_back: impl Fn() + 'static) -> Box {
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
fn open_pdf_viewer_window(app: &Application) {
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

fn calculator_handle_input(state: &CalculatorState, display: &Label, input: &str) {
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

fn apply_pending(s: &mut (f64, Option<char>, String), entry: f64) {
    match s.1 {
        Some('+') => s.0 += entry,
        Some('-') => s.0 -= entry,
        Some('*') => s.0 *= entry,
        Some('/') => {
            if entry != 0.0 {
                s.0 /= entry;
            }
        }
        None => s.0 = entry,
        _ => {}
    }
}

fn format_number(n: f64) -> String {
    if (n - n.trunc()).abs() < f64::EPSILON {
        format!("{}", n as i64)
    } else {
        format!("{:.4}", n)
    }
}

fn request_power_action(action: &str) {
    let command = if action == "reboot" {
        "reboot"
    } else {
        "poweroff"
    }
    .to_string();
    let action_name = if action == "reboot" {
        "restart"
    } else {
        "shut down"
    }
    .to_string();

    let dialog = gtk::MessageDialog::builder()
        .text(format!("Confirm {action_name}?"))
        .secondary_text("Any unsaved application data may be lost.")
        .buttons(gtk::ButtonsType::Cancel)
        .build();
    dialog.add_button(&action_name, gtk::ResponseType::Accept);

    dialog.connect_response(move |dialog, response| {
        dialog.close();
        if response != gtk::ResponseType::Accept {
            return;
        }

        let status = std::process::Command::new("loginctl")
            .arg(&command)
            .status();

        if !matches!(status, Ok(status) if status.success()) {
            match std::process::Command::new(&command).status() {
                Ok(status) if status.success() => {}
                Ok(status) => eprintln!("Protea: {} exited with {}", command, status),
                Err(error) => eprintln!("Protea: could not execute {}: {}", command, error),
            }
        }
    });

    dialog.present();
}

/// Derives the power-profile string from protea_core's own ModePolicy
/// instead of a second, separate mode->profile mapping that used to
/// live only here - same four results as before (Desktop=balanced,
/// Office=power-saver, Gaming/Dev=performance), but now genuinely read
/// from the policy struct rather than coincidentally agreeing with it.
fn apply_mode_policy(mode: ProteaMode) {
    let policy = ModePolicy::for_mode(mode);
    let profile = if policy.prefer_performance {
        "performance"
    } else if policy.prefer_battery {
        "power-saver"
    } else {
        "balanced"
    };

    let result = std::process::Command::new("powerprofilesctl")
        .args(["set", profile])
        .status();

    if result.is_err() {
        eprintln!("Protea: powerprofilesctl unavailable; keeping existing system power profile");
    }
}
