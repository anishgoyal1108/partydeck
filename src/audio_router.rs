use std::collections::{HashMap, HashSet};
use std::process::Command;
use std::thread;
use std::time::Duration;

// Server-side enforcement of each instance's chosen audio sink.
//
// PULSE_SINK (set in launch.rs) is only honored by streams that connect
// without an explicit device. Proton's winepulse resolves the "default"
// Windows device to the Pulse server's *current default sink by name*, so
// game streams bypass PULSE_SINK entirely and every instance lands on the
// default output. The only reliable fix is to move the streams after the
// fact, the way qpwgraph/pavucontrol do (pactl move-sink-input).
//
// Streams are matched to instances by process ancestry: the game's real pid
// comes from the PipeWire client's `pipewire.sec.pid` (kernel socket
// credentials — present even when the client omits application.process.id,
// as Proton does), and is walked up /proc until it hits an instance's
// gamescope root pid. Streams are re-checked every couple of seconds for as
// long as the instances run: games tear down and recreate their streams
// (device changes, level loads), and every recreated stream reconnects to
// the default sink again.

/// One route: a spawned instance's root (gamescope) pid and the sink name
/// the user picked for it.
pub struct AudioRoute {
    pub root_pid: u32,
    pub sink: String,
}

/// Watches the PipeWire graph and keeps each instance's streams on its
/// chosen sink until every instance has exited. Returns immediately; the
/// enforcement runs on a background thread.
pub fn spawn_audio_router(routes: Vec<AudioRoute>) {
    if routes.is_empty() {
        return;
    }
    thread::spawn(move || {
        loop {
            let alive: Vec<&AudioRoute> =
                routes.iter().filter(|r| pid_alive(r.root_pid)).collect();
            if alive.is_empty() {
                return;
            }
            route_streams(&alive);
            thread::sleep(Duration::from_secs(2));
        }
    });
}

fn pid_alive(pid: u32) -> bool {
    std::path::Path::new(&format!("/proc/{pid}")).exists()
}

/// One enforcement pass: move any stream belonging to an instance's process
/// tree that isn't on that instance's sink.
fn route_streams(routes: &[&AudioRoute]) {
    let Some(graph) = pw_dump() else { return };
    let parent_of = proc_parent_map();

    // node.name -> object.serial for every real sink, to skip moves onto a
    // sink that's gone (e.g. bluetooth disconnected) and retry once it's back.
    let mut sink_serials: HashMap<&str, u64> = HashMap::new();
    // client id -> socket-credential pid
    let mut client_pids: HashMap<u64, u32> = HashMap::new();
    // (stream object.serial == pactl sink-input index, client id)
    let mut streams: Vec<(u64, u64)> = Vec::new();

    for obj in graph.iter() {
        let props = &obj["info"]["props"];
        match props["media.class"].as_str() {
            Some("Audio/Sink") => {
                if let (Some(name), Some(serial)) =
                    (props["node.name"].as_str(), json_u64(&props["object.serial"]))
                {
                    sink_serials.insert(name, serial);
                }
            }
            Some("Stream/Output/Audio") => {
                if let (Some(serial), Some(client)) =
                    (json_u64(&props["object.serial"]), json_u64(&props["client.id"]))
                {
                    streams.push((serial, client));
                }
            }
            _ => {
                if let (Some(id), Some(pid)) =
                    (json_u64(&obj["id"]), json_u64(&props["pipewire.sec.pid"]))
                {
                    client_pids.insert(id, pid as u32);
                }
            }
        }
    }

    let current = current_stream_sinks();

    for (serial, client) in streams {
        let Some(&pid) = client_pids.get(&client) else { continue };
        let Some(route) = routes.iter().find(|r| descends_from(pid, r.root_pid, &parent_of))
        else {
            continue;
        };
        let Some(&want) = sink_serials.get(route.sink.as_str()) else { continue };
        if current.get(&serial) == Some(&want) {
            continue;
        }
        let _ = Command::new("pactl")
            .args(["move-sink-input", &serial.to_string(), &route.sink])
            .status();
    }
}

fn pw_dump() -> Option<Vec<serde_json::Value>> {
    let out = Command::new("pw-dump").output().ok()?;
    serde_json::from_slice(&out.stdout).ok()
}

/// sink-input index -> current sink index, via pactl. Both indexes are the
/// PipeWire object.serial of the corresponding node.
fn current_stream_sinks() -> HashMap<u64, u64> {
    let mut map = HashMap::new();
    let Ok(out) = Command::new("pactl").args(["--format=json", "list", "sink-inputs"]).output()
    else {
        return map;
    };
    let Ok(inputs) = serde_json::from_slice::<Vec<serde_json::Value>>(&out.stdout) else {
        return map;
    };
    for input in inputs {
        if let (Some(idx), Some(sink)) = (json_u64(&input["index"]), json_u64(&input["sink"])) {
            map.insert(idx, sink);
        }
    }
    map
}

/// pw-dump serializes some ids as numbers and some props as strings.
fn json_u64(v: &serde_json::Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))
}

/// pid -> ppid for every process, one /proc scan per pass.
fn proc_parent_map() -> HashMap<u32, u32> {
    let mut map = HashMap::new();
    let Ok(entries) = std::fs::read_dir("/proc") else { return map };
    for entry in entries.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else { continue };
        // field 4, after the parenthesized comm (which can itself contain
        // spaces and parens — split on the *last* ')').
        let Some(rest) = stat.rsplit_once(')').map(|(_, r)| r) else { continue };
        if let Some(ppid) = rest.split_whitespace().nth(1).and_then(|s| s.parse().ok()) {
            map.insert(pid, ppid);
        }
    }
    map
}

fn descends_from(pid: u32, root: u32, parent_of: &HashMap<u32, u32>) -> bool {
    let mut cur = pid;
    let mut seen = HashSet::new();
    while cur > 1 && seen.insert(cur) {
        if cur == root {
            return true;
        }
        match parent_of.get(&cur) {
            Some(&p) => cur = p,
            None => return false,
        }
    }
    false
}
