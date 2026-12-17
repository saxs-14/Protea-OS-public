//! Mode switching in the shell: the four mode buttons on the desktop page,
//! the mode chip in the taskbar and its switcher (Super+M) with a preview
//! of what each mode changes and an Undo.
//!
//! On the PC image every switch goes through the root mode service
//! (`protea-moded`), which applies the system settings and rolls back if
//! anything fails; the shell then shows the result. Without the service
//! (development builds) only the power profile is asked of the broker.

use super::*;
use protea_core::modes::{ModeProfile, Motion, OVERRIDE_DIR, SHIPPED_DIR};
use std::path::Path;

fn mode_socket() -> &'static Path {
    Path::new(protea_moded::SOCKET_PATH)
}

/// The profile of `mode` as the mode service would apply it.
pub(crate) fn mode_profile(mode: ProteaMode) -> ModeProfile {
    ModeProfile::load(mode, Path::new(SHIPPED_DIR), Path::new(OVERRIDE_DIR)).0
}

/// Asks the system to switch. Blocking: call it off the main thread.
fn request_system_mode(mode: ProteaMode) -> Result<(), String> {
    if mode_socket().exists() {
        let request = protea_moded::Request::Set {
            mode,
            inject_failure: false,
        };
        protea_moded::send(mode_socket(), request).map(|_| ())
    } else {
        apply_mode_policy(mode);
        Ok(())
    }
}

/// Turns a reply from the mode service into a sentence.
fn failure_message(mode: ProteaMode, error: &str) -> String {
    let reason = error
        .strip_prefix("rolled-back ")
        .or_else(|| error.strip_prefix("rollback-failed "))
        .unwrap_or(error);
    trf(
        "Could not switch to {} mode ({}). Nothing was changed.",
        &[&tr(mode.label()), reason],
    )
}

thread_local! {
    static MODE_STYLE: gtk::CssProvider = {
        let provider = gtk::CssProvider::new();
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
            );
        }
        provider
    };
}

/// Applies the parts of a mode the shell itself owns: the accent shown on
/// the mode chip and whether animations run.
pub(crate) fn apply_shell_side(mode: ProteaMode) {
    let profile = mode_profile(mode);
    MODE_STYLE.with(|provider| {
        provider.load_from_data(&format!(
            ".protea-mode-chip {{ border-bottom: 3px solid {accent}; }}\n\
             .protea-mode-current {{ border-left: 4px solid {accent}; }}",
            accent = profile.accent
        ));
    });
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_enable_animations(profile.motion == Motion::Standard);
    }
}

type SwitchedCallback = std::boxed::Box<dyn Fn(ProteaMode)>;

/// The mode buttons and what the shell knows about the current mode.
pub(crate) struct ModeControls {
    buttons: Vec<(ProteaMode, ToggleButton)>,
    current: Cell<ProteaMode>,
    previous: Cell<Option<ProteaMode>>,
    /// Set while a failed switch puts the old button back, so that does
    /// not count as a new switch.
    reverting: Cell<bool>,
    /// Called after every committed switch, with the new mode.
    on_switched: RefCell<Vec<SwitchedCallback>>,
}

impl ModeControls {
    /// Builds one grouped ToggleButton per mode; `initial` is pressed.
    pub(crate) fn new(initial: ProteaMode) -> Rc<Self> {
        let buttons: Vec<(ProteaMode, ToggleButton)> = ProteaMode::ALL
            .into_iter()
            .map(|mode| {
                let button = ToggleButton::with_label(&tr(mode.label()));
                button.set_active(mode == initial);
                button.set_tooltip_text(Some(&mode_profile(mode).summary().join(" · ")));
                (mode, button)
            })
            .collect();
        for (_, button) in &buttons[1..] {
            button.set_group(Some(&buttons[0].1));
        }
        apply_shell_side(initial);
        Rc::new(Self {
            buttons,
            current: Cell::new(initial),
            previous: Cell::new(None),
            reverting: Cell::new(false),
            on_switched: RefCell::new(Vec::new()),
        })
    }

    pub(crate) fn buttons(&self) -> impl Iterator<Item = &ToggleButton> {
        self.buttons.iter().map(|(_, button)| button)
    }

    fn button(&self, mode: ProteaMode) -> &ToggleButton {
        &self
            .buttons
            .iter()
            .find(|(m, _)| *m == mode)
            .expect("one button per mode")
            .1
    }

    pub(crate) fn current(&self) -> ProteaMode {
        self.current.get()
    }

    pub(crate) fn previous(&self) -> Option<ProteaMode> {
        self.previous.get()
    }

    /// Starts a switch, as if the mode's button had been pressed.
    pub(crate) fn select(&self, mode: ProteaMode) {
        self.button(mode).set_active(true);
    }

    pub(crate) fn connect_switched(&self, callback: impl Fn(ProteaMode) + 'static) {
        self.on_switched
            .borrow_mut()
            .push(std::boxed::Box::new(callback));
    }

    /// Wires every button: pressing one asks the system to switch, then
    /// commits in the shell or, on failure, puts the old button back.
    pub(crate) fn wire(self: &Rc<Self>, show_toast: Rc<dyn Fn(&str)>) {
        for (mode, button) in &self.buttons {
            let mode = *mode;
            // A strong reference: the buttons keep the controls alive for as
            // long as the desktop page exists, which is the whole session.
            let controls = Rc::clone(self);
            let show_toast = show_toast.clone();
            button.connect_toggled(move |button| {
                let controls = controls.clone();
                if !button.is_active() || controls.reverting.get() || controls.current() == mode {
                    return;
                }
                for other in controls.buttons() {
                    other.set_sensitive(false);
                }
                let show_toast = show_toast.clone();
                run_in_background(
                    move || request_system_mode(mode),
                    move |result| {
                        for other in controls.buttons() {
                            other.set_sensitive(true);
                        }
                        match result {
                            Ok(()) => controls.commit(mode, &*show_toast),
                            Err(error) => {
                                show_toast(&failure_message(mode, &error));
                                controls.reverting.set(true);
                                controls.select(controls.current());
                                controls.reverting.set(false);
                            }
                        }
                    },
                );
            });
        }
    }

    fn commit(&self, mode: ProteaMode, show_toast: &dyn Fn(&str)) {
        self.previous.set(Some(self.current()));
        self.current.set(mode);
        let store = StateStore::new(state_path());
        let mut state = load_or_initialize(&store);
        state.set_mode(mode);
        let _ = store.save(&state);
        apply_shell_side(mode);
        for callback in self.on_switched.borrow().iter() {
            callback(mode);
        }
        // The policy check uses the new mode, so switching into Gaming or
        // Dev does not announce itself.
        toast_if_allowed(
            show_toast,
            &trf("Switched to {} mode", &[&tr(mode.label())]),
        );
    }
}

/// The taskbar's mode chip: shows the current mode and opens the switcher.
pub(crate) struct ModeChip {
    pub(crate) button: Button,
    pub(crate) popover: gtk::Popover,
}

impl ModeChip {
    pub(crate) fn new(controls: &Rc<ModeControls>) -> Rc<Self> {
        let label = Label::new(Some(&tr(controls.current().label())));
        let button = Button::new();
        button.set_child(Some(&label));
        button.add_css_class("protea-mode-chip");
        set_accessible_label(&button, &tr("Mode: open the mode switcher (Super+M)"));
        button.set_tooltip_text(Some(&tr("Switch mode (Super+M)")));

        let popover = gtk::Popover::new();
        popover.set_parent(&button);
        popover.set_has_arrow(false);
        let content = Box::new(Orientation::Vertical, 8);
        content.set_margin_top(10);
        content.set_margin_bottom(10);
        content.set_margin_start(10);
        content.set_margin_end(10);
        let heading = Label::new(Some(&tr("Switch mode")));
        heading.add_css_class("heading");
        heading.set_halign(gtk::Align::Start);
        content.append(&heading);

        let mut rows = Vec::new();
        for mode in ProteaMode::ALL {
            let row = Button::new();
            let text = Box::new(Orientation::Vertical, 2);
            let name = Label::new(Some(&tr(mode.label())));
            name.set_halign(gtk::Align::Start);
            name.add_css_class("heading");
            // The preview: what this mode will change.
            let preview = Label::new(Some(&mode_profile(mode).summary().join(" · ")));
            preview.set_halign(gtk::Align::Start);
            preview.set_wrap(true);
            preview.add_css_class("dim-label");
            text.append(&name);
            text.append(&preview);
            row.set_child(Some(&text));
            content.append(&row);
            rows.push((mode, row));
        }

        let undo = Button::new();
        undo.set_visible(false);
        content.append(&undo);
        popover.set_child(Some(&content));

        let chip = Rc::new(ModeChip { button, popover });

        let refresh = {
            let undo = undo.clone();
            let rows = rows.clone();
            let controls = Rc::downgrade(controls);
            move || {
                let Some(controls) = controls.upgrade() else {
                    return;
                };
                for (mode, row) in &rows {
                    if *mode == controls.current() {
                        row.add_css_class("protea-mode-current");
                    } else {
                        row.remove_css_class("protea-mode-current");
                    }
                }
                match controls.previous() {
                    Some(previous) => {
                        undo.set_label(&trf("Undo: back to {}", &[&tr(previous.label())]));
                        undo.set_visible(true);
                    }
                    None => undo.set_visible(false),
                }
            }
        };
        refresh();

        {
            let refresh = refresh.clone();
            chip.popover.connect_show(move |_| refresh());
        }
        {
            let label = label.clone();
            controls.connect_switched(move |mode| {
                label.set_text(&tr(mode.label()));
                refresh();
            });
        }
        for (mode, row) in rows {
            let controls = Rc::downgrade(controls);
            let popover = chip.popover.clone();
            row.connect_clicked(move |_| {
                popover.popdown();
                if let Some(controls) = controls.upgrade() {
                    controls.select(mode);
                }
            });
        }
        {
            let controls = Rc::downgrade(controls);
            let popover = chip.popover.clone();
            undo.connect_clicked(move |_| {
                popover.popdown();
                if let Some(controls) = controls.upgrade() {
                    if let Some(previous) = controls.previous() {
                        controls.select(previous);
                    }
                }
            });
        }
        {
            let popover = chip.popover.clone();
            chip.button.connect_clicked(move |_| popover.popup());
        }
        chip
    }
}

/// Test mode only: proves the unprivileged session can reach the mode
/// service and reads the mode it reports. Prints PROTEA_DESKTOP_MODE_OK
/// or PROTEA_DESKTOP_MODE_FAILED.
pub(crate) fn run_mode_self_test() {
    run_in_background(
        || protea_moded::current_mode(mode_socket()),
        |result| match result {
            Ok(mode) => eprintln!("PROTEA_DESKTOP_MODE_OK {}", mode.id()),
            Err(error) => eprintln!("PROTEA_DESKTOP_MODE_FAILED {error}"),
        },
    );
}

/// The mode in force: the mode service's answer on the image, otherwise
/// the one saved in the shell's state file.
pub(crate) fn initial_mode(state: &ProteaState) -> ProteaMode {
    if mode_socket().exists() {
        match protea_moded::current_mode(mode_socket()) {
            Ok(mode) => return mode,
            Err(error) => eprintln!("Protea: mode service: {error}"),
        }
    } else {
        // No mode service: the power profile is ours to set.
        apply_mode_policy(state.mode);
    }
    state.mode
}
