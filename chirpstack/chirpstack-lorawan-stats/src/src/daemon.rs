//! Subscribes to the event socket of every Concentratord instance and keeps
//! a state file per instance up-to-date.
//!
//! Concentratord binds its event socket as an IPC socket in the socket
//! directory, e.g.:
//!
//! * /tmp/concentratord_event (single slot gateways)
//! * /tmp/concentratord_slot1_event, /tmp/concentratord_slot2_event
//!
//! New sockets are discovered periodically, so it does not matter whether
//! this daemon or Concentratord is started first.
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use prost::Message;

use crate::history::History;
use crate::proto;
use crate::state::{self, State};

const SOCKET_PREFIX: &str = "concentratord";
const SOCKET_SUFFIX: &str = "_event";
const RESCAN_INTERVAL: Duration = Duration::from_secs(30);
const POLL_TIMEOUT_MS: i64 = 1000;
const HISTORY_WRITE_INTERVAL: Duration = Duration::from_secs(30);

struct Instance {
    name: String,
    socket: zmq::Socket,
    state: State,
    history: History,
    history_written: Instant,
}

pub fn run(socket_dir: &Path, state_dir: &Path) -> Result<()> {
    fs::create_dir_all(state_dir)
        .with_context(|| format!("Create state directory: {}", state_dir.display()))?;

    let ctx = zmq::Context::new();
    let mut instances: Vec<Instance> = Vec::new();
    let mut last_scan: Option<Instant> = None;

    loop {
        if last_scan.is_none_or(|v| v.elapsed() >= RESCAN_INTERVAL) {
            last_scan = Some(Instant::now());

            for (name, path) in discover(socket_dir)? {
                if instances.iter().any(|v| v.name == name) {
                    continue;
                }

                let url = format!("ipc://{}", path.display());
                eprintln!(
                    "Subscribing to Concentratord events, instance: {}, url: {}",
                    name, url
                );

                let socket = ctx.socket(zmq::SUB)?;
                socket.connect(&url)?;
                socket.set_subscribe(b"")?;

                // Keep the history when the daemon is restarted.
                let history =
                    History::load(&state::history_path(state_dir, &name)).unwrap_or_default();

                instances.push(Instance {
                    name,
                    socket,
                    state: State::default(),
                    history,
                    history_written: Instant::now(),
                });
            }
        }

        if instances.is_empty() {
            std::thread::sleep(Duration::from_millis(POLL_TIMEOUT_MS as u64));
            continue;
        }

        let readable: Vec<bool> = {
            let mut items: Vec<zmq::PollItem> = instances
                .iter()
                .map(|v| v.socket.as_poll_item(zmq::POLLIN))
                .collect();
            zmq::poll(&mut items, POLL_TIMEOUT_MS)?;
            items.iter().map(|v| v.is_readable()).collect()
        };

        for (inst, readable) in instances.iter_mut().zip(readable) {
            if !readable {
                continue;
            }

            while let Ok(b) = inst.socket.recv_bytes(zmq::DONTWAIT) {
                if let Err(e) = handle_event(inst, &b, state_dir) {
                    eprintln!(
                        "Handle event error, instance: {}, error: {:#}",
                        inst.name, e
                    );
                }
            }
        }

        for inst in instances.iter_mut() {
            if inst.history_written.elapsed() >= HISTORY_WRITE_INTERVAL
                && let Err(e) = write_history(inst, state_dir)
            {
                eprintln!(
                    "Write history error, instance: {}, error: {:#}",
                    inst.name, e
                );
            }
        }
    }
}

fn write_history(inst: &mut Instance, state_dir: &Path) -> Result<()> {
    inst.history_written = Instant::now();
    inst.history.update_devices(state::now());
    inst.history
        .write(&state::history_path(state_dir, &inst.name))
}

fn handle_event(inst: &mut Instance, b: &[u8], state_dir: &Path) -> Result<()> {
    let event = proto::Event::decode(b).context("Decode event")?;

    match event.event {
        Some(proto::event::Event::GatewayStats(stats)) => {
            inst.state.update(&stats);
            inst.state
                .write(&state_dir.join(&inst.name))
                .context("Write state")?;
            inst.history.add_stats(&stats, state::now());
            write_history(inst, state_dir).context("Write history")?;
        }
        Some(proto::event::Event::UplinkFrame(frame)) => {
            inst.history.add_uplink(&frame, state::now());
        }
        None => {}
    }

    Ok(())
}

/// Returns the (instance name, socket path) of all Concentratord event
/// sockets in the given directory.
fn discover(socket_dir: &Path) -> Result<Vec<(String, PathBuf)>> {
    let mut out: Vec<(String, PathBuf)> = fs::read_dir(socket_dir)?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let file_name = e.file_name().into_string().ok()?;
            let name = instance_name(&file_name)?;
            Some((name, e.path()))
        })
        .collect();
    out.sort();
    Ok(out)
}

/// concentratord_event -> concentratord
/// concentratord_slot1_event -> slot1
pub fn instance_name(file_name: &str) -> Option<String> {
    let middle = file_name
        .strip_prefix(SOCKET_PREFIX)?
        .strip_suffix(SOCKET_SUFFIX)?;

    if middle.is_empty() {
        return Some(SOCKET_PREFIX.to_string());
    }

    let name = middle.strip_prefix('_')?;
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }

    Some(name.to_string())
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn test_instance_name() {
        assert_eq!(
            Some("concentratord".into()),
            instance_name("concentratord_event")
        );
        assert_eq!(
            Some("slot1".into()),
            instance_name("concentratord_slot1_event")
        );
        assert_eq!(
            Some("slot2".into()),
            instance_name("concentratord_slot2_event")
        );
        assert_eq!(None, instance_name("concentratord_command"));
        assert_eq!(None, instance_name("concentratord_slot1_command"));
        assert_eq!(None, instance_name("gateway_relay_event"));
        assert_eq!(None, instance_name("concentratord__event"));
        assert_eq!(None, instance_name("concentratordx_event"));
    }

    #[test]
    fn test_daemon_end_to_end() {
        // IPC socket paths are limited to ~100 chars, so don't use TMPDIR.
        let base = PathBuf::from(format!("/tmp/lorawan-stats-test-{}", std::process::id()));
        let socket_dir = base.join("sockets");
        let state_dir = base.join("state");
        fs::create_dir_all(&socket_dir).unwrap();

        // Fake Concentratord publisher.
        let ctx = zmq::Context::new();
        let publisher = ctx.socket(zmq::PUB).unwrap();
        publisher
            .bind(&format!(
                "ipc://{}",
                socket_dir.join("concentratord_slot1_event").display()
            ))
            .unwrap();

        {
            let (socket_dir, state_dir) = (socket_dir.clone(), state_dir.clone());
            std::thread::spawn(move || run(&socket_dir, &state_dir).unwrap());
        }

        let event = proto::Event {
            event: Some(proto::event::Event::GatewayStats(proto::GatewayStats {
                gateway_id: "0102030405060708".into(),
                rx_packets_received_ok: 4,
                tx_packets_emitted: 1,
                metadata: [
                    ("active_devices_1h", "2"),
                    ("active_devices_24h", "5"),
                    ("rx_airtime_ms_total", "185"),
                    ("tx_airtime_ms_total", "62"),
                ]
                .into_iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
                ..Default::default()
            })),
        };

        // PUB/SUB drops messages until the subscriber is connected, so keep
        // publishing until the state file appears.
        let state_file = state_dir.join("slot1");
        let start = Instant::now();
        while !state_file.exists() {
            assert!(start.elapsed() < Duration::from_secs(10), "no state file");
            publisher.send(event.encode_to_vec(), 0).unwrap();
            std::thread::sleep(Duration::from_millis(100));
        }

        let s = State::from_kv(&fs::read_to_string(&state_file).unwrap());
        assert_eq!("0102030405060708", s.gateway_id);
        assert_eq!(Some(2), s.active_devices_1h);
        assert_eq!(Some(5), s.active_devices_24h);
        assert_eq!(Some(185), s.rx_airtime_ms_total);
        assert_eq!(Some(62), s.tx_airtime_ms_total);
        assert!(s.rx_packets_total >= 4);

        // Uplinks are added to the history, which is written on every stats
        // event.
        let mut phy = vec![0x40, 4, 3, 2, 1];
        phy.extend_from_slice(&[0; 8]);
        let uplink = proto::Event {
            event: Some(proto::event::Event::UplinkFrame(proto::UplinkFrame {
                phy_payload: phy,
                tx_info: Some(proto::UplinkTxInfo {
                    frequency: 916_800_000,
                    modulation: Some(proto::Modulation {
                        parameters: Some(proto::modulation::Parameters::Lora(
                            proto::LoraModulationInfo {
                                bandwidth: 125000,
                                spreading_factor: 7,
                                code_rate: 1,
                                preamble: 0,
                            },
                        )),
                    }),
                }),
                rx_info: Some(proto::UplinkRxInfo {
                    rssi: -90,
                    snr: 7.5,
                    crc_status: 2,
                }),
            })),
        };
        publisher.send(uplink.encode_to_vec(), 0).unwrap();
        publisher.send(event.encode_to_vec(), 0).unwrap();

        let history_file = state::history_path(&state_dir, "slot1");
        let start = Instant::now();
        loop {
            assert!(start.elapsed() < Duration::from_secs(10), "no history");
            if let Some(h) = History::load(&history_file)
                && h.active_devices == 1
            {
                let up = &h.buckets.back().unwrap().up["SF7BW125"];
                assert_eq!(1, up.p);
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }

        // History files are not listed as instances.
        assert_eq!(vec!["slot1".to_string()], state::instances(&state_dir));

        let _ = fs::remove_dir_all(&base);
    }
}
