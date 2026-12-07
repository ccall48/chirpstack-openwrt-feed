//! Uplink time-on-air, computed from the modulation parameters and the
//! PHYPayload size. Same formulas as the Concentratord patch
//! (libconcentratord/src/airtime.rs), ported from the Semtech HALs:
//!
//! * LoRa (sub-GHz): sx1302_hal `lora_packet_time_on_air`, with low data-rate
//!   optimization when the symbol time >= 16 ms.
//! * LoRa (2.4 GHz): gateway_2g4_hal `lgw_time_on_air`.
//! * FSK: sx1302_hal `lgw_time_on_air`.
use crate::proto::{Modulation, modulation::Parameters};

const LORA_PREAMBLE: u32 = 8;
const FSK_PREAMBLE: u32 = 5;
const FSK_SYNC_WORD: u32 = 3;
const BW_2G4: [u32; 4] = [203000, 406000, 812000, 1625000];

/// Time-on-air in seconds of a frame with the given modulation and
/// PHYPayload size (bytes). LoRaWAN frames always use an explicit header and
/// a payload CRC.
pub fn time_on_air(modulation: &Modulation, size: usize) -> Option<f64> {
    match modulation.parameters.as_ref()? {
        Parameters::Lora(v) => {
            let preamble = match v.preamble {
                0 if v.spreading_factor <= 6 => 12,
                0 => LORA_PREAMBLE,
                p => p,
            };
            if BW_2G4.contains(&v.bandwidth) {
                lora_2g4(v.bandwidth, v.spreading_factor, v.code_rate, preamble, size)
            } else {
                lora(v.bandwidth, v.spreading_factor, v.code_rate, preamble, size)
            }
        }
        Parameters::Fsk(v) => {
            if v.datarate == 0 {
                return None;
            }
            let bytes = FSK_PREAMBLE + FSK_SYNC_WORD + 1 + size as u32 + 2;
            Some(8.0 * bytes as f64 / v.datarate as f64)
        }
        Parameters::LrFhss(_) => None,
    }
}

fn lora(bw: u32, sf: u32, code_rate: i32, preamble: u32, size: usize) -> Option<f64> {
    if bw == 0 || !(5..=12).contains(&sf) {
        return None;
    }
    let cr = match code_rate {
        0 | 1 => 1.0,
        2 => 2.0,
        3 => 3.0,
        4 => 4.0,
        _ => return None,
    };

    let sf_f = sf as f64;
    let t_sym = (1u64 << sf) as f64 / bw as f64;
    let de = if t_sym >= 0.016 { 1.0 } else { 0.0 };
    let sf_ge_7 = sf >= 7;

    // CRC = 16 bits, explicit header (H = 1).
    let n_payload =
        ((8.0 * size as f64 + 16.0 - 4.0 * sf_f + if sf_ge_7 { 8.0 } else { 0.0 } + 20.0).max(0.0)
            / (4.0 * (sf_f - 2.0 * de)))
            .ceil()
            * (cr + 4.0);

    let n_symbols = preamble as f64 + if sf_ge_7 { 4.25 } else { 6.25 } + 8.0 + n_payload;
    Some(n_symbols * t_sym)
}

fn lora_2g4(bw: u32, sf: u32, code_rate: i32, preamble: u32, size: usize) -> Option<f64> {
    if !(5..=12).contains(&sf) {
        return None;
    }
    // HAL coderate values: 1..4 = 4/5..4/8, 5..7 = LI 4/5, LI 4/6, LI 4/8.
    let cr: u32 = match code_rate {
        0 | 1 => 1,
        2 => 2,
        3 => 3,
        4 => 4,
        10 => 5,
        11 => 6,
        12 => 7,
        _ => return None,
    };

    let fine_synch = sf <= 6;
    let long_interleaving = cr > 4;
    let bw_khz = (bw / 1000) as f64;
    let sym_period_ms = (1u64 << sf) as f64 / bw_khz;
    let fec_rate = if long_interleaving {
        4.0 / (cr + if cr == 7 { 1 } else { 0 }) as f64
    } else {
        4.0 / (4 + cr) as f64
    };

    let total_bytes = size as f64 + 2.0;
    let bits_symbol = sf as f64 - if sf >= 11 { 2.0 } else { 0.0 };
    let mut infobits_header = sf as f64 * 4.0 + if fine_synch { 8.0 } else { 0.0 } - 8.0 - 20.0;

    let n_sym_data = if !long_interleaving {
        let infobits_payload = (8.0 * total_bytes - infobits_header).max(0.0);
        8.0 + (infobits_payload / 4.0 / bits_symbol).ceil() * (cr + 4) as f64
    } else {
        if infobits_header < 8.0 * total_bytes {
            infobits_header = infobits_header.min(8.0 * size as f64);
        }
        let infobits_payload = (8.0 * total_bytes - infobits_header).max(0.0);
        8.0 + (infobits_payload / fec_rate / bits_symbol).ceil()
    };

    let n_sym_preamble = preamble as f64 + 4.25 + if fine_synch { 2.0 } else { 0.0 };
    Some((n_sym_preamble + n_sym_data) * sym_period_ms / 1000.0)
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::proto::{FskModulationInfo, LoraModulationInfo};

    fn lora_mod(sf: u32, bw: u32) -> Modulation {
        Modulation {
            parameters: Some(Parameters::Lora(LoraModulationInfo {
                bandwidth: bw,
                spreading_factor: sf,
                code_rate: 1,
                preamble: 0,
            })),
        }
    }

    fn ms(m: &Modulation, size: usize) -> f64 {
        (time_on_air(m, size).unwrap() * 1e6).round() / 1e3
    }

    #[test]
    fn test_lora() {
        // Same reference values as the Concentratord patch.
        assert_eq!(46.336, ms(&lora_mod(7, 125000), 13));
        assert_eq!(164.864, ms(&lora_mod(9, 125000), 13));
        assert_eq!(288.768, ms(&lora_mod(10, 125000), 13));
        assert_eq!(577.536, ms(&lora_mod(11, 125000), 13));
        assert_eq!(1155.072, ms(&lora_mod(12, 125000), 13));
        assert_eq!(2465.792, ms(&lora_mod(12, 125000), 51));
        assert_eq!(20.608, ms(&lora_mod(8, 500000), 13));
        assert_eq!(577.536, ms(&lora_mod(12, 250000), 13));
    }

    #[test]
    fn test_fsk() {
        let m = Modulation {
            parameters: Some(Parameters::Fsk(FskModulationInfo { datarate: 50000 })),
        };
        // (5 + 3 + 1 + 13 + 2) bytes * 8 / 50000 = 3.84 ms
        assert_eq!(3.84, ms(&m, 13));
    }
}
