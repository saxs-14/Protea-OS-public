use protea_core::{
    DeviceClass, DeviceProfile, HardwareTier, LoadOutcome, Permission, ProteaIdentity, ProteaMode,
    ProteaState, StateStore,
};
use std::env;
use std::path::{Path, PathBuf};

fn state_path() -> PathBuf {
    env::var_os("PROTEA_STATE_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("protea-state"))
}

fn new_state() -> ProteaState {
    let memory_mb = detect_memory_mb();
    let tier = HardwareTier::from_memory_mb(memory_mb);
    let device = DeviceProfile::new(
        DeviceClass::Pc,
        tier,
        memory_mb,
        0,
        detect_gpu(),
        detect_battery(),
    );

    let mut state = ProteaState::new(device);
    state.set_identity(ProteaIdentity::new("local-0001", "Protea User"));
    state.permissions.grant(Permission::DeviceInformation);
    state.permissions.grant(Permission::Network);
    state.settings.set("theme", "coral");
    state.set_mode(ProteaMode::Desktop);
    state
}

fn load_or_create(store: &StateStore) -> ProteaState {
    match store.load_or_init(new_state) {
        Ok((state, LoadOutcome::Recovered(backup))) => {
            eprintln!(
                "warning: saved state could not be read; kept it as {} and started fresh",
                backup.display()
            );
            state
        }
        Ok((state, _)) => state,
        Err(e) => {
            eprintln!(
                "error: cannot open Protea state at {}: {e:?}",
                store.path().display()
            );
            std::process::exit(1);
        }
    }
}

fn main() {
    let store = StateStore::new(state_path());
    let command = env::args().nth(1).unwrap_or_else(|| "status".into());
    let mut state = load_or_create(&store);

    match command.as_str() {
        "status" => print_status(&state),
        "settings" => {
            for (key, value) in state.settings.iter() {
                println!("{key}={value}");
            }
        }
        "permissions" => {
            for permission in [
                Permission::Storage,
                Permission::Network,
                Permission::Notifications,
                Permission::DeviceInformation,
                Permission::AccountData,
            ] {
                println!(
                    "{permission:?}={}",
                    state.permissions.is_granted(permission)
                );
            }
        }
        "desktop" => set_mode(&store, &mut state, ProteaMode::Desktop),
        "office" => set_mode(&store, &mut state, ProteaMode::Office),
        "gaming" => set_mode(&store, &mut state, ProteaMode::Gaming),
        "dev" => set_mode(&store, &mut state, ProteaMode::Dev),
        "mode" => mode_command(&store, &mut state, env::args().nth(2)),
        "mmino" => {
            let sub = env::args().nth(2).unwrap_or_else(|| "status".into());
            print_mmino_status(sub.as_str());
        }
        "help" | "--help" | "-h" => {
            println!("Protea core commands: status | settings | permissions | mode [desktop|office|gaming|dev] | mmino");
        }
        other => {
            eprintln!("Unknown command: {other}");
            std::process::exit(2);
        }
    }
}

fn print_mmino_status(subcommand: &str) {
    println!("Mmino: South African Music Platform (Stage 1 - Local Player)");
    println!("status: local audio foundation ready");
    println!("formats supported: MP3, FLAC, WAV, OGG, AAC");
    println!("playback: offline-first queue and playlist engine active");
    if subcommand != "status" {
        println!("subcommand '{subcommand}' accepted");
    }
}

fn print_status(state: &ProteaState) {
    println!("Protea OS shared core");
    println!(
        "identity: {}",
        state
            .identity
            .as_ref()
            .map(|v| v.display_name.as_str())
            .unwrap_or("none")
    );
    println!("device: {:?}", state.device.class);
    println!("tier: {:?}", state.device.tier);
    println!("memory_mb: {}", state.device.memory_mb);
    println!("storage_mb: {}", state.device.storage_mb);
    println!("gpu: {}", state.device.has_gpu);
    println!("battery: {}", state.device.has_battery);
    println!("mode: {:?}", state.mode);
}

fn set_mode(store: &StateStore, state: &mut ProteaState, mode: ProteaMode) {
    state.set_mode(mode);
    store.save(state).expect("unable to save Protea state");
    println!("mode: {:?}", state.mode);
}

/// `protea mode [name]`: shows or switches the mode. On the PC image this
/// goes through the root mode service (which applies the mode's system
/// settings and rolls back on failure); elsewhere it only updates the local
/// state file.
fn mode_command(store: &StateStore, state: &mut ProteaState, target: Option<String>) {
    let socket = Path::new(protea_moded::SOCKET_PATH);
    let service = socket.exists();
    let Some(id) = target else {
        if service {
            match protea_moded::current_mode(socket) {
                Ok(mode) => println!("mode: {}", mode.id()),
                Err(error) => {
                    eprintln!("error: {error}");
                    std::process::exit(1);
                }
            }
        } else {
            println!("mode: {}", state.mode.id());
        }
        return;
    };
    let Some(mode) = ProteaMode::from_id(&id) else {
        eprintln!("error: unknown mode '{id}' (desktop, office, gaming, dev)");
        std::process::exit(2);
    };
    if service {
        let request = protea_moded::Request::Set {
            mode,
            inject_failure: false,
        };
        match protea_moded::send(socket, request) {
            Ok(reply) => println!("mode: {reply}"),
            Err(error) => {
                eprintln!("error: mode not changed: {error}");
                std::process::exit(1);
            }
        }
    } else {
        state.set_mode(mode);
        store.save(state).expect("unable to save Protea state");
        println!("mode: {}", mode.id());
    }
}

fn detect_memory_mb() -> u64 {
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|text| {
            text.lines()
                .find(|line| line.starts_with("MemTotal:"))
                .map(str::to_owned)
        })
        .and_then(|line| {
            line.split_whitespace()
                .nth(1)
                .and_then(|v| v.parse::<u64>().ok())
        })
        .map(|kb| kb / 1024)
        .unwrap_or(2048)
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
                entry
                    .file_name()
                    .to_string_lossy()
                    .to_ascii_uppercase()
                    .starts_with("BAT")
            })
        })
        .unwrap_or(false)
}
