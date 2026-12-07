//! Minimal subset of the ChirpStack gw.proto messages, needed to decode the
//! Concentratord events. Using hand-written prost structs (instead of the
//! full chirpstack_api crate) keeps the binary small. Unknown fields are
//! ignored by prost.
use std::collections::HashMap;

#[derive(Clone, PartialEq, prost::Message)]
pub struct Event {
    #[prost(oneof = "event::Event", tags = "1, 2")]
    pub event: Option<event::Event>,
}

pub mod event {
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Event {
        #[prost(message, tag = "1")]
        UplinkFrame(super::UplinkFrame),

        #[prost(message, tag = "2")]
        GatewayStats(super::GatewayStats),
    }
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct UplinkFrame {
    #[prost(bytes = "vec", tag = "1")]
    pub phy_payload: Vec<u8>,

    #[prost(message, optional, tag = "4")]
    pub tx_info: Option<UplinkTxInfo>,

    #[prost(message, optional, tag = "5")]
    pub rx_info: Option<UplinkRxInfo>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct UplinkTxInfo {
    #[prost(uint32, tag = "1")]
    pub frequency: u32,

    #[prost(message, optional, tag = "2")]
    pub modulation: Option<Modulation>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct UplinkRxInfo {
    #[prost(int32, tag = "6")]
    pub rssi: i32,

    #[prost(float, tag = "7")]
    pub snr: f32,

    /// gw.CRCStatus: 0 = no CRC, 1 = bad CRC, 2 = CRC OK.
    #[prost(int32, tag = "16")]
    pub crc_status: i32,
}

pub const CRC_STATUS_BAD_CRC: i32 = 1;

#[derive(Clone, PartialEq, prost::Message)]
pub struct Modulation {
    #[prost(oneof = "modulation::Parameters", tags = "3, 4, 5")]
    pub parameters: Option<modulation::Parameters>,
}

pub mod modulation {
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Parameters {
        #[prost(message, tag = "3")]
        Lora(super::LoraModulationInfo),

        #[prost(message, tag = "4")]
        Fsk(super::FskModulationInfo),

        #[prost(message, tag = "5")]
        LrFhss(super::LrFhssModulationInfo),
    }
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct LoraModulationInfo {
    #[prost(uint32, tag = "1")]
    pub bandwidth: u32,

    #[prost(uint32, tag = "2")]
    pub spreading_factor: u32,

    /// gw.CodeRate: 1..4 = 4/5..4/8, 10..12 = LI 4/5, LI 4/6, LI 4/8.
    #[prost(int32, tag = "5")]
    pub code_rate: i32,

    #[prost(uint32, tag = "6")]
    pub preamble: u32,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct FskModulationInfo {
    #[prost(uint32, tag = "2")]
    pub datarate: u32,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct LrFhssModulationInfo {}

#[derive(Clone, PartialEq, prost::Message)]
pub struct PerModulationCount {
    #[prost(message, optional, tag = "1")]
    pub modulation: Option<Modulation>,

    #[prost(uint32, tag = "2")]
    pub count: u32,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct GatewayStats {
    #[prost(uint32, tag = "5")]
    pub rx_packets_received: u32,

    #[prost(uint32, tag = "6")]
    pub rx_packets_received_ok: u32,

    #[prost(uint32, tag = "7")]
    pub tx_packets_received: u32,

    #[prost(uint32, tag = "8")]
    pub tx_packets_emitted: u32,

    #[prost(map = "string, string", tag = "10")]
    pub metadata: HashMap<String, String>,

    #[prost(message, repeated, tag = "14")]
    pub tx_packets_per_modulation: Vec<PerModulationCount>,

    #[prost(string, tag = "17")]
    pub gateway_id: String,
}

impl Modulation {
    /// Short label used as series key, e.g. SF7BW125, FSK50, LR-FHSS.
    pub fn key(&self) -> Option<String> {
        match self.parameters.as_ref()? {
            modulation::Parameters::Lora(v) => {
                Some(format!("SF{}BW{}", v.spreading_factor, v.bandwidth / 1000))
            }
            modulation::Parameters::Fsk(v) => Some(format!("FSK{}", v.datarate / 1000)),
            modulation::Parameters::LrFhss(_) => Some("LR-FHSS".into()),
        }
    }
}
