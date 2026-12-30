use crate::client::HeadphoneClient;
use crate::protocol::{BatteryReading, EqualizerProfile, anc, battery};
use crate::storage::is_headphone_one;
use crate::windows_native::{discover, read_windows_battery};
use std::io;

pub fn run_hardware(verify_anc_write: bool) -> io::Result<()> {
    let device = discover()?
        .into_iter()
        .find(|device| is_headphone_one(&device.name))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "No paired Headphone (1) available."))?;
    let mut client = HeadphoneClient::connect(&device)?;
    println!("HARDWARE Connecting to paired Headphone (1), read-only verification");
    let raw = client.request(0xC007, &[], |_| {})?;
    println!("RAW BATTERY {}", hex(&raw));
    let (percent, charging) = battery(&raw).map_err(io::Error::other)?;
    let reported = BatteryReading::resolve(Some(percent), charging, read_windows_battery(device.address));
    println!(
        "HARDWARE Battery displayed={}%, source={}, Windows={}, NT LINK={}%, mismatch={}",
        reported.percent.map_or_else(|| "Unavailable".into(), |value| value.to_string()),
        reported.source,
        reported.windows_percent.map_or_else(|| "Unavailable".into(), |value| format!("{value}%")),
        reported.protocol_percent.map_or_else(|| "Unavailable".into(), |value| value.to_string()),
        reported.disagrees()
    );
    println!("HARDWARE Firmware {}", client.read_firmware(|_| {})?);
    let mode = anc(&client.request(0xC01E, &[], |_| {})?).map_err(io::Error::other)?;
    println!("HARDWARE ANC mode {mode}");
    println!("HARDWARE EQ preset {}", client.read_byte(0xC01F, |_| {})?);
    println!("HARDWARE Spatial payload {}", hex(&client.request(0xC04F, &[], |_| {})?));
    let custom = EqualizerProfile::decode(&client.request(0xC04D, &[0], |_| {})?)
        .map_err(io::Error::other)?;
    let frequencies = custom
        .bands
        .iter()
        .map(|band| format!("{}", band.frequency))
        .collect::<Vec<_>>()
        .join(",");
    println!("HARDWARE EQ bands={}; frequencies={frequencies}", custom.bands.len());
    println!(
        "HARDWARE Latency={}, multipoint={}, codec preference={}",
        client.read_byte(0xC041, |_| {})?,
        client.read_byte(0xC027, |_| {})?,
        client.read_byte(0xC029, |_| {})?
    );
    if verify_anc_write {
        client.set_anc(mode, |_| {})?;
        println!("HARDWARE PASS ANC write + ACK + read-back; existing mode {mode} preserved");
    }
    println!(
        "HARDWARE PASS / TX {} / RX {}; current listening settings preserved",
        client.transmitted(),
        client.received()
    );
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02X}")).collect()
}
