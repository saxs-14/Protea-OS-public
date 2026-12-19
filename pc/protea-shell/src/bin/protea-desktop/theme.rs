use super::*;

pub(crate) const WALLPAPER_DIR: &str = "/usr/share/protea/wallpapers";

/// Bundled wallpapers (licensed South African heritage photography plus
/// Protea branding art - see assets/wallpapers/CREDITS.md), sorted for a
/// stable, predictable order wherever they're listed (here and in the
/// Settings wallpaper picker). Empty when the directory is absent, e.g.
/// running the shell outside the built Protea image during development.
pub(crate) fn list_wallpapers() -> Vec<std::path::PathBuf> {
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
pub(crate) fn select_wallpaper() -> Option<std::path::PathBuf> {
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

pub(crate) fn apply_css() {
    let provider = gtk::CssProvider::new();
    let wallpaper = select_wallpaper();
    let background = match &wallpaper {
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
    // Glass rules come last so they override the defaults above.
    let glass = glass_css(current_glass_level(), wallpaper.as_deref());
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
        /* Keyboard users must always see where focus is (WCAG 2.4.7). */
        *:focus-visible {{ outline: 3px solid #f4c430; outline-offset: 2px; }}
        {glass}"
    ));
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

/// What the glass look depends on. GTK draws with the CPU on this image
/// (`GSK_RENDERER=cairo`, see S99protea), so a GPU only counts when GTK
/// is actually allowed to use it.
pub(crate) fn display_facts(settings: &protea_core::Settings) -> protea_core::design::DisplayFacts {
    let cpu_rendering = std::env::var("GSK_RENDERER").is_ok_and(|renderer| renderer == "cairo");
    protea_core::design::DisplayFacts {
        tier: HardwareTier::from_memory_mb(detect_memory_mb()),
        gpu_accelerated: detect_gpu() && !cpu_rendering,
        reduce_transparency: settings.get("reduce_transparency") == Some("true"),
        power_saving: current_mode_policy().prefer_battery,
    }
}

/// The glass level to draw now: the user's choice in Settings (empty or
/// unset means "automatic"), never more than the PC can afford.
pub(crate) fn current_glass_level() -> GlassLevel {
    let settings = StateStore::new(state_path())
        .load()
        .map(|state| state.settings)
        .unwrap_or_default();
    let choice = settings.get("glass").and_then(GlassLevel::from_id);
    protea_core::design::choose_level(display_facts(&settings), choice)
}

/// CSS for the panels at one glass level, plus the wallpaper dimming the
/// contrast check depends on (`backdrop_brightness`: text on see-through
/// panels is only readable if what shows through is not too bright).
pub(crate) fn glass_css(level: GlassLevel, wallpaper: Option<&std::path::Path>) -> String {
    let tokens = protea_core::design::Tokens::dark();
    let protea_core::design::Rgb(r, g, b) = tokens.panel;
    let opacity = f64::from(level.panel_opacity()) / 100.0;
    let mut css = tokens.css(level);
    css.push_str(&format!(
        ".protea-taskbar {{ background-color: rgba({r}, {g}, {b}, {opacity:.2}); }}\n"
    ));
    if let Some(path) = wallpaper {
        let dim = 1.0 - f64::from(level.backdrop_brightness()) / 100.0;
        if dim > 0.0 {
            css.push_str(&format!(
                "window {{ background-image: linear-gradient(rgba(0,0,0,{dim:.2}), rgba(0,0,0,{dim:.2})), url(\"{}\"); }}\n",
                path.display()
            ));
        }
    }
    css
}

/// Test mode only: on the image, checks the Look rules against the real
/// hardware. GTK draws with the CPU there (`GSK_RENDERER=cairo`), so the
/// PC can only afford Solid, and a user asking for Glass Pro must still get
/// Solid; the CSS for the level must build and every level must pass the
/// contrast check. Prints PROTEA_DESKTOP_LOOK_OK or PROTEA_DESKTOP_LOOK_FAILED.
pub(crate) fn run_look_self_test() {
    let check = || -> Result<String, String> {
        let settings = StateStore::new(state_path())
            .load()
            .map(|state| state.settings)
            .unwrap_or_default();
        let facts = display_facts(&settings);
        if facts.gpu_accelerated {
            return Err("GPU counted as usable although GTK draws with the CPU".to_string());
        }
        let level = current_glass_level();
        let capped = protea_core::design::choose_level(facts, Some(GlassLevel::GlassPro));
        if level != GlassLevel::Solid || capped != GlassLevel::Solid {
            return Err(format!(
                "expected solid without a GPU, got {} (asked glass-pro: {})",
                level.id(),
                capped.id()
            ));
        }
        let css = glass_css(level, None);
        if !css.contains(".protea-taskbar") {
            return Err("panel CSS was not generated".to_string());
        }
        let (_, all_pass) =
            protea_core::design::contrast_report(&protea_core::design::Tokens::dark());
        if !all_pass {
            return Err("a look fails the WCAG contrast check".to_string());
        }
        Ok(format!("level={} tier={:?}", level.id(), facts.tier))
    };
    match check() {
        Ok(summary) => eprintln!("PROTEA_DESKTOP_LOOK_OK {summary}"),
        Err(error) => eprintln!("PROTEA_DESKTOP_LOOK_FAILED {error}"),
    }
}
