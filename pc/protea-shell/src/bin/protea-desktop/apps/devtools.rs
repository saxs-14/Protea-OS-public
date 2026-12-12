use super::*;

pub(crate) fn detect_kernel_version() -> String {
    std::process::Command::new("uname")
        .arg("-r")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|text| text.trim().to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

pub(crate) fn detect_uptime() -> String {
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
pub(crate) fn build_devtools_page(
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
    set_accessible_label(&command_entry, "Command");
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
    set_accessible_label(&output_view, "Command output");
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
pub(crate) struct ShellSession {
    pub(crate) child: std::process::Child,
    pub(crate) stdin: std::process::ChildStdin,
    pub(crate) output: std::sync::mpsc::Receiver<String>,
}

impl ShellSession {
    pub(crate) fn start() -> std::io::Result<Self> {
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

    pub(crate) fn send(&mut self, command: &str) -> std::io::Result<()> {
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
pub(crate) fn open_devtools_window(app: &Application) {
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
