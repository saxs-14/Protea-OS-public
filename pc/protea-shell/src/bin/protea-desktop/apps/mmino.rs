use super::*;

pub(crate) fn mmino_library_dir() -> std::path::PathBuf {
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
pub(crate) fn path_to_file_uri(path: &std::path::Path) -> String {
    let display = path.to_string_lossy().replace(' ', "%20");
    format!("file://{display}")
}

/// Scans ~/Music (non-recursive) for files with a format mmino::AudioFormat
/// recognises. No real duration/artist metadata is read - Mmino has no
/// tag-reading library, so title falls back to the filename and artist to
/// "Unknown Artist" until real tag reading is built.
pub(crate) fn scan_mmino_library() -> Vec<AudioTrack> {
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
pub(crate) fn sync_player_to_queue(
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

pub(crate) fn describe_queue(queue: &PlaybackQueue) -> String {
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
pub(crate) fn build_mmino_page(back_label: &str, on_back: impl Fn() + 'static) -> Box {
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
pub(crate) fn open_mmino_window(app: &Application) {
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

