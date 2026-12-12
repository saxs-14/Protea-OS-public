use super::*;

pub(crate) fn state_path() -> std::path::PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        return std::path::PathBuf::from(home).join(".local/share/protea/state");
    }
    std::path::PathBuf::from(".protea/state")
}

pub(crate) fn load_or_initialize(store: &StateStore) -> ProteaState {
    match store.load_or_init(initial_state) {
        Ok((state, protea_core::LoadOutcome::Recovered(backup))) => {
            eprintln!(
                "protea-desktop: saved state was unreadable; kept it as {} and started fresh",
                backup.display()
            );
            state
        }
        Ok((state, _)) => state,
        // Could not read or replace the file (e.g. permissions): run with a
        // fresh in-memory state but leave the file on disk untouched.
        Err(e) => {
            eprintln!(
                "protea-desktop: cannot open state at {}: {e:?}",
                store.path().display()
            );
            initial_state()
        }
    }
}

pub(crate) fn initial_state() -> ProteaState {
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
    state
}

/// Reads the saved state fresh (same pattern as everywhere else in this
/// file - there is no shared in-memory "current mode" to consult) and
/// returns its ModePolicy. Defaults to Desktop's policy if the state
/// file can't be read, rather than guessing performance/battery bias.
pub(crate) fn current_mode_policy() -> ModePolicy {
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
pub(crate) fn notify(status: &Label, show_toast: &dyn Fn(&str), message: &str, essential: bool) {
    if essential {
        status.set_text(message);
        return;
    }
    if !current_mode_policy().suppress_nonessential_notifications {
        status.set_text(message);
        show_toast(message);
    }
}

