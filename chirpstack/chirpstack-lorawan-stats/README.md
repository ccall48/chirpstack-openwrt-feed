# chirpstack-lorawan-stats

LoRaWAN usage statistics for ChirpStack Gateway OS:

* Active devices (unique DevAddrs seen in the last hour and in the last 24
  hours) and busy devices (an average of 1 uplink every minute over the last
  10 minutes)
* Uplink and downlink airtime (time-on-air in ms, and % of wall-clock time)
* Uplink (CRC OK) and downlink (emitted) packets, per data-rate
* Uplink airtime per channel, and uplink SNR / RSSI distribution

The statistics are shown in three places:

* **ChirpStack → LoRaWAN Statistics**: a dashboard with packet / device
  counters, a channel usage heatmap, SNR / RSSI histograms and uplink /
  downlink traffic (packets and airtime per DR) over the last 1 – 24 hours.
* **Status → Statistics → Graphs → LoRaWAN**: collectd / RRD graphs (long-term
  history of active devices, airtime and packets).
* ChirpStack gateway properties (stats metadata, MQTT forwarder only).

## How it works

```
 chirpstack-concentratord (patched)
   │  GatewayStats event + usage metadata (every stats interval, default 30 s)
   │  ipc:///tmp/concentratord[_slotN]_event
   ├──────────────────────────────► chirpstack-mqtt-forwarder ──► ChirpStack
   ▼
 chirpstack-lorawan-stats daemon      (procd service, root)
   │  uplink frames + GatewayStats events
   │  writes /var/run/chirpstack-lorawan-stats/<instance>
   │         /var/run/chirpstack-lorawan-stats/<instance>.history.json
   ├──► chirpstack-lorawan-stats collectd  (collectd exec plugin, nobody)
   │      PUTVAL ... ──► collectd RRD ──► Statistics → Graphs → LoRaWAN
   └──► chirpstack-lorawan-stats rpcd      (ubus object "lorawan-stats")
          ──► ChirpStack → LoRaWAN Statistics (LuCI view)
```

### Concentratord patch

The metrics are computed in Concentratord, because it sees every uplink and
downlink. The patch is
`chirpstack-concentratord/patches/100-lorawan-usage-stats.patch`, and it:

* adds `libconcentratord/src/airtime.rs`. This calculates uplink time-on-air
  from the received modulation parameters and payload size: LoRa (sub-GHz,
  including low data-rate optimization), LoRa 2.4 GHz, and FSK. LR-FHSS
  uplinks are not counted. It also extracts the DevAddr from unconfirmed and
  confirmed data uplinks (LoRaWAN 1.x). Join requests carry no DevAddr and are
  not counted as active devices.
* records the time-on-air of every downlink emitted by the JIT queue
  (sx1301, sx1302 and 2g4), using the HAL's own time-on-air function.
* adds the following keys to the `GatewayStats.metadata` map:

| Key                    | Description                                                      |
| ---------------------- | ---------------------------------------------------------------- |
| `active_devices_1h`    | Unique DevAddrs seen in the last hour                            |
| `active_devices_24h`   | Unique DevAddrs seen in the last 24 hours (capped at 100000)     |
| `rx_airtime_ms_total`  | Total uplink time-on-air since Concentratord start (ms)          |
| `tx_airtime_ms_total`  | Total downlink time-on-air since Concentratord start (ms)        |
| `rx_airtime_pct`       | Uplink time-on-air during the last stats interval, % of interval |
| `tx_airtime_pct`       | Downlink time-on-air during the last stats interval, % of interval |

Uplink airtime is summed over all channels. On an 8-channel gateway it can
therefore exceed 100%.

All values are held in memory and reset when Concentratord restarts.

### Collector

`chirpstack-lorawan-stats` is a small Rust binary (`src/`) with three
subcommands:

* `daemon`: run by the init script. It subscribes to every
  `/tmp/concentratord*_event` socket and rescans for new sockets every 30 s.
  On each `GatewayStats` event it writes a `key=value` state file per
  instance to `/var/run/chirpstack-lorawan-stats/`. The instance name is
  `concentratord`, or `slot1` / `slot2` on multi-slot gateways.
* `collectd`: run by the collectd exec plugin. It reads the state files once
  per `COLLECTD_INTERVAL` and prints collectd `PUTVAL` lines. Data older than
  3× the interval, with a minimum of 120 s, is skipped, so the graphs show a
  gap when Concentratord is not running.
* `rpcd`: rpcd exec plugin (`/usr/libexec/rpcd/lorawan-stats`), see below.
* `print`: prints the current state files, for debugging.

The work is split into two processes because the collectd exec plugin refuses
to run commands as root, and the Concentratord IPC sockets are owned by root.

collectd values, under plugin `lorawan` (`lorawan-<instance>` for slots):

| Type / instance            | Source                                       |
| -------------------------- | -------------------------------------------- |
| `packets-rx`, `packets-tx` | `rx_packets_received_ok`, `tx_packets_emitted` (accumulated) |
| `count-active_devices_1h`  | `active_devices_1h`                          |
| `count-active_devices_24h` | `active_devices_24h`                         |
| `derive-rx_airtime`        | `rx_airtime_ms_total`                        |
| `derive-tx_airtime`        | `tx_airtime_ms_total`                        |

The airtime graph shows the derive rate (ms/s) divided by 10, which gives a
percentage.

### Dashboard history

Besides the stats events, the daemon also decodes every uplink frame
published by Concentratord (frames with a bad CRC are ignored). It keeps a
per-minute history of the last 24 hours in memory:

* uplinks per modulation: packets and airtime (time-on-air calculated from
  the modulation parameters and PHYPayload size, same formulas as the
  Concentratord patch)
* uplink airtime per frequency (channel usage heatmap)
* SNR (≤ -15, ≤ -10, … ≤ 15, > 15 dB) and RSSI (≤ -140, ≤ -120, … ≤ -40,
  > -40 dBm) histograms
* downlinks per modulation, from `tx_packets_per_modulation` of the stats
  event. The downlink airtime of the interval (`tx_airtime_ms_total` delta)
  is divided over the modulations, weighted by an estimated time-on-air. This
  is exact when all downlinks of an interval use the same modulation (the
  common case).

Active and busy devices are tracked per DevAddr (data uplinks only). The
history is written to `<instance>.history.json` every 30 seconds (and
re-loaded when the daemon restarts). It lives in RAM (`/var/run`) and starts
again after a reboot.

The `lorawan-stats` ubus object has a single method:

```sh
ubus call lorawan-stats get '{"span": 7200}'   # optional: "instance"
```

It returns the counters, the instance names and the history of the last
`span` seconds, down-sampled to at most 240 points (step of 1, 2, 5, 10, 15,
30 or 60 minutes). The dashboard maps modulations to data-rates using the
region configured in `chirpstack-concentratord` (e.g. AU915: SF12BW125 =
DR0, SF8BW500 = DR6 for uplinks and DR12 for downlinks). Unknown modulations
are shown by their modulation name.

## Installed files

| Path | Purpose |
| ---- | ------- |
| `/usr/bin/chirpstack-lorawan-stats` | Collector binary |
| `/etc/init.d/chirpstack-lorawan-stats` | procd service (`daemon`) |
| `/etc/uci-defaults/90-configure-chirpstack-lorawan-stats` | Enables `luci_statistics.collectd_exec` and adds the exec input (idempotent) |
| `/www/luci-static/resources/statistics/rrdtool/definitions/lorawan.js` | LuCI Statistics graph definition |
| `/www/luci-static/resources/view/chirpstack/lorawan-stats.js` | LoRaWAN Statistics dashboard (LuCI view) |
| `/usr/libexec/rpcd/lorawan-stats` | rpcd exec plugin (ubus object `lorawan-stats`) |
| `/usr/share/rpcd/acl.d/luci-app-chirpstack-lorawan-stats.json` | ACL: ubus `lorawan-stats.get`, uci `chirpstack-concentratord` (read) |
| `/usr/share/luci/menu.d/luci-app-chirpstack-lorawan-stats.json` | Menu entry ChirpStack → LoRaWAN Statistics |

## Requirements and limitations

* ChirpStack gateway properties only work with the **MQTT forwarder**. The UDP
  forwarder (Semtech UDP protocol) does not carry the stats metadata. The LuCI
  graphs work with either forwarder.
* The active / busy device counts count DevAddrs, not DevEUIs. They include
  every device the gateway hears, including devices on other networks.
* The dashboard history and the packet counters reset on reboot (and the
  counters when the service restarts). The collectd RRD graphs are the
  long-term history.

## Verifying on a gateway

```sh
/etc/init.d/chirpstack-lorawan-stats status
chirpstack-lorawan-stats print
uci show luci_statistics | grep -A3 collectd_exec_input
ls /tmp/rrd/*/lorawan*/
ubus call lorawan-stats get '{"span": 600}'
```

## Development

```sh
cd src
cargo test
cargo clippy
```

The patch is generated with `git diff` against the Concentratord tag that
`chirpstack-concentratord/Makefile` builds (currently `v4.7.1`). Regenerate it
when the version is bumped.
