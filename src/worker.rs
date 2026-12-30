use crate::client::HeadphoneClient;
use crate::protocol::{BatteryReading, EqualizerProfile, Frame, anc, battery};
use crate::storage::PairedDevice;
use crate::windows_native::{discover, read_windows_battery};
use std::io;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SendError, Sender};
use std::thread;
use std::time::{Duration, Instant};

const POLL_INTERVAL: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiscoveryPurpose {
    Startup,
    AddDevice,
}

#[derive(Clone, Debug)]
pub struct DeviceSnapshot {
    pub connected: bool,
    pub device_address: Option<u64>,
    pub battery: BatteryReading,
    pub anc: Option<u8>,
    pub preset: Option<u8>,
    pub spatial: Option<bool>,
    pub latency: Option<u8>,
    pub multipoint: Option<u8>,
    pub firmware: String,
    pub codec: String,
    pub custom_eq: Option<EqualizerProfile>,
    pub last_read: String,
    pub transmitted: u64,
    pub received: u64,
}

impl Default for DeviceSnapshot {
    fn default() -> Self {
        Self {
            connected: false,
            device_address: None,
            battery: BatteryReading::resolve(None, false, None),
            anc: None,
            preset: None,
            spatial: None,
            latency: None,
            multipoint: None,
            firmware: "—".into(),
            codec: "Not read".into(),
            custom_eq: None,
            last_read: "—".into(),
            transmitted: 0,
            received: 0,
        }
    }
}

pub enum WorkerCommand {
    Discover(DiscoveryPurpose),
    Connect(PairedDevice),
    Disconnect,
    Refresh,
    PausePolling(bool),
    SetAnc(u8),
    SetBalanced,
    SetEqualizer(EqualizerProfile),
    SetLatency(u8),
    SetMultipoint(u8),
    Stop,
}

#[derive(Clone, Debug)]
pub enum WorkerEvent {
    DevicesFound {
        purpose: DiscoveryPurpose,
        devices: Vec<PairedDevice>,
    },
    Scanning(bool),
    Busy(bool),
    Snapshot(DeviceSnapshot),
    Disconnected,
    Log(String),
    Status(String, bool),
}

pub struct Worker {
    pub commands: Sender<WorkerCommand>,
    pub events: Receiver<WorkerEvent>,
}

#[derive(Clone)]
struct EventSender {
    sender: Sender<WorkerEvent>,
    repaint: eframe::egui::Context,
}

impl EventSender {
    fn send(&self, event: WorkerEvent) -> Result<(), SendError<WorkerEvent>> {
        let result = self.sender.send(event);
        self.repaint.request_repaint();
        result
    }
}

impl Worker {
    pub fn new(startup_discovery: bool, repaint: eframe::egui::Context) -> Self {
        let (command_tx, command_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();
        let event_sender = EventSender {
            sender: event_tx,
            repaint,
        };
        thread::Builder::new()
            .name("nothing-device-worker".into())
            .spawn(move || worker_loop(command_rx, event_sender))
            .expect("start device worker");
        if startup_discovery {
            let _ = command_tx.send(WorkerCommand::Discover(DiscoveryPurpose::Startup));
        }
        Self {
            commands: command_tx,
            events: event_rx,
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.commands.send(WorkerCommand::Stop);
    }
}

fn worker_loop(commands: Receiver<WorkerCommand>, events: EventSender) {
    let mut client: Option<HeadphoneClient> = None;
    let mut snapshot = DeviceSnapshot::default();
    let mut pause_polling = false;
    let mut poll_at = Instant::now() + POLL_INTERVAL;
    let mut poll_ticks = 0u8;
    loop {
        let timeout = if client.is_some() && !pause_polling {
            poll_at.saturating_duration_since(Instant::now()).min(Duration::from_millis(100))
        } else {
            Duration::from_millis(100)
        };
        match commands.recv_timeout(timeout) {
            Ok(WorkerCommand::Stop) => break,
            Ok(WorkerCommand::PausePolling(paused)) => pause_polling = paused,
            Ok(WorkerCommand::Discover(purpose)) => {
                let _ = events.send(WorkerEvent::Scanning(true));
                let result = discover();
                let _ = events.send(WorkerEvent::Scanning(false));
                match result {
                    Ok(devices) => {
                        let _ = events.send(WorkerEvent::DevicesFound { purpose, devices });
                    }
                    Err(error) => {
                        let _ = events.send(WorkerEvent::Status(
                            format!("Windows Bluetooth discovery failed: {error}"),
                            true,
                        ));
                    }
                }
            }
            Ok(WorkerCommand::Connect(device)) => {
                let _ = events.send(WorkerEvent::Busy(true));
                client.take();
                snapshot = DeviceSnapshot::default();
                snapshot.device_address = Some(device.address);
                let _ = events.send(WorkerEvent::Snapshot(snapshot.clone()));
                match HeadphoneClient::connect(&device) {
                    Ok(mut connected) => {
                        snapshot.connected = true;
                        refresh_battery(&mut connected, &mut snapshot, &events);
                        read_details(&mut connected, &mut snapshot, &events);
                        update_counters(&connected, &mut snapshot);
                        if connected.is_connected() {
                            let _ = events.send(WorkerEvent::Snapshot(snapshot.clone()));
                            let _ = events.send(WorkerEvent::Status("Connected.".into(), false));
                            client = Some(connected);
                            poll_ticks = 0;
                            poll_at = Instant::now() + POLL_INTERVAL;
                        } else {
                            let _ = events.send(WorkerEvent::Disconnected);
                            let _ = events.send(WorkerEvent::Status(
                                "The headphone disconnected during initialization.".into(),
                                true,
                            ));
                        }
                    }
                    Err(error) => {
                        let _ = events.send(WorkerEvent::Disconnected);
                        let _ = events.send(WorkerEvent::Status(error.to_string(), true));
                    }
                }
                let _ = events.send(WorkerEvent::Busy(false));
            }
            Ok(WorkerCommand::Disconnect) => {
                client.take();
                snapshot = DeviceSnapshot::default();
                let _ = events.send(WorkerEvent::Snapshot(snapshot.clone()));
                let _ = events.send(WorkerEvent::Disconnected);
                let _ = events.send(WorkerEvent::Status("Disconnected.".into(), false));
            }
            Ok(WorkerCommand::Refresh) => {
                let alive = with_client(&mut client, |current| {
                    let _ = events.send(WorkerEvent::Busy(true));
                    refresh_battery(current, &mut snapshot, &events);
                    snapshot.anc = None;
                    snapshot.preset = None;
                    snapshot.spatial = None;
                    snapshot.latency = None;
                    snapshot.multipoint = None;
                    snapshot.firmware = "Not read".into();
                    snapshot.codec = "Not read".into();
                    snapshot.custom_eq = None;
                    read_details(current, &mut snapshot, &events);
                    update_counters(current, &mut snapshot);
                    let _ = events.send(WorkerEvent::Snapshot(snapshot.clone()));
                    let _ = events.send(WorkerEvent::Busy(false));
                });
                if !alive {
                    lose_connection(
                        &mut client,
                        &events,
                        &mut snapshot,
                        io::Error::new(io::ErrorKind::NotConnected, "Connect your headphone first."),
                    );
                }
            }
            Ok(WorkerCommand::SetAnc(mode)) => {
                run_action(&mut client, &events, &mut snapshot, |current, state| {
                    if let Err(error) = current.set_anc(mode, |frame| on_notification(frame, state, &events)) {
                        state.anc = None;
                        return Err(error);
                    }
                    state.anc = Some(mode);
                    Ok("Saved.".into())
                });
            }
            Ok(WorkerCommand::SetBalanced) => {
                run_action(&mut client, &events, &mut snapshot, |current, state| {
                    if let Err(error) = check_spatial(current, state, &events) {
                        state.preset = None;
                        return Err(error);
                    }
                    if let Err(error) = current.set_balanced(|frame| on_notification(frame, state, &events)) {
                        state.preset = None;
                        return Err(error);
                    }
                    state.preset = Some(0);
                    Ok("Balanced EQ selected.".into())
                });
            }
            Ok(WorkerCommand::SetEqualizer(profile)) => {
                let event_tx = events.clone();
                run_action(&mut client, &events, &mut snapshot, move |current, state| {
                    if let Err(error) = check_spatial(current, state, &event_tx) {
                        state.preset = None;
                        state.custom_eq = None;
                        return Err(error);
                    }
                    if let Err(error) = current.set_equalizer(&profile, |frame| on_notification(frame, state, &event_tx)) {
                        state.preset = None;
                        state.custom_eq = None;
                        return Err(error);
                    }
                    state.custom_eq = Some(profile);
                    state.preset = Some(5);
                    Ok("Custom EQ applied and verified.".into())
                });
            }
            Ok(WorkerCommand::SetLatency(value)) => {
                let event_tx = events.clone();
                run_action(&mut client, &events, &mut snapshot, move |current, state| {
                    if let Err(error) = current.set_byte(0xF040, 0xC041, value, |frame| on_notification(frame, state, &event_tx)) {
                        state.latency = None;
                        return Err(error);
                    }
                    state.latency = Some(value);
                    Ok("Low latency setting verified.".into())
                });
            }
            Ok(WorkerCommand::SetMultipoint(value)) => {
                let event_tx = events.clone();
                run_action(&mut client, &events, &mut snapshot, move |current, state| {
                    if let Err(error) = current.set_byte(0xF01A, 0xC027, value, |frame| on_notification(frame, state, &event_tx)) {
                        state.multipoint = None;
                        return Err(error);
                    }
                    state.multipoint = Some(value);
                    Ok("Dual connection setting verified.".into())
                });
            }
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }

        if let Some(current) = client.as_mut() {
            if let Err(error) = current.drain_notifications(|frame| on_notification(frame, &mut snapshot, &events)) {
                lose_connection(&mut client, &events, &mut snapshot, error);
                continue;
            }
        }
        if client.is_some() && !pause_polling && Instant::now() >= poll_at {
            poll_ticks = poll_ticks.wrapping_add(1);
            let full = poll_ticks % 3 == 0;
            let alive = with_client(&mut client, |current| {
                let _ = events.send(WorkerEvent::Busy(true));
                if full {
                    refresh_full(current, &mut snapshot, &events);
                } else {
                    refresh_live(current, &mut snapshot, &events);
                }
                update_counters(current, &mut snapshot);
                let _ = events.send(WorkerEvent::Snapshot(snapshot.clone()));
                let _ = events.send(WorkerEvent::Busy(false));
            });
            if !alive {
                lose_connection(
                    &mut client,
                    &events,
                    &mut snapshot,
                    io::Error::new(io::ErrorKind::NotConnected, "Bluetooth connection closed."),
                );
            }
            poll_at = Instant::now() + POLL_INTERVAL;
        }
    }
}

fn with_client<F>(client: &mut Option<HeadphoneClient>, action: F) -> bool
where
    F: FnOnce(&mut HeadphoneClient),
{
    if let Some(current) = client.as_mut() {
        if !current.is_connected() {
            client.take();
            return false;
        }
        action(current);
        if client.as_ref().is_some_and(|session| !session.is_connected()) {
            client.take();
            return false;
        }
        true
    } else {
        false
    }
}

fn run_action<F>(
    client: &mut Option<HeadphoneClient>,
    events: &EventSender,
    snapshot: &mut DeviceSnapshot,
    action: F,
) where
    F: FnOnce(&mut HeadphoneClient, &mut DeviceSnapshot) -> io::Result<String>,
{
    let _ = events.send(WorkerEvent::Busy(true));
    let mut result = None;
    let alive = with_client(client, |current| {
        result = Some(action(current, snapshot));
        update_counters(current, snapshot);
        let _ = events.send(WorkerEvent::Snapshot(snapshot.clone()));
    });
    if !alive {
        lose_connection(
            client,
            events,
            snapshot,
            io::Error::new(io::ErrorKind::ConnectionAborted, "Bluetooth connection closed."),
        );
    }
    if let Some(Err(error)) = result {
        let _ = events.send(WorkerEvent::Status(error.to_string(), true));
    } else if let Some(Ok(message)) = result {
        let _ = events.send(WorkerEvent::Status(message, false));
    }
    let _ = events.send(WorkerEvent::Busy(false));
}

fn lose_connection(
    client: &mut Option<HeadphoneClient>,
    events: &EventSender,
    snapshot: &mut DeviceSnapshot,
    error: io::Error,
) {
    client.take();
    *snapshot = DeviceSnapshot::default();
    let _ = events.send(WorkerEvent::Snapshot(snapshot.clone()));
    let _ = events.send(WorkerEvent::Disconnected);
    let _ = events.send(WorkerEvent::Status(
        format!("{} Reconnect when the headphone is available.", error),
        true,
    ));
}

fn on_notification(frame: Frame, snapshot: &mut DeviceSnapshot, events: &EventSender) {
    match frame.command {
        0xE001 => match battery(&frame.payload) {
            Ok((percent, charging)) => {
                snapshot.battery = BatteryReading::resolve(
                    Some(percent),
                    charging,
                    snapshot.battery.windows_percent,
                );
                snapshot.last_read = now_text();
                let _ = events.send(WorkerEvent::Snapshot(snapshot.clone()));
            }
            Err(_) => log(events, "Invalid battery notification."),
        },
        0xE003 => match anc(&frame.payload) {
            Ok(mode) => {
                snapshot.anc = Some(mode);
                let _ = events.send(WorkerEvent::Snapshot(snapshot.clone()));
            }
            Err(_) => log(events, "Ignored malformed ANC notification."),
        },
        _ => {}
    }
}

fn refresh_battery(
    client: &mut HeadphoneClient,
    snapshot: &mut DeviceSnapshot,
    events: &EventSender,
) {
    let result = request(client, 0xC007, &[], snapshot, events)
        .and_then(|payload| battery(&payload).map_err(io::Error::other));
    let (protocol, charging) = match result {
        Ok((percent, charging)) => (Some(percent), charging),
        Err(error) => {
            log(events, &format!("Battery control read: {error}"));
            (None, false)
        }
    };
    let windows = snapshot
        .device_address
        .map(read_windows_battery)
        .unwrap_or(None);
    let next = BatteryReading::resolve(protocol, charging, windows);
    if next.disagrees()
        && (snapshot.battery.protocol_percent != next.protocol_percent
            || snapshot.battery.windows_percent != next.windows_percent)
    {
        log(
            events,
            &format!(
                "Battery source mismatch: Windows={}%, NT LINK={}%; using Windows.",
                next.windows_percent.unwrap_or_default(),
                next.protocol_percent.unwrap_or_default()
            ),
        );
    }
    snapshot.battery = next;
    snapshot.last_read = if snapshot.battery.percent.is_some() {
        now_text()
    } else {
        "Unavailable".into()
    };
}

fn refresh_live(client: &mut HeadphoneClient, snapshot: &mut DeviceSnapshot, events: &EventSender) {
    refresh_battery(client, snapshot, events);
    let next_anc = optional(events, "Noise control", || {
        anc(&request(client, 0xC01E, &[], snapshot, events)?).map_err(io::Error::other)
    });
    let next_preset = optional(events, "EQ preset", || read_byte(client, 0xC01F, snapshot, events));
    let next_spatial = optional(events, "Spatial audio", || {
        let data = request(client, 0xC04F, &[], snapshot, events)?;
        if data.len() != 2 || data[0] > 1 || data[1] > 1 {
            return Err(io::Error::other("Invalid spatial state."));
        }
        Ok(data[0] == 1)
    });
    snapshot.anc = next_anc;
    snapshot.preset = next_preset;
    snapshot.spatial = next_spatial;
}

fn refresh_full(client: &mut HeadphoneClient, snapshot: &mut DeviceSnapshot, events: &EventSender) {
    refresh_battery(client, snapshot, events);
    snapshot.anc = None;
    snapshot.preset = None;
    snapshot.spatial = None;
    snapshot.latency = None;
    snapshot.multipoint = None;
    snapshot.firmware = "Not read".into();
    snapshot.codec = "Not read".into();
    snapshot.custom_eq = None;
    read_details(client, snapshot, events);
}

fn read_details(client: &mut HeadphoneClient, snapshot: &mut DeviceSnapshot, events: &EventSender) {
    let firmware = optional(events, "Firmware", || {
        client.read_firmware(|frame| on_notification(frame, snapshot, events))
    });
    let next_anc = optional(events, "Noise control", || {
        anc(&request(client, 0xC01E, &[], snapshot, events)?).map_err(io::Error::other)
    });
    let next_preset = optional(events, "Equalizer preset", || read_byte(client, 0xC01F, snapshot, events));
    let next_spatial = optional(events, "Spatial audio", || {
        let data = request(client, 0xC04F, &[], snapshot, events)?;
        if data.len() != 2 || data[0] > 1 || data[1] > 1 {
            return Err(io::Error::other("Unexpected spatial state."));
        }
        Ok(data[0] == 1)
    });
    let custom_eq = optional(events, "Custom equalizer", || {
        EqualizerProfile::decode(&request(client, 0xC04D, &[0], snapshot, events)?)
            .map_err(io::Error::other)
    });
    let latency = optional(events, "Low latency", || {
        let value = read_byte(client, 0xC041, snapshot, events)?;
        if !matches!(value, 1 | 2) {
            return Err(io::Error::other("Unknown latency value."));
        }
        Ok(value)
    });
    let multipoint = optional(events, "Dual connection", || {
        let value = read_byte(client, 0xC027, snapshot, events)?;
        if value > 1 {
            return Err(io::Error::other("Unknown multipoint value."));
        }
        Ok(value)
    });
    let codec = optional(events, "Codec preference", || {
        Ok(match read_byte(client, 0xC029, snapshot, events)? {
            0 => "Standard (AAC / SBC)".into(),
            2 => "LDAC preference".into(),
            value => format!("Unknown value ({value})"),
        })
    })
    .unwrap_or_else(|| "Not read".into());
    if let Some(firmware) = firmware {
        snapshot.firmware = firmware;
    }
    snapshot.anc = next_anc;
    snapshot.preset = next_preset;
    snapshot.spatial = next_spatial;
    snapshot.custom_eq = custom_eq;
    snapshot.latency = latency;
    snapshot.multipoint = multipoint;
    snapshot.codec = codec;
}

fn check_spatial(
    client: &mut HeadphoneClient,
    snapshot: &mut DeviceSnapshot,
    events: &EventSender,
) -> io::Result<()> {
    snapshot.spatial = None;
    let state = request(client, 0xC04F, &[], snapshot, events)?;
    if state.len() != 2 || state[0] != 0 {
        return Err(io::Error::other("Disable spatial audio in Nothing X before changing EQ."));
    }
    snapshot.spatial = Some(false);
    Ok(())
}

fn request(
    client: &mut HeadphoneClient,
    command: u16,
    payload: &[u8],
    snapshot: &mut DeviceSnapshot,
    events: &EventSender,
) -> io::Result<Vec<u8>> {
    client.request(command, payload, |frame| on_notification(frame, snapshot, events))
}

fn read_byte(
    client: &mut HeadphoneClient,
    command: u16,
    snapshot: &mut DeviceSnapshot,
    events: &EventSender,
) -> io::Result<u8> {
    let data = request(client, command, &[], snapshot, events)?;
    if data.len() != 1 {
        return Err(io::Error::other(format!("Unexpected response to 0x{command:04X}.")));
    }
    Ok(data[0])
}

fn optional<T>(events: &EventSender, label: &str, action: impl FnOnce() -> io::Result<T>) -> Option<T> {
    match action() {
        Ok(value) => Some(value),
        Err(error) => {
            log(events, &format!("{label} unavailable: {error}"));
            None
        }
    }
}

fn update_counters(client: &HeadphoneClient, snapshot: &mut DeviceSnapshot) {
    snapshot.transmitted = client.transmitted();
    snapshot.received = client.received();
}

fn log(events: &EventSender, message: &str) {
    let _ = events.send(WorkerEvent::Log(message.into()));
}

fn now_text() -> String {
    crate::windows_native::local_time_string()
}
