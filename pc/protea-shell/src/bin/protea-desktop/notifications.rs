use super::*;

/// Called with the action key when a notification action button is used.
pub(crate) type ActionCallback = Rc<dyn Fn(&str)>;

/// One entry in the notification centre.
pub(crate) struct NotificationEntry {
    /// The D-Bus notification id, for entries posted over the bus - lets
    /// a later Notify with replaces_id swap the entry in place and
    /// CloseNotification remove it. None for Protea-internal entries.
    pub(crate) id: Option<u32>,
    pub(crate) app: String,
    pub(crate) summary: String,
    pub(crate) body: String,
    /// (action key, button label) pairs from the sender. The spec's
    /// special "default" key (activate the notification itself) has no
    /// button of its own here.
    pub(crate) actions: Vec<(String, String)>,
    /// Called with the action key when one of the action buttons is used.
    pub(crate) on_action: Option<ActionCallback>,
    /// Called once when the entry leaves the centre (Dismiss, Clear all,
    /// an action, or being pushed out by the history limit).
    pub(crate) on_closed: Option<Rc<dyn Fn()>>,
    /// Body uses the spec's markup subset (sanitised before display).
    pub(crate) body_markup: bool,
    /// Sender's image: image-data, image-path or a file app_icon.
    pub(crate) icon: Option<gtk::gdk_pixbuf::Pixbuf>,
}

impl NotificationEntry {
    /// A Protea-internal entry: no actions, nobody to tell when it closes.
    pub(crate) fn simple(app: &str, summary: &str) -> Self {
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
pub(crate) type DisplayToast = Rc<dyn Fn(&str, u64)>;

/// Default toast duration, and the cap applied to a sender's own
/// expire_timeout so a notification can't pin the banner on screen.
pub(crate) const TOAST_DEFAULT_MS: u64 = 3000;
pub(crate) const TOAST_MAX_MS: u64 = 10_000;

/// Oldest entries beyond this are dropped from the centre.
pub(crate) const NOTIFICATION_HISTORY_LIMIT: usize = 50;

pub(crate) const NOTIFICATIONS_BUS_NAME: &str = "org.freedesktop.Notifications";
pub(crate) const NOTIFICATIONS_OBJECT_PATH: &str = "/org/freedesktop/Notifications";
pub(crate) const NOTIFICATIONS_INTERFACE: &str = "org.freedesktop.Notifications";

/// NotificationClosed reasons from the Desktop Notifications spec.
pub(crate) const CLOSED_DISMISSED_BY_USER: u32 = 2;
pub(crate) const CLOSED_BY_CALL: u32 = 3;

/// Introspection data for the freedesktop Desktop Notifications spec
/// (version 1.2) - the interface libnotify/notify-send, GLib's
/// GNotification fallback, browsers and most Linux apps call to post a
/// notification.
pub(crate) const NOTIFICATIONS_INTROSPECTION_XML: &str = r#"<node>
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
pub(crate) struct NotificationRow {
    pub(crate) widget: Box,
    pub(crate) id: Option<u32>,
    pub(crate) on_closed: Option<Rc<dyn Fn()>>,
}

/// The notification centre: the taskbar "Alerts" button, its popover
/// list, and the bookkeeping behind them. Newest first, capped at
/// NOTIFICATION_HISTORY_LIMIT, with an unread count on the button that
/// resets when the centre is opened. Each row has a Dismiss button plus
/// any action buttons its sender asked for. History is in-memory only
/// (cleared on restart).
pub(crate) struct NotificationCenter {
    pub(crate) button: Button,
    pub(crate) popover: gtk::Popover,
    pub(crate) list: Box,
    pub(crate) empty: Label,
    pub(crate) rows: RefCell<Vec<NotificationRow>>,
    pub(crate) unread: Cell<u32>,
}

impl NotificationCenter {
    /// Builds the centre. A plain Button + Popover rather than
    /// gtk::MenuButton, because MenuButton adds a themed arrow icon next
    /// to its label, and icon-theme lookups are one of the paths avoided
    /// throughout this shell.
    pub(crate) fn new() -> Rc<Self> {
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

    pub(crate) fn mark_read(&self) {
        self.unread.set(0);
        self.button.set_label("Alerts");
    }

    pub(crate) fn refresh_empty(&self) {
        self.empty.set_visible(self.rows.borrow().is_empty());
    }

    /// Takes a row out of the list and bookkeeping, returning its
    /// on_closed callback (not yet called).
    pub(crate) fn take_row(&self, index: usize) -> Option<Rc<dyn Fn()>> {
        let row = self.rows.borrow_mut().remove(index);
        self.list.remove(&row.widget);
        row.on_closed
    }

    /// Removes a row because the user (or the history cap) closed it,
    /// telling its sender.
    pub(crate) fn dismiss_row(&self, widget: &Box) {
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
    pub(crate) fn remove_id(&self, id: u32) -> bool {
        let index = self.rows.borrow().iter().position(|row| row.id == Some(id));
        let found = index.is_some();
        if let Some(index) = index {
            let _ = self.take_row(index);
        }
        self.refresh_empty();
        found
    }

    pub(crate) fn clear(&self) {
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
    pub(crate) fn record(self: &Rc<Self>, entry: NotificationEntry) {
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
pub(crate) fn start_notification_server(
    display_toast: DisplayToast,
    center: Rc<NotificationCenter>,
) {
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

pub(crate) fn emit_notification_closed(
    connection: &gtk::gio::DBusConnection,
    id: u32,
    reason: u32,
) {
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
pub(crate) fn toast_duration_ms(expire_timeout: i32) -> u64 {
    match expire_timeout {
        t if t < 0 => TOAST_DEFAULT_MS,
        0 => TOAST_MAX_MS,
        t => (t as u64).clamp(1000, TOAST_MAX_MS),
    }
}

pub(crate) const NOTIFICATION_ICON_SIZE: i32 = 40;

/// The notification's image, by the spec's priority: image-data,
/// image-path, app_icon, then the deprecated icon_data. Only raw pixel
/// data and file paths/file:// URIs are used; themed icon names are
/// skipped (icon-theme lookups are kept off this image).
pub(crate) fn notification_icon(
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
pub(crate) fn pixbuf_from_image_data(value: &glib::Variant) -> Option<gtk::gdk_pixbuf::Pixbuf> {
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

pub(crate) fn pixbuf_from_icon_path(path: &str) -> Option<gtk::gdk_pixbuf::Pixbuf> {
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

pub(crate) fn handle_notifications_call(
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
pub(crate) fn no_toast() -> Rc<dyn Fn(&str)> {
    Rc::new(|_: &str| {})
}

/// Like notify(), for events with no natural status label to update
/// (mode switching) - just the toast, same suppression rule.
pub(crate) fn toast_if_allowed(show_toast: &dyn Fn(&str), message: &str) {
    if !current_mode_policy().suppress_nonessential_notifications {
        show_toast(message);
    }
}
