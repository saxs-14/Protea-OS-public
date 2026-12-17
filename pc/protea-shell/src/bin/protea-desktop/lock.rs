//! Lock screen: create a PIN on first sign-in, then require it.
//!
//! Hashing (Argon2id, deliberately slow) runs on a background thread so the
//! main loop never stalls; the result is picked up by a short poll on the
//! GTK main loop.

use super::*;
use protea_auth::service::Credentials;
use protea_auth::{AuthError, CredentialKind, Verification};
use std::sync::mpsc::{self, TryRecvError};

pub(crate) fn credential_path() -> std::path::PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        return std::path::PathBuf::from(home).join(".local/share/protea/credential");
    }
    std::path::PathBuf::from(".protea/credential")
}

/// Runs `work` on a background thread and `done` with its result on the
/// GTK main loop.
pub(crate) fn run_in_background<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
    done: impl FnOnce(T) + 'static,
) {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(work());
    });
    let done = RefCell::new(Some(done));
    glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
        match rx.try_recv() {
            Ok(value) => {
                if let Some(done) = done.borrow_mut().take() {
                    done(value);
                }
                glib::ControlFlow::Break
            }
            Err(TryRecvError::Empty) => glib::ControlFlow::Continue,
            Err(TryRecvError::Disconnected) => glib::ControlFlow::Break,
        }
    });
}

fn auth_error_message(error: &AuthError) -> String {
    match error {
        AuthError::Policy(policy) => tr(&policy.message()),
        AuthError::NotSet => tr("No PIN is set yet."),
        AuthError::AlreadySet => tr("A PIN is already set. Sign in with it instead."),
        AuthError::Corrupt(_) => {
            tr("The saved PIN could not be read. An administrator needs to reset it.")
        }
        AuthError::Io(_) | AuthError::Hash(_) => tr("Sign-in is unavailable right now. Try again."),
    }
}

fn password_entry(placeholder: &str, accessible_label: &str) -> gtk::PasswordEntry {
    let entry = gtk::PasswordEntry::new();
    entry.set_show_peek_icon(true);
    entry.set_property("placeholder-text", tr(placeholder));
    entry.set_width_chars(22);
    set_accessible_label(&entry, &tr(accessible_label));
    entry
}

/// The lock page plus the hooks `main` needs.
pub(crate) struct LockPage {
    pub(crate) page: Box,
    /// Moves keyboard focus to the first field; call when the page shows.
    pub(crate) focus: Rc<dyn Fn()>,
    /// Test mode only: types `secret` into the visible form and submits it,
    /// exactly as pressing Enter would.
    pub(crate) test_sign_in: Rc<dyn Fn(&str)>,
}

/// Builds the lock page. `on_signed_in` runs once the credential has been
/// created or verified.
pub(crate) fn build_lock_page(state: &ProteaState, on_signed_in: Rc<dyn Fn()>) -> LockPage {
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
    avatar.update_property(&[gtk::accessible::Property::Label(&format!(
        "{display_name}'s picture"
    ))]);

    let name_label = Label::new(Some(&display_name));
    name_label.add_css_class("protea-lock-name");

    let status = Label::new(None);
    status.add_css_class("dim-label");
    status.set_wrap(true);
    status.set_max_width_chars(40);
    status.set_justify(gtk::Justification::Center);

    let forms = Stack::new();
    forms.set_transition_type(StackTransitionType::Crossfade);

    // --- Create: first sign-in on this PC ---------------------------------
    let create = Box::new(Orientation::Vertical, 10);
    create.set_halign(gtk::Align::Center);
    let create_intro = Label::new(Some(&tr("Create a PIN to protect this PC.")));
    let new_entry = password_entry("New PIN (4-12 digits)", "New PIN");
    let confirm_entry = password_entry("Confirm PIN", "Confirm PIN");
    let use_password = gtk::CheckButton::with_label(&tr("Use a password instead"));
    let create_button = Button::with_label(&tr("Create PIN and sign in"));
    create_button.add_css_class("suggested-action");
    create.append(&create_intro);
    create.append(&new_entry);
    create.append(&confirm_entry);
    create.append(&use_password);
    create.append(&create_button);
    forms.add_named(&create, Some("create"));

    // --- Enter: every sign-in after that -------------------------------------
    let enter = Box::new(Orientation::Vertical, 10);
    enter.set_halign(gtk::Align::Center);
    let secret_entry = password_entry("PIN", "PIN");
    let sign_in_button = Button::with_label(&tr("Sign In"));
    sign_in_button.add_css_class("suggested-action");
    enter.append(&secret_entry);
    enter.append(&sign_in_button);
    forms.add_named(&enter, Some("enter"));

    let path = credential_path();
    let kind = Credentials::detect(path.clone()).kind();
    match &kind {
        Ok(Some(kind)) => {
            let (word, prompt) = match kind {
                CredentialKind::Pin => (tr("PIN"), tr("Enter your PIN to sign in.")),
                CredentialKind::Password => (tr("Password"), tr("Enter your password to sign in.")),
            };
            secret_entry.set_property("placeholder-text", word.as_str());
            set_accessible_label(&secret_entry, &word);
            status.set_text(&prompt);
            forms.set_visible_child_name("enter");
        }
        Ok(None) => forms.set_visible_child_name("create"),
        Err(error) => {
            status.set_text(&auth_error_message(error));
            secret_entry.set_sensitive(false);
            sign_in_button.set_sensitive(false);
            forms.set_visible_child_name("enter");
        }
    }
    if std::env::var("PROTEA_QEMU_TEST").as_deref() == Ok("1") {
        eprintln!(
            "PROTEA_DESKTOP_LOCK_MODE {}",
            forms.visible_child_name().as_deref().unwrap_or("?")
        );
    }

    // Switching between PIN and password only changes wording and rules.
    {
        let new_entry = new_entry.clone();
        let confirm_entry = confirm_entry.clone();
        let create_intro = create_intro.clone();
        let create_button = create_button.clone();
        use_password.connect_toggled(move |check| {
            let (intro, first, second, button) = if check.is_active() {
                (
                    "Create a password to protect this PC.",
                    "New password (8+ characters)",
                    "Confirm password",
                    "Create password and sign in",
                )
            } else {
                (
                    "Create a PIN to protect this PC.",
                    "New PIN (4-12 digits)",
                    "Confirm PIN",
                    "Create PIN and sign in",
                )
            };
            create_intro.set_text(&tr(intro));
            new_entry.set_property("placeholder-text", tr(first));
            confirm_entry.set_property("placeholder-text", tr(second));
            create_button.set_label(&tr(button));
        });
    }

    // Create.
    let submit_create: Rc<dyn Fn()> = {
        let (new_entry, confirm_entry, use_password) = (
            new_entry.clone(),
            confirm_entry.clone(),
            use_password.clone(),
        );
        let (create_button, status, path) = (create_button.clone(), status.clone(), path.clone());
        let on_signed_in = on_signed_in.clone();
        Rc::new(move || {
            let kind = if use_password.is_active() {
                CredentialKind::Password
            } else {
                CredentialKind::Pin
            };
            let first = new_entry.text().to_string();
            if let Err(policy) = protea_auth::validate(kind, &first) {
                status.set_text(&policy.message());
                new_entry.grab_focus();
                return;
            }
            if first != confirm_entry.text().as_str() {
                status.set_text(&tr(match kind {
                    CredentialKind::Pin => "The two PINs do not match.",
                    CredentialKind::Password => "The two passwords do not match.",
                }));
                confirm_entry.set_text("");
                confirm_entry.grab_focus();
                return;
            }
            create_button.set_sensitive(false);
            status.set_text(&tr("Saving..."));
            let path = path.clone();
            let (status, create_button) = (status.clone(), create_button.clone());
            let (new_entry, confirm_entry) = (new_entry.clone(), confirm_entry.clone());
            let on_signed_in = on_signed_in.clone();
            run_in_background(
                move || Credentials::detect(path).set(kind, &first),
                move |result| {
                    create_button.set_sensitive(true);
                    new_entry.set_text("");
                    confirm_entry.set_text("");
                    match result {
                        Ok(()) => {
                            eprintln!("PROTEA_DESKTOP_PIN_CREATED");
                            status.set_text("");
                            on_signed_in();
                        }
                        Err(error) => status.set_text(&auth_error_message(&error)),
                    }
                },
            );
        })
    };
    {
        let submit = submit_create.clone();
        create_button.connect_clicked(move |_| submit());
    }
    {
        let confirm_entry = confirm_entry.clone();
        new_entry.connect_activate(move |_| {
            confirm_entry.grab_focus();
        });
    }
    {
        let submit = submit_create.clone();
        confirm_entry.connect_activate(move |_| submit());
    }

    // Enter.
    let submit_enter: Rc<dyn Fn()> = {
        let (secret_entry, sign_in_button) = (secret_entry.clone(), sign_in_button.clone());
        let (status, path) = (status.clone(), path.clone());
        let on_signed_in = on_signed_in.clone();
        Rc::new(move || {
            let attempt = secret_entry.text().to_string();
            if attempt.is_empty() {
                return;
            }
            secret_entry.set_sensitive(false);
            sign_in_button.set_sensitive(false);
            status.set_text(&tr("Checking..."));
            let path = path.clone();
            let (secret_entry, sign_in_button) = (secret_entry.clone(), sign_in_button.clone());
            let status = status.clone();
            let on_signed_in = on_signed_in.clone();
            run_in_background(
                move || Credentials::detect(path).verify(&attempt, protea_auth::unix_now()),
                move |result| {
                    secret_entry.set_text("");
                    match result {
                        Ok(Verification::Accepted) => {
                            status.set_text("");
                            secret_entry.set_sensitive(true);
                            sign_in_button.set_sensitive(true);
                            on_signed_in();
                        }
                        Ok(Verification::Rejected { attempts_left }) => {
                            status.set_text(&match attempts_left {
                                0 => tr("Wrong. The next wrong attempt locks sign-in for a while."),
                                1 => tr("Wrong. 1 attempt left before sign-in locks."),
                                n => trf(
                                    "Wrong. {} attempts left before sign-in locks.",
                                    &[&n.to_string()],
                                ),
                            });
                            secret_entry.set_sensitive(true);
                            sign_in_button.set_sensitive(true);
                            secret_entry.grab_focus();
                        }
                        Ok(Verification::LockedOut { retry_after_secs }) => {
                            start_lockout_countdown(
                                retry_after_secs,
                                status.clone(),
                                secret_entry.clone(),
                                sign_in_button.clone(),
                            );
                        }
                        Err(error) => {
                            status.set_text(&auth_error_message(&error));
                            secret_entry.set_sensitive(true);
                            sign_in_button.set_sensitive(true);
                        }
                    }
                },
            );
        })
    };
    {
        let submit = submit_enter.clone();
        sign_in_button.connect_clicked(move |_| submit());
    }
    {
        let submit = submit_enter.clone();
        secret_entry.connect_activate(move |_| submit());
    }

    centered.append(&avatar);
    centered.append(&name_label);
    centered.append(&forms);
    centered.append(&status);
    page.append(&centered);

    let test_sign_in: Rc<dyn Fn(&str)> = {
        let (forms, new_entry, confirm_entry, secret_entry) = (
            forms.clone(),
            new_entry.clone(),
            confirm_entry.clone(),
            secret_entry.clone(),
        );
        Rc::new(move |secret: &str| {
            if forms.visible_child_name().as_deref() == Some("create") {
                new_entry.set_text(secret);
                confirm_entry.set_text(secret);
                submit_create();
            } else {
                secret_entry.set_text(secret);
                submit_enter();
            }
        })
    };

    let focus: Rc<dyn Fn()> = {
        let (forms, new_entry, secret_entry) = (forms.clone(), new_entry.clone(), secret_entry);
        Rc::new(move || {
            if forms.visible_child_name().as_deref() == Some("create") {
                new_entry.grab_focus();
            } else {
                secret_entry.grab_focus();
            }
        })
    };

    LockPage {
        page,
        focus,
        test_sign_in,
    }
}

/// Disables the PIN field and counts down until sign-in is allowed again.
fn start_lockout_countdown(secs: u64, status: Label, entry: gtk::PasswordEntry, button: Button) {
    let remaining = Rc::new(Cell::new(secs));
    let show = {
        let (status, remaining) = (status.clone(), remaining.clone());
        move || {
            status.set_text(&trf(
                "Too many wrong attempts. Try again in {} s.",
                &[&remaining.get().to_string()],
            ))
        }
    };
    entry.set_sensitive(false);
    button.set_sensitive(false);
    show();
    glib::timeout_add_seconds_local(1, move || {
        let left = remaining.get().saturating_sub(1);
        remaining.set(left);
        if left == 0 {
            status.set_text(&tr("You can try again now."));
            entry.set_sensitive(true);
            button.set_sensitive(true);
            entry.grab_focus();
            glib::ControlFlow::Break
        } else {
            show();
            glib::ControlFlow::Continue
        }
    });
}

/// Test mode only: proves the unprivileged session can reach the root
/// broker. Prints PROTEA_DESKTOP_BROKER_OK or PROTEA_DESKTOP_BROKER_FAILED.
pub(crate) fn run_broker_self_test() {
    run_in_background(
        || {
            protea_broker::send(
                std::path::Path::new(protea_broker::SOCKET_PATH),
                protea_broker::Request::Ping,
            )
        },
        |result| match result {
            Ok(_) => eprintln!("PROTEA_DESKTOP_BROKER_OK"),
            Err(error) => eprintln!("PROTEA_DESKTOP_BROKER_FAILED {error}"),
        },
    );
}

/// Test mode only: after the keyboard-driven sign-in, checks through the
/// real store that a wrong PIN is rejected and the right one accepted.
/// Prints PROTEA_DESKTOP_PIN_CHECK_OK or PROTEA_DESKTOP_PIN_CHECK_FAILED.
pub(crate) fn run_pin_self_test(correct: &'static str) {
    run_in_background(
        move || {
            let store = Credentials::detect(credential_path());
            // On the image the PIN must live with the root sign-in service,
            // never in the user's own folder.
            if !matches!(store, Credentials::Service(_)) {
                return Err("the sign-in service is not running".to_string());
            }
            let now = protea_auth::unix_now();
            let wrong = store.verify("0000", now);
            let right = store.verify(correct, now);
            if !matches!(
                (&wrong, &right),
                (
                    Ok(Verification::Rejected { .. }),
                    Ok(Verification::Accepted)
                )
            ) {
                return Err(format!("wrong={wrong:?} right={right:?}"));
            }
            // The Settings path: change the PIN, sign in with the new one,
            // then change it back so the rest of the test is unaffected.
            let pin = CredentialKind::Pin;
            let changed = store.change(correct, pin, "13579", now);
            let new_ok = store.verify("13579", now);
            let old_refused = store.verify(correct, now);
            let restored = store.change("13579", pin, correct, now);
            match (changed, new_ok, old_refused, restored) {
                (
                    Ok(Verification::Accepted),
                    Ok(Verification::Accepted),
                    Ok(Verification::Rejected { .. }),
                    Ok(Verification::Accepted),
                ) => Ok(()),
                other => Err(format!("change flow: {other:?}")),
            }
        },
        |result| match result {
            Ok(()) => eprintln!("PROTEA_DESKTOP_PIN_CHECK_OK"),
            Err(detail) => eprintln!("PROTEA_DESKTOP_PIN_CHECK_FAILED {detail}"),
        },
    );
}

/// Settings section to change the sign-in PIN or password. The current one
/// is required, and wrong attempts count towards the same lock-out as the
/// lock screen (the sign-in service enforces both).
pub(crate) fn build_change_secret_section(show_toast: Rc<dyn Fn(&str)>) -> Box {
    let section = Box::new(Orientation::Vertical, 8);
    let heading = Label::new(Some(&tr("Change sign-in PIN or password")));
    heading.add_css_class("heading");
    heading.set_xalign(0.0);
    section.append(&heading);

    let current_entry = password_entry("Current PIN or password", "Current PIN or password");
    let new_entry = password_entry("New PIN (4-12 digits)", "New PIN (4-12 digits)");
    let confirm_entry = password_entry("Confirm PIN", "Confirm PIN");
    let use_password = gtk::CheckButton::with_label(&tr("Use a password instead"));
    let change_button = Button::with_label(&tr("Change"));
    let status = Label::new(None);
    status.set_wrap(true);
    status.set_xalign(0.0);
    for widget in [
        current_entry.upcast_ref::<gtk::Widget>(),
        new_entry.upcast_ref(),
        confirm_entry.upcast_ref(),
        use_password.upcast_ref(),
        change_button.upcast_ref(),
        status.upcast_ref(),
    ] {
        section.append(widget);
    }

    {
        let (new_entry, confirm_entry) = (new_entry.clone(), confirm_entry.clone());
        use_password.connect_toggled(move |check| {
            let (first, second) = if check.is_active() {
                ("New password (8+ characters)", "Confirm password")
            } else {
                ("New PIN (4-12 digits)", "Confirm PIN")
            };
            new_entry.set_property("placeholder-text", tr(first));
            set_accessible_label(&new_entry, &tr(first));
            confirm_entry.set_property("placeholder-text", tr(second));
            set_accessible_label(&confirm_entry, &tr(second));
        });
    }

    let submit: Rc<dyn Fn()> = {
        let (current_entry, new_entry, confirm_entry) = (
            current_entry.clone(),
            new_entry.clone(),
            confirm_entry.clone(),
        );
        let (use_password, change_button, status) =
            (use_password.clone(), change_button.clone(), status.clone());
        Rc::new(move || {
            let kind = if use_password.is_active() {
                CredentialKind::Password
            } else {
                CredentialKind::Pin
            };
            let current = current_entry.text().to_string();
            let first = new_entry.text().to_string();
            if current.is_empty() {
                current_entry.grab_focus();
                return;
            }
            if let Err(policy) = protea_auth::validate(kind, &first) {
                status.set_text(&tr(&policy.message()));
                new_entry.grab_focus();
                return;
            }
            if first != confirm_entry.text().as_str() {
                status.set_text(&tr(match kind {
                    CredentialKind::Pin => "The two PINs do not match.",
                    CredentialKind::Password => "The two passwords do not match.",
                }));
                confirm_entry.set_text("");
                confirm_entry.grab_focus();
                return;
            }
            change_button.set_sensitive(false);
            status.set_text(&tr("Checking..."));
            let (current_entry, new_entry, confirm_entry) = (
                current_entry.clone(),
                new_entry.clone(),
                confirm_entry.clone(),
            );
            let (change_button, status) = (change_button.clone(), status.clone());
            let show_toast = show_toast.clone();
            run_in_background(
                move || {
                    Credentials::detect(credential_path()).change(
                        &current,
                        kind,
                        &first,
                        protea_auth::unix_now(),
                    )
                },
                move |result| {
                    change_button.set_sensitive(true);
                    current_entry.set_text("");
                    match result {
                        Ok(Verification::Accepted) => {
                            new_entry.set_text("");
                            confirm_entry.set_text("");
                            status.set_text("");
                            show_toast(&tr("Your sign-in has been changed."));
                        }
                        Ok(Verification::Rejected { .. }) => {
                            status.set_text(&tr("That is not your current PIN or password."));
                            current_entry.grab_focus();
                        }
                        Ok(Verification::LockedOut { retry_after_secs }) => {
                            status.set_text(&trf(
                                "Too many wrong attempts. Try again in {} s.",
                                &[&retry_after_secs.to_string()],
                            ));
                        }
                        Err(error) => status.set_text(&auth_error_message(&error)),
                    }
                },
            );
        })
    };
    {
        let submit = submit.clone();
        change_button.connect_clicked(move |_| submit());
    }
    confirm_entry.connect_activate(move |_| submit());
    section
}
