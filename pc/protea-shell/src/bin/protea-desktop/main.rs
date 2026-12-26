use gstreamer::prelude::*;
use gtk::prelude::*;
use gtk::{
    glib, Application, ApplicationWindow, Box, Button, EventControllerMotion, Label, Orientation,
    Revealer, RevealerTransitionType, SearchEntry, Separator, Stack, StackTransitionType,
    ToggleButton,
};
use protea_core::design::GlassLevel;
use protea_core::{
    AudioFormat, AudioTrack, DeviceClass, DeviceProfile, HardwareTier, ModePolicy, Permission,
    PlaybackQueue, PlaybackState, ProteaIdentity, ProteaMode, ProteaState, StateStore,
};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

mod apps;
mod i18n;
mod launcher;
mod lock;
mod modes;
mod notifications;
mod power;
mod state;
mod system;
mod theme;
mod ui;

use apps::*;
use i18n::*;
use launcher::*;
use lock::*;
use modes::*;
use notifications::*;
use power::*;
use state::*;
use system::*;
use theme::*;
use ui::*;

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

/// PIN the QEMU boot test creates and signs in with (test mode only).
const QEMU_TEST_PIN: &str = "246810";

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

        let on_signed_in: Rc<dyn Fn()> = {
            let stack = stack.clone();
            Rc::new(move || {
                stack.set_visible_child_name("shell");
                eprintln!("PROTEA_DESKTOP_SIGNED_IN");
            })
        };
        let lock = build_lock_page(&state, on_signed_in);
        stack.add_named(&lock.page, Some("lock"));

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
            let focus_lock = lock.focus.clone();
            let splash_pulse_timer = std::cell::RefCell::new(Some(splash_pulse_timer));
            glib::timeout_add_local(std::time::Duration::from_millis(2200), move || {
                stack.set_visible_child_name("lock");
                eprintln!("PROTEA_DESKTOP_LOCK_READY");
                focus_lock();
                if let Some(timer) = splash_pulse_timer.borrow_mut().take() {
                    timer.remove();
                }
                glib::ControlFlow::Break
            });
        }

        if std::env::var("PROTEA_QEMU_TEST")
            .map(|value| value == "1")
            .unwrap_or(false)
        {
            eprintln!("PROTEA_DESKTOP_TEST_MODE");
            // After sign-in: check that a wrong PIN is refused and the right
            // one accepted, through the real credential file.
            glib::timeout_add_seconds_local(10, || {
                run_pin_self_test(QEMU_TEST_PIN);
                run_broker_self_test();
                run_mode_self_test();
                run_look_self_test();
                run_trash_self_test();
                run_loadshedding_self_test();
                glib::ControlFlow::Break
            });
            // A few seconds after the scripted sign-in: start the real
            // terminal and browser and report whether they stay up.
            glib::timeout_add_seconds_local(16, || {
                run_external_app_self_test();
                glib::ControlFlow::Break
            });
            // Signs in with a fixed test PIN: creates it on a fresh image,
            // enters it when the image already has one.
            let test_sign_in = lock.test_sign_in.clone();
            glib::timeout_add_seconds_local(3, move || {
                eprintln!("PROTEA_DESKTOP_TEST_SIGN_IN_ACTIVATING");
                test_sign_in(QEMU_TEST_PIN);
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
