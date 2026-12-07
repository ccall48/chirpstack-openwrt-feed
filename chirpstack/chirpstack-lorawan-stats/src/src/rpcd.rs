//! rpcd exec plugin, exposing the `lorawan-stats` ubus object to the LuCI
//! dashboard (/usr/libexec/rpcd/lorawan-stats calls `rpcd list` and
//! `rpcd call <method>` with the arguments as JSON on stdin).
//!
//! Methods:
//!
//! * get {instance, span}: current counters and the history of the last
//!   `span` seconds of the given instance (default: the first instance).
use std::fs;
use std::io::Read;
use std::path::Path;

use anyhow::Result;
use serde_json::{Value, json};

use crate::history::History;
use crate::state::{self, State};

const DEFAULT_SPAN: u64 = 2 * 60 * 60;
const MAX_POINTS: u64 = 240;

pub fn run(args: &[String], state_dir: &Path) -> Result<()> {
    let args: Vec<&str> = args.iter().map(|v| v.as_str()).collect();
    match args.as_slice() {
        ["list"] => println!("{}", json!({"get": {"instance": "str", "span": 32}})),
        ["call", "get"] => {
            let mut input = String::new();
            std::io::stdin().read_to_string(&mut input)?;
            let input: Value = serde_json::from_str(&input).unwrap_or_default();
            println!(
                "{}",
                get(
                    state_dir,
                    input["instance"].as_str(),
                    input["span"].as_u64().unwrap_or(DEFAULT_SPAN),
                    state::now(),
                )
            );
        }
        _ => println!("{}", json!({"error": "unknown method"})),
    }
    Ok(())
}

pub fn get(state_dir: &Path, instance: Option<&str>, span: u64, now: u64) -> Value {
    let instances = state::instances(state_dir);
    let Some(instance) = instance
        .filter(|v| instances.iter().any(|i| i == v))
        .or(instances.first().map(|v| v.as_str()))
    else {
        return json!({"instances": instances, "now": now});
    };

    let s = State::from_kv(&fs::read_to_string(state_dir.join(instance)).unwrap_or_default());
    let h = History::load(&state::history_path(state_dir, instance)).unwrap_or_default();

    let mut out = h.query(now, span, MAX_POINTS);
    let m = out.as_object_mut().unwrap();
    m.insert("instances".into(), json!(instances));
    m.insert("instance".into(), json!(instance));
    m.insert("now".into(), json!(now));
    m.insert("gateway_id".into(), json!(s.gateway_id));
    m.insert("stats_updated_at".into(), json!(s.updated_at));
    m.insert("rx_packets_total".into(), json!(s.rx_packets_total));
    m.insert("tx_packets_total".into(), json!(s.tx_packets_total));
    m.insert("rx_airtime_pct".into(), json!(s.rx_airtime_pct));
    m.insert("tx_airtime_pct".into(), json!(s.tx_airtime_pct));
    out
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn test_get() {
        let dir = std::env::temp_dir().join(format!("lorawan-rpcd-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();

        // No instances.
        let v = get(&dir, None, 3600, 1_800_000_000);
        assert_eq!(json!([]), v["instances"]);

        fs::write(dir.join("slot1"), "gateway_id=0102\nrx_packets_total=5\n").unwrap();
        fs::write(dir.join("slot2"), "gateway_id=0304\n").unwrap();
        History::default()
            .write(&state::history_path(&dir, "slot2"))
            .unwrap();

        let v = get(&dir, None, 3600, 1_800_000_000);
        assert_eq!(json!(["slot1", "slot2"]), v["instances"]);
        assert_eq!("slot1", v["instance"]);
        assert_eq!(5, v["rx_packets_total"]);
        assert_eq!(60, v["points"]);

        let v = get(&dir, Some("slot2"), 3600, 1_800_000_000);
        assert_eq!("0304", v["gateway_id"]);
        let v = get(&dir, Some("../etc"), 3600, 1_800_000_000);
        assert_eq!("slot1", v["instance"]);

        let _ = fs::remove_dir_all(&dir);
    }
}
