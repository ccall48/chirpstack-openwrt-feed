//! Per-minute traffic history (last 24 hours) of a Concentratord instance,
//! used by the LuCI LoRaWAN dashboard:
//!
//! * uplink / downlink packets and airtime per modulation (data-rate)
//! * uplink airtime per channel (frequency)
//! * uplink SNR and RSSI histograms
//! * active / busy end devices
//!
//! The history is kept in memory by the daemon and written to
//! `<state_dir>/<instance>.history.json`, from which it is read (and
//! down-sampled) by the rpcd plugin.
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs;
use std::io::Write;
use std::path::Path;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::airtime;
use crate::proto::{CRC_STATUS_BAD_CRC, GatewayStats, UplinkFrame};

pub const BUCKET_SECS: u64 = 60;
pub const RETENTION_SECS: u64 = 24 * 60 * 60;

/// Devices that sent an uplink within this period are active.
const ACTIVE_SECS: u64 = 60 * 60;
/// Devices that sent at least BUSY_MIN_UPLINKS uplinks within this period
/// (on average one per minute) are busy.
const BUSY_WINDOW_SECS: u64 = 10 * 60;
const BUSY_MIN_UPLINKS: usize = 10;
/// Upper bound of tracked devices, to bound memory usage.
const DEVICES_MAX: usize = 100_000;

/// Payload size (bytes) used to estimate the relative downlink airtime per
/// modulation. Only used for weighting, see add_stats.
const DOWNLINK_EST_SIZE: usize = 20;

/// Upper bounds of the SNR (dB) and RSSI (dBm) histogram bins. A last bin
/// is added for values above the last bound.
pub const SNR_BOUNDS: [f32; 7] = [-15.0, -10.0, -5.0, 0.0, 5.0, 10.0, 15.0];
pub const RSSI_BOUNDS: [i32; 6] = [-140, -120, -100, -80, -60, -40];

#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Counter {
    /// Packets.
    pub p: u32,
    /// Airtime (ms).
    pub a: f64,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bucket {
    /// Unix timestamp of the start of the bucket.
    pub ts: u64,
    /// Uplinks per modulation.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub up: BTreeMap<String, Counter>,
    /// Downlinks per modulation.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub down: BTreeMap<String, Counter>,
    /// Uplink airtime (ms) per frequency (Hz).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub chan: BTreeMap<u32, f64>,
    #[serde(default)]
    pub snr: [u32; SNR_BOUNDS.len() + 1],
    #[serde(default)]
    pub rssi: [u32; RSSI_BOUNDS.len() + 1],
}

#[derive(Debug, Default)]
struct Device {
    last_seen: u64,
    /// Uplink timestamps within the busy window (at most BUSY_MIN_UPLINKS).
    recent: VecDeque<u64>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct History {
    pub updated_at: u64,
    pub active_devices: u64,
    pub busy_devices: u64,
    pub active_devices_24h: u64,
    pub buckets: VecDeque<Bucket>,

    #[serde(skip)]
    devices: HashMap<u32, Device>,
    #[serde(skip)]
    last_tx_airtime_ms: Option<u64>,
}

impl History {
    pub fn load(path: &Path) -> Option<History> {
        let b = fs::read(path).ok()?;
        serde_json::from_slice(&b).ok()
    }

    pub fn write(&self, path: &Path) -> Result<()> {
        let tmp = path.with_extension("tmp");
        {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(&serde_json::to_vec(self)?)?;
        }
        fs::rename(&tmp, path)?;
        Ok(())
    }

    fn bucket(&mut self, now: u64) -> &mut Bucket {
        let ts = now - now % BUCKET_SECS;

        // Clock jumped backwards (e.g. NTP sync after boot): start over.
        if self.buckets.back().is_some_and(|b| b.ts > ts) {
            self.buckets.clear();
        }
        if self.buckets.back().is_none_or(|b| b.ts != ts) {
            self.buckets.push_back(Bucket {
                ts,
                ..Default::default()
            });
        }
        while self
            .buckets
            .front()
            .is_some_and(|b| b.ts + RETENTION_SECS <= ts)
        {
            self.buckets.pop_front();
        }

        self.buckets.back_mut().unwrap()
    }

    pub fn add_uplink(&mut self, frame: &UplinkFrame, now: u64) {
        let (Some(tx_info), Some(rx_info)) = (&frame.tx_info, &frame.rx_info) else {
            return;
        };
        if rx_info.crc_status == CRC_STATUS_BAD_CRC {
            return;
        }
        let Some(modulation) = &tx_info.modulation else {
            return;
        };
        let Some(key) = modulation.key() else {
            return;
        };
        let toa_ms =
            airtime::time_on_air(modulation, frame.phy_payload.len()).unwrap_or(0.0) * 1000.0;

        let b = self.bucket(now);
        let c = b.up.entry(key).or_default();
        c.p += 1;
        c.a += toa_ms;
        *b.chan.entry(tx_info.frequency).or_default() += toa_ms;
        b.snr[SNR_BOUNDS
            .iter()
            .position(|v| rx_info.snr <= *v)
            .unwrap_or(SNR_BOUNDS.len())] += 1;
        b.rssi[RSSI_BOUNDS
            .iter()
            .position(|v| rx_info.rssi <= *v)
            .unwrap_or(RSSI_BOUNDS.len())] += 1;

        if let Some(dev_addr) = dev_addr(&frame.phy_payload) {
            if self.devices.len() >= DEVICES_MAX && !self.devices.contains_key(&dev_addr) {
                return;
            }
            let d = self.devices.entry(dev_addr).or_default();
            d.last_seen = now;
            d.recent.push_back(now);
            while d.recent.len() > BUSY_MIN_UPLINKS {
                d.recent.pop_front();
            }
        }
    }

    /// Adds the downlinks of a stats interval. Concentratord reports the
    /// number of emitted downlinks per modulation and (when patched) the
    /// total downlink airtime. The airtime delta is divided over the
    /// modulations, weighted by an estimated time-on-air. This is exact
    /// when all downlinks within the interval use the same modulation (the
    /// common case). Without the airtime metadata, the estimate is used.
    pub fn add_stats(&mut self, stats: &GatewayStats, now: u64) {
        let total: Option<u64> = stats
            .metadata
            .get("tx_airtime_ms_total")
            .and_then(|v| v.parse().ok());
        let delta = match (self.last_tx_airtime_ms, total) {
            (Some(prev), Some(t)) if t >= prev => Some((t - prev) as f64),
            // Concentratord restarted.
            (Some(_), Some(t)) => Some(t as f64),
            _ => None,
        };
        self.last_tx_airtime_ms = total;

        let items: Vec<(String, u32, f64)> = stats
            .tx_packets_per_modulation
            .iter()
            .filter(|v| v.count > 0)
            .filter_map(|v| {
                let m = v.modulation.as_ref()?;
                let est = airtime::time_on_air(m, DOWNLINK_EST_SIZE).unwrap_or(0.0) * 1000.0;
                Some((m.key()?, v.count, est * v.count as f64))
            })
            .collect();
        if items.is_empty() {
            return;
        }

        let est_total: f64 = items.iter().map(|v| v.2).sum();
        let b = self.bucket(now);
        for (key, count, est) in items {
            let a = match delta {
                Some(d) if est_total > 0.0 => d * est / est_total,
                _ => est,
            };
            let c = b.down.entry(key).or_default();
            c.p += count;
            c.a += a;
        }
    }

    /// Prunes the device list and updates the device counters.
    pub fn update_devices(&mut self, now: u64) {
        self.devices
            .retain(|_, d| d.last_seen + RETENTION_SECS > now);
        self.active_devices_24h = self.devices.len() as u64;
        self.active_devices = self
            .devices
            .values()
            .filter(|d| d.last_seen + ACTIVE_SECS > now)
            .count() as u64;
        self.busy_devices = self
            .devices
            .values()
            .filter(|d| {
                d.recent.len() >= BUSY_MIN_UPLINKS
                    && d.recent.front().is_some_and(|t| t + BUSY_WINDOW_SECS > now)
            })
            .count() as u64;
        self.updated_at = now;
    }

    /// Returns the history of the last `span` seconds, down-sampled to at
    /// most `max_points` points per series.
    pub fn query(&self, now: u64, span: u64, max_points: u64) -> Value {
        let span = span.clamp(BUCKET_SECS, RETENTION_SECS);
        let max_points = max_points.clamp(1, 1440);
        let step = [1, 2, 5, 10, 15, 30, 60]
            .into_iter()
            .map(|v| v * BUCKET_SECS)
            .find(|v| span.div_ceil(*v) <= max_points)
            .unwrap_or(60 * BUCKET_SECS);
        let points = span.div_ceil(step);
        let end = now - now % step;
        let start = end - (points - 1) * step;

        let mut up: BTreeMap<&str, (Vec<u32>, Vec<f64>)> = BTreeMap::new();
        let mut down: BTreeMap<&str, (Vec<u32>, Vec<f64>)> = BTreeMap::new();
        let mut chan: BTreeMap<u32, Vec<f64>> = BTreeMap::new();
        let mut snr = [0u32; SNR_BOUNDS.len() + 1];
        let mut rssi = [0u32; RSSI_BOUNDS.len() + 1];
        let n = points as usize;

        for b in self.buckets.iter().filter(|b| b.ts >= start && b.ts <= now) {
            let i = ((b.ts - start) / step) as usize;
            if i >= n {
                continue;
            }
            for (series, counters) in [(&mut up, &b.up), (&mut down, &b.down)] {
                for (k, c) in counters {
                    let s = series
                        .entry(k.as_str())
                        .or_insert_with(|| (vec![0; n], vec![0.0; n]));
                    s.0[i] += c.p;
                    s.1[i] += c.a;
                }
            }
            for (f, a) in &b.chan {
                chan.entry(*f).or_insert_with(|| vec![0.0; n])[i] += a;
            }
            for (t, v) in snr.iter_mut().zip(b.snr) {
                *t += v;
            }
            for (t, v) in rssi.iter_mut().zip(b.rssi) {
                *t += v;
            }
        }

        let round = |v: Vec<f64>| -> Vec<f64> {
            v.into_iter().map(|v| (v * 10.0).round() / 10.0).collect()
        };
        let series = |m: BTreeMap<&str, (Vec<u32>, Vec<f64>)>| -> Value {
            m.into_iter()
                .map(|(k, (p, a))| (k.to_string(), json!({"packets": p, "airtime": round(a)})))
                .collect::<serde_json::Map<_, _>>()
                .into()
        };

        json!({
            "updated_at": self.updated_at,
            "active_devices": self.active_devices,
            "busy_devices": self.busy_devices,
            "active_devices_24h": self.active_devices_24h,
            "start": start,
            "step": step,
            "points": points,
            "up": series(up),
            "down": series(down),
            "channels": chan
                .into_iter()
                .map(|(f, a)| (f.to_string(), Value::from(round(a))))
                .collect::<serde_json::Map<_, _>>(),
            "snr_bounds": SNR_BOUNDS,
            "snr": snr,
            "rssi_bounds": RSSI_BOUNDS,
            "rssi": rssi,
        })
    }
}

/// Returns the DevAddr of a LoRaWAN 1.x (un)confirmed data uplink.
pub fn dev_addr(phy_payload: &[u8]) -> Option<u32> {
    let mhdr = *phy_payload.first()?;
    let mtype = mhdr >> 5;
    if (mtype != 0b010 && mtype != 0b100) || mhdr & 0b11 != 0 || phy_payload.len() < 12 {
        return None;
    }
    Some(u32::from_le_bytes(phy_payload[1..5].try_into().ok()?))
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::proto::*;

    fn lora(sf: u32, bw: u32) -> Modulation {
        Modulation {
            parameters: Some(modulation::Parameters::Lora(LoraModulationInfo {
                bandwidth: bw,
                spreading_factor: sf,
                code_rate: 1,
                preamble: 0,
            })),
        }
    }

    fn uplink(dev_addr: u32, freq: u32, sf: u32, rssi: i32, snr: f32) -> UplinkFrame {
        let mut phy = vec![0x40];
        phy.extend_from_slice(&dev_addr.to_le_bytes());
        phy.extend_from_slice(&[0; 8]); // FCtrl, FCnt, FPort, MIC (13 bytes total)
        UplinkFrame {
            phy_payload: phy,
            tx_info: Some(UplinkTxInfo {
                frequency: freq,
                modulation: Some(lora(sf, 125000)),
            }),
            rx_info: Some(UplinkRxInfo {
                rssi,
                snr,
                crc_status: 2,
            }),
        }
    }

    #[test]
    fn test_dev_addr() {
        assert_eq!(
            Some(0x01020304),
            dev_addr(&[0x40, 4, 3, 2, 1, 0, 0, 0, 0, 0, 0, 0, 0])
        );
        assert_eq!(
            Some(0x01020304),
            dev_addr(&[0x80, 4, 3, 2, 1, 0, 0, 0, 0, 0, 0, 0, 0])
        );
        // Join-request, downlink, too short.
        assert_eq!(None, dev_addr(&[0x00; 23]));
        assert_eq!(None, dev_addr(&[0x60, 4, 3, 2, 1, 0, 0, 0, 0, 0, 0, 0]));
        assert_eq!(None, dev_addr(&[0x40, 4, 3, 2, 1]));
    }

    #[test]
    fn test_uplinks_and_devices() {
        let mut h = History::default();
        let t0 = 1_800_000_000; // multiple of 3600

        // Device 1: one uplink per minute for 10 minutes (busy).
        for i in 0..10 {
            h.add_uplink(&uplink(1, 916_800_000, 7, -90, 7.5), t0 + i * 60);
        }
        // Device 2: one uplink.
        h.add_uplink(&uplink(2, 917_000_000, 12, -125, -16.0), t0 + 590);
        // Bad CRC: ignored.
        let mut bad = uplink(3, 917_000_000, 7, -90, 0.0);
        bad.rx_info.as_mut().unwrap().crc_status = CRC_STATUS_BAD_CRC;
        h.add_uplink(&bad, t0 + 590);

        h.update_devices(t0 + 595);
        assert_eq!(2, h.active_devices);
        assert_eq!(1, h.busy_devices);

        // Busy window passed, still active.
        h.update_devices(t0 + 1200);
        assert_eq!(2, h.active_devices);
        assert_eq!(0, h.busy_devices);

        h.update_devices(t0 + 590 + 3600);
        assert_eq!(0, h.active_devices);
        assert_eq!(2, h.active_devices_24h);

        let q = h.query(t0 + 599, 600, 100);
        assert_eq!(60, q["step"]);
        assert_eq!(10, q["points"]);
        assert_eq!(t0, q["start"]);
        assert_eq!(1, q["up"]["SF7BW125"]["packets"][0]);
        assert_eq!(46.3, q["up"]["SF7BW125"]["airtime"][0]);
        assert_eq!(1, q["up"]["SF12BW125"]["packets"][9]);
        assert_eq!(1155.1, q["channels"]["917000000"][9]);
        // SNR 7.5 (<= 10) x10, -16 (<= -15) x1.
        assert_eq!(json!([1, 0, 0, 0, 0, 10, 0, 0]), q["snr"]);
        // RSSI -90 (<= -80) x10, -125 (<= -120) x1.
        assert_eq!(json!([0, 1, 0, 10, 0, 0, 0]), q["rssi"]);

        // Down-sampled to 5 minute steps.
        let q = h.query(t0 + 599, 600, 2);
        assert_eq!(300, q["step"]);
        assert_eq!(json!([5, 5]), q["up"]["SF7BW125"]["packets"]);

        // Old buckets are pruned.
        h.add_uplink(
            &uplink(1, 916_800_000, 7, -90, 7.5),
            t0 + RETENTION_SECS + 600,
        );
        assert_eq!(1, h.buckets.len());
    }

    #[test]
    fn test_downlinks() {
        let mut h = History::default();
        let t0 = 1_800_000_000;
        let stats = |total: u64, counts: &[(u32, u32)]| GatewayStats {
            metadata: [("tx_airtime_ms_total".to_string(), total.to_string())].into(),
            tx_packets_per_modulation: counts
                .iter()
                .map(|(sf, c)| PerModulationCount {
                    modulation: Some(Modulation {
                        parameters: Some(modulation::Parameters::Lora(LoraModulationInfo {
                            bandwidth: 500000,
                            spreading_factor: *sf,
                            code_rate: 1,
                            preamble: 0,
                        })),
                    }),
                    count: *c,
                })
                .collect(),
            ..Default::default()
        };

        // First interval: no previous total, estimated airtime.
        h.add_stats(&stats(100, &[(10, 1)]), t0);
        // Second interval: 30 ms over one modulation.
        h.add_stats(&stats(130, &[(12, 1)]), t0 + 30);
        // Third: 300 ms over two modulations, weighted by estimated ToA.
        h.add_stats(&stats(430, &[(12, 1), (7, 1)]), t0 + 120);

        let down = &h.buckets.back().unwrap().down;
        let sf12 = down["SF12BW500"];
        let sf7 = down["SF7BW500"];
        assert_eq!(1, sf12.p);
        assert_eq!(1, sf7.p);
        assert!((sf12.a + sf7.a - 300.0).abs() < 1e-6);
        assert!(sf12.a > 10.0 * sf7.a);

        let first = &h.buckets.front().unwrap().down;
        assert_eq!(30.0, first["SF12BW500"].a);
        assert!(first["SF10BW500"].a > 0.0);
    }

    #[test]
    fn test_roundtrip() {
        let mut h = History::default();
        h.add_uplink(&uplink(1, 916_800_000, 7, -90, 7.5), 1_800_000_000);
        h.update_devices(1_800_000_000);

        let dir = std::env::temp_dir().join(format!("lorawan-history-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("concentratord.history.json");
        h.write(&path).unwrap();
        let h2 = History::load(&path).unwrap();
        assert_eq!(h.buckets, h2.buckets);
        assert_eq!(1, h2.active_devices);
        let _ = fs::remove_dir_all(&dir);
    }
}
