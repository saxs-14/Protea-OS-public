use super::*;

/// Where a launcher entry's Exec command should go. Protea's own bundled
/// apps are all `protea-desktop --app <name>`; recognising that pattern
/// lets the launcher switch the shell's app_stack in place instead of
/// spawning a second process - the one piece of real window management
/// Protea has without compositor-level foreign-toplevel support (see
/// docs/IMPLEMENTATION-STATUS.md). Anything else falls back to a real
/// spawned process, same as before.
pub(crate) fn classify_internal_app(command: &[String]) -> Option<&'static str> {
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

pub(crate) fn open_app_launcher(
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
    set_accessible_label(&search, "Search apps");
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
pub(crate) type ExternalLauncher = Rc<dyn Fn(&str, std::process::Command) -> std::io::Result<u32>>;

pub(crate) fn tracking_launcher(running_apps: RunningApps, running_box: Box) -> ExternalLauncher {
    Rc::new(move |name: &str, mut command: std::process::Command| {
        let child = command.spawn()?;
        let pid = child.id();
        spawn_tracked(child, name, running_apps.clone(), &running_box);
        Ok(pid)
    })
}

/// For the standalone `--app` windows, which have no taskbar: the child
/// is reaped on a thread so it never lingers as a zombie.
pub(crate) fn untracked_launcher() -> ExternalLauncher {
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
pub(crate) fn process_running(pid: u32) -> bool {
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

pub(crate) fn program_in_path(program: &str) -> bool {
    std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
        .unwrap_or(false)
}

/// foot: a native Wayland terminal (real PTY, colours, full-screen
/// programs like vi/top). Optionally runs `program` instead of a shell.
pub(crate) fn terminal_command(program: &[String]) -> std::process::Command {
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

pub(crate) const BROWSER_HOME: &str = "file:///usr/share/protea/browser-home.html";

/// cog: the WPE WebKit browser shell, on its Wayland platform plug-in.
/// `size` sets its window size (it has no decorations to resize with).
pub(crate) fn browser_command(url: &str, size: Option<(i32, i32)>) -> std::process::Command {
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
pub(crate) fn cogctl(args: &[&str]) -> std::io::Result<()> {
    let mut child = std::process::Command::new("cogctl").args(args).spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// QEMU test mode only: starts the terminal and the browser exactly as
/// the shell does, then reports whether each was still running 15 s
/// later, with the tail of its output. Both are closed afterwards.
pub(crate) fn run_external_app_self_test() {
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

pub(crate) fn spawn_tracked(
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

pub(crate) fn discover_applications() -> Vec<(String, Vec<String>)> {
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

pub(crate) fn parse_desktop_entry(
    text: &str,
) -> Option<(String, String, bool, bool, Option<String>, bool)> {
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

pub(crate) fn desktop_entry_supported(try_exec: &Option<String>) -> bool {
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

pub(crate) fn parse_exec_command(exec: &str) -> Option<Vec<String>> {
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

pub(crate) fn shell_like_tokens(input: &str) -> Option<Vec<String>> {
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

pub(crate) fn launch_application(command: &[String]) -> std::io::Result<std::process::Child> {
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
