use crate::protocol::{BatteryReading, EqualizerBand, EqualizerProfile, EqualizerResponse};
use crate::storage::{DeviceLibrary, PairedDevice, is_headphone_one, local_data_dir};
use crate::windows_native::{open_bluetooth_settings, open_sound_settings};
use crate::worker::{
    DeviceSnapshot, DiscoveryPurpose, Worker, WorkerCommand, WorkerEvent,
};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontData, FontDefinitions,
    FontFamily, FontId, Frame, Id, Layout, Margin, Pos2, Rect, RichText, Sense,
    Shape, Stroke, TextureHandle, Ui, Vec2, ViewportCommand,
};
use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

const SIDEBAR_WIDTH: f32 = 224.0;
const TITLEBAR_BRAND_WIDTH: f32 = 160.0;
const CONTENT_MAX_WIDTH: f32 = 1180.0;

#[derive(Clone, Copy)]
struct Palette {
    page: Color32,
    sidebar: Color32,
    card: Color32,
    raised: Color32,
    ink: Color32,
    muted: Color32,
    line: Color32,
    control_line: Color32,
    disabled_ink: Color32,
    disabled_fill: Color32,
    selected: Color32,
    selected_ink: Color32,
    accent: Color32,
    green: Color32,
}

impl Palette {
    fn new(dark: bool) -> Self {
        if dark {
            Self {
                page: rgb(9, 9, 9),
                sidebar: rgb(16, 16, 16),
                card: rgb(28, 28, 30),
                raised: rgb(42, 42, 44),
                ink: rgb(242, 242, 242),
                muted: rgb(169, 169, 174),
                line: rgb(61, 61, 66),
                control_line: rgb(119, 119, 126),
                disabled_ink: rgb(153, 153, 161),
                disabled_fill: rgb(37, 37, 39),
                selected: rgb(240, 240, 240),
                selected_ink: rgb(16, 16, 16),
                accent: rgb(255, 98, 94),
                green: rgb(66, 217, 153),
            }
        } else {
            Self {
                page: rgb(241, 241, 238),
                sidebar: rgb(232, 232, 228),
                card: rgb(255, 255, 255),
                raised: rgb(231, 231, 227),
                ink: rgb(23, 23, 25),
                muted: rgb(85, 85, 91),
                line: rgb(209, 209, 205),
                control_line: rgb(133, 133, 138),
                disabled_ink: rgb(100, 100, 107),
                disabled_fill: rgb(227, 227, 224),
                selected: rgb(23, 23, 25),
                selected_ink: rgb(255, 255, 255),
                accent: rgb(181, 31, 40),
                green: rgb(35, 115, 68),
            }
        }
    }
}

fn rgb(red: u8, green: u8, blue: u8) -> Color32 {
    Color32::from_rgb(red, green, blue)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Overview,
    Device,
}

#[derive(Clone, Copy)]
enum ChromeIcon {
    Sun,
    Moon,
    Minimize,
    Close,
}

#[derive(Clone, Copy)]
enum AncIcon {
    On,
    Transparency,
    Off,
}

#[derive(Clone, PartialEq, Eq)]
enum Dialog {
    AddDevice,
    Remove(u64),
    SwitchDevice(u64),
    Disconnect,
    ApplyEqualizer,
    ExportDiagnostics,
}

pub fn run(arguments: Vec<String>) -> Result<(), String> {
    let smoke_test = arguments.iter().any(|argument| argument == "--smoke-test");
    let hardware_ui = arguments.iter().any(|argument| argument == "--hardware-ui");
    let app_arguments = arguments.clone();
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Nothing Desktop")
        .with_inner_size([1500.0, 900.0])
        .with_decorations(false)
        .with_resizable(false)
        .with_icon(Arc::new(product_icon()));
    if smoke_test {
        viewport = viewport.with_title("Nothing Desktop — Smoke test");
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "Nothing Desktop",
        options,
        Box::new(move |creation| {
            install_fonts(&creation.egui_ctx);
            Ok(Box::new(NothingApp::new(
                app_arguments,
                smoke_test,
                hardware_ui,
                creation.egui_ctx.clone(),
            )))
        }),
    )
    .map_err(|error| error.to_string())
}

fn product_icon() -> egui::IconData {
    let image = image::load_from_memory(include_bytes!("../assets/Headphone.png"))
        .expect("bundled product image")
        .to_rgba8();
    let (width, height) = image.dimensions();
    egui::IconData {
        rgba: image.into_raw(),
        width,
        height,
    }
}

fn install_fonts(context: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "space-grotesk-regular".into(),
        Arc::new(FontData::from_static(include_bytes!("../assets/SpaceGrotesk-Regular.ttf"))),
    );
    fonts.font_data.insert(
        "space-grotesk-medium".into(),
        Arc::new(FontData::from_static(include_bytes!("../assets/SpaceGrotesk-Medium.ttf"))),
    );
    fonts
        .families
        .get_mut(&FontFamily::Proportional)
        .expect("proportional font family")
        .insert(0, "space-grotesk-regular".into());
    fonts.families.insert(
        FontFamily::Name("Space Grotesk Medium".into()),
        vec!["space-grotesk-medium".into(), "space-grotesk-regular".into()],
    );
    context.set_fonts(fonts);
}

struct NothingApp {
    worker: Worker,
    library: DeviceLibrary,
    storage_ready: bool,
    library_initialized: bool,
    devices: Vec<PairedDevice>,
    selected_address: Option<u64>,
    candidates: Vec<PairedDevice>,
    candidate_address: Option<u64>,
    snapshot: DeviceSnapshot,
    page: Page,
    dark: bool,
    theme_path: PathBuf,
    busy: bool,
    scanning: bool,
    experimental: bool,
    dialog: Option<Dialog>,
    modal_paused: bool,
    message: Option<(String, bool)>,
    picker_status: String,
    eq_dirty: bool,
    draft_gains: Vec<f32>,
    journal: VecDeque<String>,
    diagnostics_path: String,
    texture: Option<TextureHandle>,
    smoke_test: bool,
    hardware_ui: bool,
    auto_connect: bool,
}

impl NothingApp {
    fn new(arguments: Vec<String>, smoke_test: bool, hardware_ui: bool, context: egui::Context) -> Self {
        let isolated = smoke_test || hardware_ui;
        let library_path = if isolated {
            std::env::current_dir()
                .unwrap_or_else(|_| std::env::temp_dir())
                .join(".agent_tmp")
                .join("device-library-smoke")
                .join(std::process::id().to_string())
                .join("devices.json")
        } else {
            local_data_dir().join("devices.json")
        };
        let library = DeviceLibrary { path: library_path };
        let library_initialized = library.exists();
        let mut storage_ready = true;
        let mut devices = Vec::new();
        let mut selected_address = None;
        let mut initial_status = None;
        match library.load() {
            Ok(saved) => {
                devices = saved.devices;
                selected_address = saved.selected_address.or_else(|| devices.first().map(|device| device.address));
            }
            Err(error) => {
                storage_ready = false;
                initial_status = Some((error.to_string(), true));
            }
        }
        let theme_path = local_data_dir().join("theme.txt");
        let dark = fs::read_to_string(&theme_path)
            .map(|value| value.trim() != "light")
            .unwrap_or(true);
        let mut app = Self {
            worker: Worker::new(!smoke_test || hardware_ui, context.clone()),
            library,
            storage_ready,
            library_initialized: library_initialized || !storage_ready,
            devices,
            selected_address,
            candidates: Vec::new(),
            candidate_address: None,
            snapshot: DeviceSnapshot::default(),
            page: Page::Overview,
            dark,
            theme_path,
            busy: false,
            scanning: false,
            experimental: false,
            dialog: None,
            modal_paused: false,
            message: initial_status,
            picker_status: String::new(),
            eq_dirty: false,
            draft_gains: vec![0.0; 8],
            journal: VecDeque::new(),
            diagnostics_path: String::new(),
            texture: None,
            smoke_test,
            hardware_ui,
            auto_connect: arguments.iter().any(|argument| argument == "--connect") || hardware_ui,
        };
        if smoke_test && !hardware_ui {
            app.seed_smoke_fixture();
        }
        if !isolated {
            app.load_theme();
        }
        app.log("Ready.");
        app.apply_style(&context);
        app
    }

    fn seed_smoke_fixture(&mut self) {
        if self.devices.is_empty() {
            let fixture = PairedDevice {
                name: "Headphone (1)".into(),
                address: 0x1122_3344_5501,
                connected: false,
            };
            self.devices.push(fixture.clone());
            self.selected_address = Some(fixture.address);
            self.library_initialized = true;
            let _ = self.library.save(&self.devices, self.selected_address);
        }
        let custom = EqualizerProfile {
            preamp: 0.0,
            bands: [55.0, 139.0, 257.0, 738.0, 1090.0, 3000.0, 6890.0, 13200.0]
                .into_iter()
                .enumerate()
                .map(|(index, frequency)| EqualizerBand {
                    kind: if index == 0 { 0 } else if index == 7 { 2 } else { 1 },
                    gain: [2.5, 1.5, 2.5, 0.5, 1.0, 1.5, 2.0, 3.5][index],
                    frequency,
                    q: 1.0,
                })
                .collect(),
        };
        self.snapshot = DeviceSnapshot {
            connected: true,
            device_address: self.selected_address,
            battery: BatteryReading::resolve(Some(80), false, Some(80)),
            anc: Some(7),
            preset: Some(0),
            spatial: Some(false),
            latency: Some(1),
            multipoint: Some(1),
            firmware: "1.0.1.81".into(),
            codec: "LDAC preference".into(),
            custom_eq: Some(custom.clone()),
            last_read: "08:08:08".into(),
            transmitted: 12,
            received: 12,
        };
        self.draft_gains = custom.bands.iter().map(|band| band.gain).collect();
    }

    fn load_theme(&mut self) {
        self.dark = fs::read_to_string(&self.theme_path)
            .map(|value| value.trim() != "light")
            .unwrap_or(true);
    }

    fn apply_style(&self, context: &egui::Context) {
        let colors = Palette::new(self.dark);
        let theme = if self.dark { egui::Theme::Dark } else { egui::Theme::Light };
        let mut style = (*context.style_of(theme)).clone();
        style.visuals.dark_mode = self.dark;
        style.visuals.panel_fill = colors.page;
        style.visuals.window_fill = colors.card;
        style.visuals.extreme_bg_color = colors.raised;
        style.visuals.faint_bg_color = colors.card;
        style.visuals.disabled_alpha = 1.0;
        style.visuals.selection.bg_fill = colors.selected;
        style.visuals.selection.stroke = Stroke::new(1.0, colors.selected_ink);
        style.visuals.widgets.noninteractive.bg_fill = colors.card;
        style.visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, colors.ink);
        style.visuals.widgets.inactive.bg_fill = colors.raised;
        style.visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, colors.ink);
        style.visuals.widgets.hovered.bg_fill = colors.raised;
        style.visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, colors.ink);
        style.visuals.widgets.active.bg_fill = colors.selected;
        style.visuals.widgets.active.fg_stroke = Stroke::new(1.0, colors.selected_ink);
        style.visuals.widgets.noninteractive.corner_radius = CornerRadius::same(10);
        style.visuals.widgets.inactive.corner_radius = CornerRadius::same(20);
        style.visuals.widgets.hovered.corner_radius = CornerRadius::same(20);
        style.visuals.widgets.active.corner_radius = CornerRadius::same(20);
        style.spacing.item_spacing = Vec2::new(8.0, 8.0);
        style.spacing.button_padding = Vec2::new(16.0, 9.0);
        style.override_font_id = Some(FontId::new(14.0, FontFamily::Proportional));
        context.set_style_of(theme, style);
        context.set_theme(theme);
    }

    fn colors(&self) -> Palette {
        Palette::new(self.dark)
    }

    fn selected_device(&self) -> Option<&PairedDevice> {
        self.devices
            .iter()
            .find(|device| Some(device.address) == self.selected_address)
    }

    fn selected_name(&self) -> &str {
        self.selected_device()
            .map(PairedDevice::display_name)
            .unwrap_or("No device selected")
    }

    fn is_modal_open(&self) -> bool {
        self.dialog.is_some()
    }

    fn sync_modal_polling(&mut self) {
        let paused = self.is_modal_open();
        if paused != self.modal_paused {
            self.modal_paused = paused;
            let _ = self.worker.commands.send(WorkerCommand::PausePolling(paused));
        }
    }

    fn handle_worker_events(&mut self) {
        while let Ok(event) = self.worker.events.try_recv() {
            match event {
                WorkerEvent::DevicesFound { purpose, devices } => match purpose {
                    DiscoveryPurpose::Startup => {
                        let supported = devices.iter().filter(|device| is_headphone_one(&device.name)).count();
                        if !self.library_initialized {
                            self.devices = devices
                                .into_iter()
                                .filter(|device| is_headphone_one(&device.name))
                                .collect();
                            self.selected_address = self.devices.first().map(|device| device.address);
                            self.library_initialized = true;
                            self.save_devices();
                        }
                        self.log(&format!(
                            "Discovery: {supported} paired Headphone (1) device(s); {} saved.",
                            self.devices.len()
                        ));
                        if self.auto_connect && self.selected_address.is_some() {
                            self.auto_connect = false;
                            self.start_connect();
                        }
                    }
                    DiscoveryPurpose::AddDevice => {
                        let previous = self.candidate_address;
                        self.candidates = devices
                            .into_iter()
                            .filter(|device| is_headphone_one(&device.name))
                            .filter(|device| self.devices.iter().all(|saved| saved.address != device.address))
                            .collect();
                        self.candidate_address = previous
                            .filter(|address| self.candidates.iter().any(|device| device.address == *address))
                            .or_else(|| self.candidates.first().map(|device| device.address));
                        self.picker_status = if self.candidates.is_empty() {
                            "No new paired Headphone (1) found. Already added devices stay in the sidebar.".into()
                        } else {
                            format!("{} paired device(s) available.", self.candidates.len())
                        };
                    }
                },
                WorkerEvent::Scanning(scanning) => self.scanning = scanning,
                WorkerEvent::Busy(busy) => self.busy = busy,
                WorkerEvent::Snapshot(snapshot) => self.apply_snapshot(snapshot),
                WorkerEvent::Disconnected => {
                    let mut empty = DeviceSnapshot::default();
                    empty.device_address = self.selected_address;
                    self.apply_snapshot(empty);
                }
                WorkerEvent::Log(message) => self.log(&message),
                WorkerEvent::Status(message, error) => {
                    self.message = Some((message.clone(), error));
                    self.log(&message);
                }
            }
        }
    }

    fn apply_snapshot(&mut self, snapshot: DeviceSnapshot) {
        let should_load_eq = !self.eq_dirty && snapshot.custom_eq.is_some();
        self.snapshot = snapshot;
        if should_load_eq {
            if let Some(profile) = &self.snapshot.custom_eq {
                self.draft_gains = profile.bands.iter().map(|band| band.gain).collect();
            }
        }
        if !self.snapshot.connected {
            self.eq_dirty = false;
            self.draft_gains = vec![0.0; 8];
        }
    }

    fn log(&mut self, message: &str) {
        self.journal.push_back(format!("{}  {message}", now_text()));
        while self.journal.len() > 70 {
            self.journal.pop_front();
        }
    }

    fn status(&mut self, message: impl Into<String>, error: bool) {
        let message = message.into();
        self.message = Some((message.clone(), error));
        self.log(&message);
    }

    fn save_devices(&mut self) {
        if !self.storage_ready {
            self.status("Changes are available this session only: the saved device file could not be read.", true);
            return;
        }
        if let Err(error) = self.library.save(&self.devices, self.selected_address) {
            self.status(format!("Could not save devices: {error}"), true);
        }
    }

    fn start_connect(&mut self) {
        let Some(device) = self.selected_device().cloned() else {
            self.status("Add and select a device in the sidebar before connecting.", true);
            return;
        };
        self.snapshot = DeviceSnapshot::default();
        self.eq_dirty = false;
        self.draft_gains = vec![0.0; 8];
        self.status("Opening the headphone's NT LINK service…", false);
        let _ = self.worker.commands.send(WorkerCommand::Connect(device));
    }

    fn request_disconnect(&mut self) {
        if self.eq_dirty {
            self.dialog = Some(Dialog::Disconnect);
        } else {
            self.disconnect_now();
        }
    }

    fn disconnect_now(&mut self) {
        if !self.smoke_test || self.hardware_ui {
            let _ = self.worker.commands.send(WorkerCommand::Disconnect);
        } else {
            self.snapshot = DeviceSnapshot::default();
            self.eq_dirty = false;
            self.draft_gains = vec![0.0; 8];
        }
        self.message = Some(("Disconnected.".into(), false));
    }

    fn select_device(&mut self, address: u64) {
        if self.busy || Some(address) == self.selected_address {
            return;
        }
        if self.eq_dirty {
            self.dialog = Some(Dialog::SwitchDevice(address));
            return;
        }
        self.switch_device(address);
    }

    fn switch_device(&mut self, address: u64) {
        if self.snapshot.connected {
            if !self.smoke_test || self.hardware_ui {
                let _ = self.worker.commands.send(WorkerCommand::Disconnect);
            }
        }
        self.selected_address = Some(address);
        self.snapshot = DeviceSnapshot::default();
        self.eq_dirty = false;
        self.draft_gains = vec![0.0; 8];
        self.page = Page::Overview;
        self.save_devices();
    }

    fn open_add_dialog(&mut self) {
        if self.busy || self.scanning {
            return;
        }
        self.dialog = Some(Dialog::AddDevice);
        self.candidates.clear();
        self.candidate_address = None;
        self.picker_status = "Looking for paired Headphone (1) devices…".into();
        let _ = self.worker.commands.send(WorkerCommand::Discover(DiscoveryPurpose::AddDevice));
    }

    fn confirm_dialog(&mut self) {
        match self.dialog.take() {
            Some(Dialog::Remove(address)) => self.remove_device(address),
            Some(Dialog::SwitchDevice(address)) => self.switch_device(address),
            Some(Dialog::Disconnect) => self.disconnect_now(),
            Some(Dialog::ApplyEqualizer) => self.apply_equalizer(),
            Some(Dialog::ExportDiagnostics) => self.export_diagnostics(),
            Some(Dialog::AddDevice) | None => {}
        }
    }

    fn add_selected_candidate(&mut self) {
        if self.busy || self.scanning {
            return;
        }
        let Some(device) = self
            .candidates
            .iter()
            .find(|device| Some(device.address) == self.candidate_address)
            .cloned()
        else {
            return;
        };
        if self.devices.iter().all(|saved| saved.address != device.address) {
            self.devices.push(device.clone());
        }
        if self.selected_address.is_none() {
            self.selected_address = Some(device.address);
        }
        self.save_devices();
        self.dialog = None;
    }

    fn remove_device(&mut self, address: u64) {
        if self.busy {
            return;
        }
        let Some(index) = self.devices.iter().position(|device| device.address == address) else {
            return;
        };
        let active = self.selected_address == Some(address);
        if active {
            if self.snapshot.connected && (!self.smoke_test || self.hardware_ui) {
                let _ = self.worker.commands.send(WorkerCommand::Disconnect);
            }
            self.snapshot = DeviceSnapshot::default();
            self.eq_dirty = false;
            self.draft_gains = vec![0.0; 8];
        }
        self.devices.remove(index);
        if active {
            self.selected_address = self
                .devices
                .get(index.min(self.devices.len().saturating_sub(1)))
                .map(|device| device.address);
        }
        self.save_devices();
    }

    fn can_anc(&self) -> bool {
        !self.smoke_test
            && !self.hardware_ui
            && !self.busy
            && self.snapshot.connected
            && self.snapshot.anc.is_some()
    }

    fn can_eq(&self) -> bool {
        !self.smoke_test
            && !self.hardware_ui
            && !self.busy
            && self.snapshot.connected
            && self.snapshot.preset.is_some()
            && self.snapshot.spatial == Some(false)
    }

    fn can_edit_eq(&self) -> bool {
        self.snapshot.connected
            && self.snapshot.custom_eq.is_some()
            && self.snapshot.spatial == Some(false)
            && !self.busy
    }

    fn can_latency(&self) -> bool {
        !self.smoke_test
            && !self.hardware_ui
            && !self.busy
            && self.experimental
            && self.snapshot.connected
            && self.snapshot.latency.is_some()
    }

    fn can_multipoint(&self) -> bool {
        !self.smoke_test
            && !self.hardware_ui
            && !self.busy
            && self.experimental
            && self.snapshot.connected
            && self.snapshot.multipoint.is_some()
    }

    fn can_refresh(&self) -> bool {
        !self.busy && self.snapshot.connected && (!self.smoke_test || self.hardware_ui)
    }

    fn connect_label(&self) -> &'static str {
        if self.busy {
            "Working…"
        } else if self.snapshot.connected {
            "Disconnect"
        } else {
            "Connect"
        }
    }

    fn connect_action(&mut self) {
        if self.snapshot.connected {
            self.request_disconnect();
        } else {
            self.start_connect();
        }
    }

    fn handle_close_request(&mut self, context: &egui::Context) {
        let close_requested = context.input(|input| input.viewport().close_requested());
        if close_requested && self.dialog.is_some() {
            context.send_viewport_cmd(ViewportCommand::CancelClose);
            self.dialog = None;
        }
    }

    fn toggle_theme(&mut self, context: &egui::Context) {
        self.dark = !self.dark;
        self.apply_style(context);
        if !self.smoke_test && !self.hardware_ui {
            let _ = fs::create_dir_all(self.theme_path.parent().unwrap_or(&self.theme_path));
            if let Err(error) = fs::write(&self.theme_path, if self.dark { "dark" } else { "light" }) {
                self.status(format!("Could not save theme: {error}"), true);
            }
        }
    }

    fn profile_for_plot(&self) -> Option<EqualizerProfile> {
        self.snapshot.custom_eq.as_ref()?.with_gains(&self.draft_gains).ok()
    }

    fn active_profile(&self) -> Option<EqualizerProfile> {
        match self.snapshot.preset {
            Some(0) => Some(EqualizerProfile::flat()),
            Some(5) => self.snapshot.custom_eq.clone(),
            _ => None,
        }
    }

    fn apply_equalizer(&mut self) {
        if !self.can_eq() || self.snapshot.custom_eq.is_none() {
            return;
        }
        let Some(profile) = self.profile_for_plot() else {
            self.status("The custom EQ draft contains an invalid value.", true);
            return;
        };
        self.eq_dirty = false;
        let _ = self.worker.commands.send(WorkerCommand::SetEqualizer(profile));
    }

    fn reset_equalizer(&mut self) {
        if let Some(profile) = &self.snapshot.custom_eq {
            self.draft_gains = profile.bands.iter().map(|band| band.gain).collect();
            self.eq_dirty = false;
        }
    }

    fn open_export(&mut self) {
        let file_name = format!("nothing-diagnostics-{}.txt", date_stamp());
        let default_path = std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("Documents")
            .join(file_name);
        self.diagnostics_path = default_path.to_string_lossy().to_string();
        self.dialog = Some(Dialog::ExportDiagnostics);
    }

    fn export_diagnostics(&mut self) {
        let path = PathBuf::from(self.diagnostics_path.trim());
        if path.as_os_str().is_empty() {
            self.status("Choose a path for the diagnostics file.", true);
            self.dialog = Some(Dialog::ExportDiagnostics);
            return;
        }
        let battery = &self.snapshot.battery;
        let details = format!(
            "Nothing Desktop / {}\nTX {} / RX {}\nFirmware: {}\nBattery Windows={}, NT LINK={}, displayed={}\n{}\n",
            env!("CARGO_PKG_VERSION"),
            self.snapshot.transmitted,
            self.snapshot.received,
            self.snapshot.firmware,
            battery.windows_percent.map_or_else(|| "Unavailable".into(), |value| format!("{value}%")),
            battery.protocol_percent.map_or_else(|| "Unavailable".into(), |value| format!("{value}%")),
            battery.source,
            self.journal.iter().cloned().collect::<Vec<_>>().join("\n")
        );
        if let Some(parent) = path.parent()
            && let Err(error) = fs::create_dir_all(parent)
        {
            self.status(format!("Could not create diagnostics folder: {error}"), true);
            self.dialog = Some(Dialog::ExportDiagnostics);
            return;
        }
        match fs::write(path, details) {
            Ok(()) => self.status("Diagnostics saved locally. No device address or serial number was included.", false),
            Err(error) => {
                self.status(format!("Could not save diagnostics: {error}"), true);
                self.dialog = Some(Dialog::ExportDiagnostics);
            }
        }
    }

    fn send_command(&mut self, command: WorkerCommand) {
        self.busy = true;
        self.message = None;
        if self.worker.commands.send(command).is_err() {
            self.status("The device worker is unavailable. Restart Nothing Desktop.", true);
            self.busy = false;
        }
    }

    fn titlebar(&mut self, ui: &mut Ui, context: &egui::Context, colors: Palette) {
        let width = ui.available_width();
        ui.allocate_ui_with_layout(
            Vec2::new(width, 64.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                let drag_rect = Rect::from_min_size(
                    ui.min_rect().min,
                    Vec2::new((width - 205.0).max(0.0), 64.0),
                );
                let drag = ui.interact(drag_rect, Id::unique("custom-titlebar-drag"), Sense::click_and_drag());
                if drag.drag_started_by(egui::PointerButton::Primary) {
                    context.send_viewport_cmd(ViewportCommand::StartDrag);
                }
                ui.allocate_ui_with_layout(
                    Vec2::new(TITLEBAR_BRAND_WIDTH, 64.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add_space(24.0);
                        ui.label(
                            RichText::new("NOTHING DESKTOP")
                                .font(medium_font(15.0))
                                .color(colors.ink),
                        );
                    },
                );
                let right_width = 205.0;
                let nav_width = (width - TITLEBAR_BRAND_WIDTH - right_width).max(270.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(nav_width, 64.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        let (label, target) = match self.page {
                            Page::Overview => ("Device & connection", Page::Device),
                            Page::Device => ("Back to overview", Page::Overview),
                        };
                        if pill(ui, label, self.page == Page::Device, true, colors).clicked() {
                            self.page = target;
                        }
                    },
                );
            },
        );
    }

    fn window_controls(&mut self, context: &egui::Context, colors: Palette) {
        egui::Area::new(Id::unique("window-controls"))
            .order(egui::Order::Foreground)
            .anchor(Align2::RIGHT_TOP, Vec2::new(-12.0, 12.0))
            .show(context, |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.horizontal(|ui| {
                    let theme = if self.dark { ChromeIcon::Sun } else { ChromeIcon::Moon };
                    if chrome_button(ui, theme, colors).clicked() {
                        self.toggle_theme(context);
                    }
                    ui.add_space(6.0);
                    let (separator, _) = ui.allocate_exact_size(Vec2::new(1.0, 24.0), Sense::hover());
                    ui.painter().line_segment(
                        [separator.center_top(), separator.center_bottom()],
                        Stroke::new(1.0, colors.line),
                    );
                    ui.add_space(6.0);
                    if chrome_button(ui, ChromeIcon::Minimize, colors).clicked() {
                        context.send_viewport_cmd(ViewportCommand::Minimized(true));
                    }
                    if chrome_button(ui, ChromeIcon::Close, colors).clicked() {
                        context.send_viewport_cmd(ViewportCommand::Close);
                    }
                });
            });
    }

    fn sidebar(&mut self, ui: &mut Ui, colors: Palette) {
        Frame::new()
            .fill(colors.sidebar)
            .inner_margin(Margin::symmetric(16, 20))
            .show(ui, |ui| {
                ui.set_min_width(SIDEBAR_WIDTH - 32.0);
                ui.set_max_width(SIDEBAR_WIDTH - 32.0);
                ui.label(RichText::new("YOUR DEVICES").size(11.0).color(colors.muted));
                ui.add_space(13.0);
                if self.devices.is_empty() {
                    ui.label(RichText::new("No saved devices").font(medium_font(14.0)).color(colors.ink));
                    ui.add_space(7.0);
                    ui.label(
                        RichText::new("Add your paired headphones to get started.")
                            .size(12.0)
                            .color(colors.muted),
                    );
                } else {
                    let devices = self.devices.clone();
                    for device in devices {
                        let selected = self.selected_address == Some(device.address);
                        let frame = Frame::new()
                            .fill(if selected { colors.raised } else { Color32::TRANSPARENT })
                            .stroke(Stroke::new(if selected { 1.0 } else { 0.0 }, colors.control_line))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::symmetric(10, 11));
                        frame.show(ui, |ui| {
                            ui.set_min_width(SIDEBAR_WIDTH - 52.0);
                            ui.horizontal(|ui| {
                                let (headphones, _) = ui.allocate_exact_size(Vec2::new(24.0, 30.0), Sense::hover());
                                draw_headphones_icon(ui.painter(), headphones, colors.ink);
                                let response = ui
                                    .add_sized(
                                        Vec2::new(110.0, 42.0),
                                        egui::Button::new(
                                            RichText::new(format!(
                                                "{}\n{}",
                                                device.display_name(),
                                                device.address_suffix()
                                            ))
                                            .size(11.0)
                                            .color(colors.ink),
                                        )
                                        .frame(false),
                                    )
                                    .on_hover_text(device.address_text());
                                if response.clicked() {
                                    self.select_device(device.address);
                                }
                                let remove = ui.add_enabled(
                                    !self.busy && !self.scanning,
                                    egui::Button::new("")
                                        .min_size(Vec2::splat(30.0))
                                        .fill(Color32::TRANSPARENT)
                                        .stroke(Stroke::new(0.0, Color32::TRANSPARENT))
                                        .frame(false),
                                );
                                draw_trash_icon(ui.painter(), remove.rect, colors.muted);
                                if remove.clicked() {
                                    self.dialog = Some(Dialog::Remove(device.address));
                                }
                            });
                        });
                        ui.add_space(7.0);
                    }
                }
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    ui.label(
                        RichText::new("Saved here. Paired in Windows.")
                            .size(11.0)
                            .color(colors.muted),
                    );
                    ui.add_space(14.0);
                    if primary_button(ui, "+  Add device", !self.busy && !self.scanning, colors).clicked() {
                        self.open_add_dialog();
                    }
                });
            });
    }

    fn connection_header(&mut self, ui: &mut Ui, colors: Palette) {
        ui.horizontal(|ui| {
            let status_color = if self.snapshot.connected {
                colors.green
            } else if self.busy {
                colors.muted
            } else {
                colors.accent
            };
            let (dot, _) = ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
            ui.painter().circle_filled(dot.center(), 3.0, status_color);
            let label = if self.snapshot.connected {
                "Connected"
            } else if self.busy {
                "Working…"
            } else {
                "Disconnected"
            };
            ui.label(RichText::new(label).size(12.0).color(colors.muted));
            if let Some((message, false)) = &self.message {
                ui.add_space(8.0);
                ui.label(RichText::new(message).size(11.0).color(colors.muted));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let connect_text = self.connect_label();
                if primary_button_sized(ui, connect_text, 104.0, !self.busy, colors).clicked() {
                    self.connect_action();
                }
                if pill_sized(ui, "Refresh", 82.0, false, self.can_refresh(), colors).clicked() {
                    self.send_command(WorkerCommand::Refresh);
                }
            });
        });
        if let Some((message, true)) = &self.message {
            ui.add_space(5.0);
            Frame::new()
                .fill(colors.card)
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(12, 6))
                .show(ui, |ui| {
                    ui.label(RichText::new(message).size(11.0).color(colors.accent));
                });
        }
    }

    fn overview(&mut self, ui: &mut Ui, colors: Palette) {
        let top_height = 226.0;
        let width = ui.available_width();
        let left_width = 220.0;
        let gap = 14.0;
        let right_width = (width - left_width - gap).max(320.0);
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                Vec2::new(left_width, top_height),
                Layout::top_down(Align::Center),
                |ui| {
                    ui.set_min_width(left_width);
                    ui.set_max_width(left_width);
                    self.product_hero(ui, colors);
                },
            );
            ui.add_space(gap);
            ui.allocate_ui_with_layout(
                Vec2::new(right_width, top_height),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_min_width(right_width);
                    ui.set_max_width(right_width);
                    self.anc_card(ui, colors, top_height);
                },
            );
        });
        ui.add_space(12.0);
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                Vec2::new(left_width, ui.available_height()),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_min_width(left_width);
                    ui.set_max_width(left_width);
                    self.spatial_card(ui, colors);
                    ui.add_space(16.0);
                    self.settings_card(ui, colors);
                },
            );
            ui.add_space(gap);
            ui.allocate_ui_with_layout(
                Vec2::new(right_width, ui.available_height()),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_min_width(right_width);
                    ui.set_max_width(right_width);
                    self.equalizer_card(ui, colors);
                },
            );
        });
    }

    fn product_hero(&mut self, ui: &mut Ui, colors: Palette) {
        if self.texture.is_none() {
            if let Ok(image) = image::load_from_memory(include_bytes!("../assets/Headphone.png")) {
                let image = image.to_rgba8();
                let size = [image.width() as usize, image.height() as usize];
                let color = egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw());
                self.texture = Some(ui.ctx().load_texture("headphone-product", color, Default::default()));
            }
        }
        if let Some(texture) = &self.texture {
            ui.add(
                egui::Image::new(texture)
                    .fit_to_exact_size(Vec2::new(210.0, 142.0))
                    .maintain_aspect_ratio(true),
            );
        } else {
            ui.add_space(130.0);
        }
        ui.label(RichText::new(self.selected_name()).font(medium_font(18.0)).color(colors.ink));
        ui.add_space(3.0);
        ui.horizontal(|ui| {
            let row_width = if self.snapshot.battery.charging { 112.0 } else { 60.0 };
            ui.add_space(((ui.available_width() - row_width) * 0.5).max(0.0));
            draw_battery_icon(ui, self.snapshot.battery.percent, self.snapshot.battery.charging, colors.green);
            let text = self
                .snapshot
                .battery
                .percent
                .map_or_else(|| "—".into(), |percent| format!("{percent}%"));
            ui.label(RichText::new(text).size(13.0).color(colors.ink));
            if self.snapshot.battery.percent.is_some() && self.snapshot.battery.charging {
                ui.label(RichText::new("Charging").size(11.0).color(colors.muted));
            }
        });
    }

    fn anc_card(&mut self, ui: &mut Ui, colors: Palette, min_height: f32) {
        card(ui, colors, |ui| {
            ui.set_min_height((min_height - 42.0).max(0.0));
            ui.label(RichText::new("Noise cancellation").font(medium_font(19.0)).color(colors.ink));
            ui.add_space(19.0);
            ui.horizontal(|ui| {
                let width = ui.available_width() / 3.0;
                for (mode, label, icon) in [
                    (4, "On", AncIcon::On),
                    (7, "Transparency", AncIcon::Transparency),
                    (5, "Off", AncIcon::Off),
                ] {
                    ui.allocate_ui_with_layout(Vec2::new(width, 90.0), Layout::top_down(Align::Center), |ui| {
                        let selected = match mode {
                            4 => self.snapshot.anc.is_some_and(|value| (1..=4).contains(&value)),
                            _ => self.snapshot.anc == Some(mode),
                        };
                        let enabled = self.can_anc();
                        let icon_color = if selected { colors.selected_ink } else { colors.muted };
                        let button = egui::Button::new("")
                        .fill(if selected { colors.selected } else { colors.raised })
                        .stroke(Stroke::new(1.0, if enabled { Color32::TRANSPARENT } else { colors.control_line }))
                        .corner_radius(CornerRadius::same(32));
                        let response = ui.add_enabled(enabled, button.min_size(Vec2::splat(64.0)));
                        draw_anc_icon(ui.painter(), response.rect, icon, icon_color);
                        if response.clicked() {
                            self.send_command(WorkerCommand::SetAnc(mode));
                        }
                        ui.add_space(6.0);
                        ui.label(RichText::new(label).size(12.0).color(colors.muted));
                    });
                }
            });
            if self.snapshot.anc.is_some_and(|mode| (1..=4).contains(&mode)) {
                ui.add_space(7.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Level").size(12.0).color(colors.muted));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let mut selected = self.snapshot.anc.unwrap_or(4);
                        egui::ComboBox::from_id_salt("anc-level")
                            .selected_text(anc_level_name(selected))
                            .width(165.0)
                            .show_ui(ui, |ui| {
                                for (value, label) in [(4, "Adaptive"), (1, "High"), (2, "Mid"), (3, "Low")] {
                                    if ui.selectable_value(&mut selected, value, label).changed() && self.can_anc() {
                                        self.send_command(WorkerCommand::SetAnc(value));
                                    }
                                }
                            });
                    });
                });
            }
        });
    }

    fn spatial_card(&self, ui: &mut Ui, colors: Palette) {
        card(ui, colors, |ui| {
            ui.label(RichText::new("Spatial audio").font(medium_font(19.0)).color(colors.ink));
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                let value = match self.snapshot.spatial {
                    Some(true) => "On",
                    Some(false) => "Off",
                    None => "Unavailable",
                };
                ui.label(RichText::new(value).color(colors.muted));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (icon, _) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::hover());
                    draw_spatial_icon(ui.painter(), icon, colors.muted);
                });
            });
            ui.add_space(7.0);
            ui.label(RichText::new("Managed in Nothing X").size(11.0).color(colors.muted));
        });
    }

    fn settings_card(&mut self, ui: &mut Ui, colors: Palette) {
        card(ui, colors, |ui| {
            ui.label(RichText::new("Settings").font(medium_font(19.0)).color(colors.ink));
            ui.add_space(18.0);
            let mut latency = self.snapshot.latency == Some(1);
            if toggle_row(ui, "Low latency", &mut latency, self.can_latency(), colors) {
                self.send_command(WorkerCommand::SetLatency(if latency { 1 } else { 2 }));
            }
            ui.add_space(12.0);
            let mut multipoint = self.snapshot.multipoint == Some(1);
            if toggle_row(ui, "Dual connection", &mut multipoint, self.can_multipoint(), colors) {
                self.send_command(WorkerCommand::SetMultipoint(u8::from(multipoint)));
            }
            ui.add_space(17.0);
            ui.painter().line_segment(
                [ui.cursor().min, Pos2::new(ui.cursor().min.x + ui.available_width(), ui.cursor().min.y)],
                Stroke::new(1.0, colors.line),
            );
            ui.add_space(13.0);
            let mut experimental = self.experimental;
            if toggle_row(ui, "Experimental controls", &mut experimental, true, colors) {
                self.experimental = experimental;
            }
        });
    }

    fn equalizer_card(&mut self, ui: &mut Ui, colors: Palette) {
        Frame::new()
            .fill(colors.card)
            .stroke(Stroke::new(1.0, colors.line))
            .corner_radius(CornerRadius::same(16))
            .inner_margin(Margin::symmetric(22, 16))
            .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Equaliser").font(medium_font(19.0)).color(colors.ink));
                    ui.add_space(2.0);
                    ui.label(RichText::new(self.preset_text()).size(11.0).color(colors.muted));
                });
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    if pill(ui, "Balanced", false, self.can_eq(), colors).clicked() {
                        self.send_command(WorkerCommand::SetBalanced);
                    }
                });
            });
            let draft = self.eq_dirty;
            let custom = self.profile_for_plot();
            let active = self.active_profile();
            eq_plot(ui, custom.as_ref(), active.as_ref(), draft, colors);
            ui.add_space(5.0);
            let enabled = self.can_edit_eq();
            let bands = self
                .snapshot
                .custom_eq
                .as_ref()
                .map(|profile| profile.bands.clone());
            let available = ui.available_width();
            let band_width = available / 8.0;
            ui.horizontal(|ui| {
                for index in 0..8 {
                    ui.allocate_ui_with_layout(
                        Vec2::new(band_width, 115.0),
                        Layout::top_down(Align::Center),
                        |ui| {
                            let gain = self.draft_gains.get(index).copied().unwrap_or(0.0);
                            ui.label(RichText::new(format!("{gain:+.1}")).monospace().size(11.0).color(colors.ink));
                            let mut value = gain;
                            let response = ui.add_enabled(
                                enabled,
                                egui::Slider::new(&mut value, -12.0..=12.0)
                                    .vertical()
                                    .step_by(0.5)
                                    .show_value(false)
                                    .trailing_fill(true),
                            );
                            if response.changed() {
                                self.draft_gains[index] = value;
                                self.eq_dirty = true;
                            }
                            let label = bands
                                .as_ref()
                                .and_then(|values| values.get(index))
                                .map(|band| frequency_label(band.frequency))
                                .unwrap_or_else(|| "—".into());
                            ui.label(RichText::new(label).size(10.0).color(colors.muted));
                        },
                    );
                }
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let hint = if !self.snapshot.connected {
                    "Connect to edit"
                } else if self.snapshot.spatial != Some(false) {
                    "Disable spatial audio to edit"
                } else if self.snapshot.custom_eq.is_none() {
                    "EQ unavailable"
                } else if self.eq_dirty {
                    "Unsaved"
                } else {
                    "Custom slot"
                };
                ui.label(RichText::new(hint).size(11.0).color(colors.muted));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if primary_button(ui, "Apply", self.can_eq() && self.eq_dirty, colors).clicked() {
                        self.dialog = Some(Dialog::ApplyEqualizer);
                    }
                    if pill(ui, "Reset", false, enabled, colors).clicked() {
                        self.reset_equalizer();
                    }
                });
            });
            });
    }

    fn preset_text(&self) -> String {
        match self.snapshot.preset {
            Some(0) => "Balanced".into(),
            Some(5) => "Custom".into(),
            Some(value) => format!("Device preset {value}"),
            None => "Not read".into(),
        }
    }

    fn device_page(&mut self, ui: &mut Ui, colors: Palette) {
        ui.label(RichText::new("Device & connection").font(medium_font(31.0)).color(colors.ink));
        ui.add_space(18.0);
        card(ui, colors, |ui| {
            ui.label(RichText::new(self.selected_name()).font(medium_font(19.0)).color(colors.ink));
            ui.add_space(9.0);
            let description = if self.devices.is_empty() {
                "Use Add device in the sidebar to select a paired Headphone (1).".into()
            } else {
                format!("{} saved device(s). Add or remove devices in the sidebar.", self.devices.len())
            };
            ui.label(RichText::new(description).size(11.0).color(colors.muted));
        });
        ui.add_space(16.0);
        ui.columns(2, |columns| {
            card(&mut columns[0], colors, |ui| {
                ui.label(RichText::new("About").font(medium_font(19.0)).color(colors.ink));
                ui.add_space(15.0);
                key_value(ui, "Firmware", &self.snapshot.firmware, colors);
                key_value(
                    ui,
                    "Control link",
                    if self.snapshot.connected { "RFCOMM / LIVE" } else { "OFFLINE" },
                    colors,
                );
                key_value(
                    ui,
                    "Address",
                    if self.snapshot.connected {
                        self.selected_device().map(PairedDevice::address_text).unwrap_or_else(|| "—".into())
                    } else {
                        "Not connected".into()
                    },
                    colors,
                );
                key_value(ui, "Codec preference", &self.snapshot.codec, colors);
            });
            card(&mut columns[1], colors, |ui| {
                ui.label(RichText::new("Battery").font(medium_font(19.0)).color(colors.ink));
                ui.add_space(15.0);
                key_value(ui, "Windows", battery_percent(self.snapshot.battery.windows_percent), colors);
                key_value(ui, "NT LINK", battery_percent(self.snapshot.battery.protocol_percent), colors);
                key_value(ui, "Displayed source", self.snapshot.battery.source, colors);
                key_value(ui, "Updated", &self.snapshot.last_read, colors);
                if self.snapshot.battery.disagrees() {
                    ui.add_space(5.0);
                    ui.label(
                        RichText::new("The readings differ. Windows is shown on Overview.")
                            .size(11.0)
                            .color(colors.accent),
                    );
                }
            });
        });
        ui.add_space(16.0);
        card(ui, colors, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Diagnostics").font(medium_font(19.0)).color(colors.ink));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if pill(ui, "Save", false, true, colors).clicked() {
                        self.open_export();
                    }
                });
            });
            ui.add_space(12.0);
            let journal = self.journal.iter().cloned().collect::<Vec<_>>().join("\n");
            Frame::new()
                .fill(colors.raised)
                .corner_radius(CornerRadius::same(9))
                .inner_margin(Margin::same(11))
                .show(ui, |ui| {
                    egui::ScrollArea::vertical().max_height(140.0).show(ui, |ui| {
                        ui.label(RichText::new(journal).monospace().size(11.0).color(colors.muted));
                    });
                });
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if pill_sized(ui, "Bluetooth settings", 150.0, false, true, colors).clicked()
                    && let Err(error) = open_bluetooth_settings()
                {
                    self.status(format!("Could not open Windows Bluetooth settings: {error}"), true);
                }
                if pill_sized(ui, "Sound settings", 132.0, false, true, colors).clicked()
                    && let Err(error) = open_sound_settings()
                {
                    self.status(format!("Could not open Windows sound settings: {error}"), true);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("TX {} / RX {}", self.snapshot.transmitted, self.snapshot.received))
                            .monospace()
                            .size(10.0)
                            .color(colors.muted),
                    );
                });
            });
        });
    }

    fn empty_device_panel(&mut self, ui: &mut Ui, colors: Palette) {
        ui.centered_and_justified(|ui| {
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("No devices available").font(medium_font(25.0)).color(colors.ink));
                ui.add_space(8.0);
                ui.label(RichText::new("Add a device to get started.").color(colors.muted));
                ui.add_space(16.0);
                if primary_button(ui, "+  Add device", !self.busy && !self.scanning, colors).clicked() {
                    self.open_add_dialog();
                }
            });
        });
    }

    fn show_dialog(&mut self, context: &egui::Context, colors: Palette) {
        let Some(dialog) = self.dialog.clone() else {
            return;
        };
        let screen = context.viewport_rect();
        egui::Area::new(Id::unique("modal-blocker"))
            .order(egui::Order::Middle)
            .movable(false)
            .fixed_pos(screen.min)
            .show(context, |ui| {
                let blocker = Rect::from_min_size(screen.min, screen.size());
                let _ = ui.allocate_rect(blocker, Sense::click_and_drag());
                ui.painter().rect_filled(blocker, 0.0, Color32::from_black_alpha(150));
            });
        let frame = Frame::new()
            .fill(colors.card)
            .stroke(Stroke::new(1.0, colors.control_line))
            .corner_radius(CornerRadius::same(16))
            .inner_margin(Margin::same(26));
        let title = match dialog {
            Dialog::AddDevice => "Add a device",
            Dialog::Remove(_) => "Remove device?",
            Dialog::SwitchDevice(_) | Dialog::Disconnect => "Discard unsaved curve?",
            Dialog::ApplyEqualizer => "Apply custom EQ?",
            Dialog::ExportDiagnostics => "Save diagnostics",
        };
        egui::Window::new(title)
            .id(Id::unique("main-modal"))
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .title_bar(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .frame(frame)
            .default_width(match dialog { Dialog::AddDevice => 500.0, _ => 440.0 })
            .show(context, |ui| match dialog {
                Dialog::AddDevice => self.add_device_dialog(ui, colors),
                Dialog::Remove(address) => self.remove_dialog(ui, address, colors),
                Dialog::SwitchDevice(_) | Dialog::Disconnect => self.discard_dialog(ui, colors),
                Dialog::ApplyEqualizer => self.apply_eq_dialog(ui, colors),
                Dialog::ExportDiagnostics => self.export_dialog(ui, colors),
            });
    }

    fn add_device_dialog(&mut self, ui: &mut Ui, colors: Palette) {
        ui.label(RichText::new("Select a Headphone (1) paired with this PC.").color(colors.muted));
        ui.add_space(14.0);
        ui.label(RichText::new(&self.picker_status).size(11.0).color(colors.muted));
        ui.add_space(10.0);
        if self.candidates.is_empty() && !self.scanning {
            Frame::new()
                .fill(colors.raised)
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(14))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("Pair your headphones in Windows Bluetooth settings, then search again. This app currently supports Headphone (1).")
                            .color(colors.muted),
                    );
                });
        } else {
            egui::ScrollArea::vertical().max_height(230.0).show(ui, |ui| {
                for device in self.candidates.clone() {
                    let selected = self.candidate_address == Some(device.address);
                    let text_color = if selected { colors.selected_ink } else { colors.ink };
                    let response = ui.add_sized(
                        Vec2::new(ui.available_width(), 60.0),
                        egui::Button::new(
                            RichText::new(format!("{}\n{}", device.display_name(), device.address_text()))
                                .size(13.0)
                                .color(text_color),
                        )
                        .selected(selected)
                        .fill(if selected { colors.selected } else { colors.raised })
                        .stroke(Stroke::new(
                            1.0,
                            if selected { colors.selected } else { colors.control_line },
                        ))
                        .corner_radius(CornerRadius::same(8)),
                    );
                    if response.clicked() {
                        self.candidate_address = Some(device.address);
                    }
                }
            });
        }
        ui.add_space(12.0);
        if pill_sized(ui, "Open Bluetooth settings", 176.0, false, true, colors).clicked()
            && let Err(error) = open_bluetooth_settings()
        {
            self.picker_status = format!("Could not open Bluetooth settings: {error}");
        }
        ui.add_space(16.0);
        ui.horizontal(|ui| {
            if pill(ui, "Search again", false, !self.scanning, colors).clicked() {
                self.picker_status = "Looking for paired Headphone (1) devices…".into();
                let _ = self.worker.commands.send(WorkerCommand::Discover(DiscoveryPurpose::AddDevice));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if primary_button(ui, "Add device", self.candidate_address.is_some() && !self.scanning, colors).clicked() {
                    self.add_selected_candidate();
                }
                if pill(ui, "Cancel", false, true, colors).clicked() {
                    self.dialog = None;
                }
            });
        });
    }

    fn remove_dialog(&mut self, ui: &mut Ui, address: u64, colors: Palette) {
        let name = self
            .devices
            .iter()
            .find(|device| device.address == address)
            .map(|device| device.name.as_str())
            .unwrap_or("this device");
        ui.label(RichText::new(format!("Remove {name} from Nothing Desktop?")).color(colors.ink));
        ui.add_space(10.0);
        ui.label(
            RichText::new("This only removes it from the app. Windows pairing stays intact. Removing the selected device disconnects its control link and discards any unsaved EQ draft.")
                .size(11.0)
                .color(colors.muted),
        );
        ui.add_space(19.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let remove = pill(ui, "Remove device", false, !self.busy, colors);
            if remove.clicked() {
                self.confirm_dialog();
            }
            if pill(ui, "Cancel", false, true, colors).clicked() {
                self.dialog = None;
            }
        });
    }

    fn discard_dialog(&mut self, ui: &mut Ui, colors: Palette) {
        ui.label(RichText::new("This will discard the unsaved EQ draft.").color(colors.ink));
        ui.add_space(9.0);
        ui.label(RichText::new("Your stored headphone curve has not changed.").size(11.0).color(colors.muted));
        ui.add_space(18.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if primary_button(ui, "Discard draft", true, colors).clicked() {
                self.confirm_dialog();
            }
            if pill(ui, "Cancel", false, true, colors).clicked() {
                self.dialog = None;
            }
        });
    }

    fn apply_eq_dialog(&mut self, ui: &mut Ui, colors: Palette) {
        ui.label(RichText::new("Replace the headphone’s stored custom curve and activate it?").color(colors.ink));
        ui.add_space(9.0);
        ui.label(
            RichText::new("This experimental feature verifies the stored values, not the audible effect. The saved curve keeps the headphone’s frequencies, filter types, Q values, and preamp.")
                .size(11.0)
                .color(colors.muted),
        );
        ui.add_space(18.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if primary_button(ui, "Apply custom EQ", true, colors).clicked() {
                self.confirm_dialog();
            }
            if pill(ui, "Cancel", false, true, colors).clicked() {
                self.dialog = None;
            }
        });
    }

    fn export_dialog(&mut self, ui: &mut Ui, colors: Palette) {
        ui.label(RichText::new("Choose where to save this local diagnostics file.").color(colors.muted));
        ui.add_space(12.0);
        ui.add(egui::TextEdit::singleline(&mut self.diagnostics_path).desired_width(f32::INFINITY));
        ui.add_space(17.0);
        ui.horizontal(|ui| {
            if primary_button(ui, "Save", true, colors).clicked() {
                self.confirm_dialog();
            }
            if pill(ui, "Cancel", false, true, colors).clicked() {
                self.dialog = None;
            }
        });
    }

}

impl eframe::App for NothingApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let context = ui.ctx().clone();
        self.handle_worker_events();
        self.handle_close_request(&context);
        if context.input(|input| input.key_pressed(egui::Key::Escape)) && self.dialog.is_some() {
            self.dialog = None;
        }
        self.sync_modal_polling();
        let colors = self.colors();
        egui::CentralPanel::default()
            .frame(Frame::new().fill(colors.page).inner_margin(Margin::ZERO))
            .show(ui, |ui| {
                self.titlebar(ui, &context, colors);
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        Vec2::new(SIDEBAR_WIDTH, ui.available_height()),
                        Layout::top_down(Align::Min),
                        |ui| self.sidebar(ui, colors),
                    );
                    if ui.available_width() > 0.0 {
                        ui.allocate_ui_with_layout(
                            ui.available_size(),
                            Layout::top_down(Align::Min),
                            |ui| {
                                if self.devices.is_empty() {
                                    self.empty_device_panel(ui, colors);
                                } else {
                                    ui.set_max_width(CONTENT_MAX_WIDTH);
                                    ui.add_space(10.0);
                                    self.connection_header(ui, colors);
                                    ui.add_space(12.0);
                                    match self.page {
                                        Page::Overview => self.overview(ui, colors),
                                        Page::Device => self.device_page(ui, colors),
                                    }
                                }
                            },
                        );
                    }
                });
            });
        self.show_dialog(&context, colors);
        self.window_controls(&context, colors);
    }
}

fn card(ui: &mut Ui, colors: Palette, content: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(colors.card)
        .stroke(Stroke::new(1.0, colors.line))
        .corner_radius(CornerRadius::same(16))
        .inner_margin(Margin::symmetric(22, 20))
        .show(ui, content);
}

fn pill(ui: &mut Ui, label: impl Into<String>, selected: bool, enabled: bool, colors: Palette) -> egui::Response {
    let label = label.into();
    let text = if !enabled {
        colors.disabled_ink
    } else if selected {
        colors.selected_ink
    } else {
        colors.ink
    };
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(label).size(12.0).color(text))
            .fill(if selected { colors.selected } else { colors.raised })
            .stroke(Stroke::new(0.0, Color32::TRANSPARENT))
            .corner_radius(CornerRadius::same(22)),
    )
}

fn pill_sized(
    ui: &mut Ui,
    label: impl Into<String>,
    width: f32,
    selected: bool,
    enabled: bool,
    colors: Palette,
) -> egui::Response {
    let label = label.into();
    let text = if !enabled {
        colors.disabled_ink
    } else if selected {
        colors.selected_ink
    } else {
        colors.ink
    };
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(label).size(12.0).color(text))
            .min_size(Vec2::new(width, 34.0))
            .fill(if selected { colors.selected } else { colors.raised })
            .stroke(Stroke::new(0.0, Color32::TRANSPARENT))
            .corner_radius(CornerRadius::same(22)),
    )
}

fn primary_button(ui: &mut Ui, label: impl Into<String>, enabled: bool, colors: Palette) -> egui::Response {
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(label.into()).size(12.0).color(if enabled { colors.selected_ink } else { colors.disabled_ink }))
            .fill(if enabled { colors.selected } else { colors.disabled_fill })
            .stroke(Stroke::new(0.0, Color32::TRANSPARENT))
            .corner_radius(CornerRadius::same(22)),
    )
}

fn primary_button_sized(
    ui: &mut Ui,
    label: impl Into<String>,
    width: f32,
    enabled: bool,
    colors: Palette,
) -> egui::Response {
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(label.into()).size(12.0).color(if enabled {
            colors.selected_ink
        } else {
            colors.disabled_ink
        }))
        .min_size(Vec2::new(width, 34.0))
        .fill(if enabled { colors.selected } else { colors.disabled_fill })
        .stroke(Stroke::new(0.0, Color32::TRANSPARENT))
        .corner_radius(CornerRadius::same(22)),
    )
}

fn chrome_button(ui: &mut Ui, icon: ChromeIcon, colors: Palette) -> egui::Response {
    let response = ui.add_sized(
        Vec2::new(42.0, 40.0),
        egui::Button::new("")
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::new(0.0, Color32::TRANSPARENT))
            .corner_radius(CornerRadius::same(4)),
    );
    draw_chrome_icon(ui.painter(), response.rect, icon, colors);
    response
}

fn draw_chrome_icon(painter: &egui::Painter, button: Rect, icon: ChromeIcon, colors: Palette) {
    let center = button.center();
    let ink = colors.ink;
    let stroke = Stroke::new(1.45, ink);
    match icon {
        ChromeIcon::Sun => {
            painter.circle_stroke(center, 4.0, stroke);
            for index in 0..8 {
                let angle = std::f32::consts::TAU * index as f32 / 8.0;
                let direction = Vec2::new(angle.cos(), angle.sin());
                painter.line_segment(
                    [center + direction * 7.0, center + direction * 9.5],
                    stroke,
                );
            }
        }
        ChromeIcon::Moon => {
            painter.circle_filled(center, 7.0, ink);
            painter.circle_filled(center + Vec2::new(3.2, -3.2), 5.8, colors.page);
        }
        ChromeIcon::Minimize => {
            painter.line_segment(
                [center + Vec2::new(-6.0, 5.0), center + Vec2::new(6.0, 5.0)],
                stroke,
            );
        }
        ChromeIcon::Close => {
            painter.line_segment(
                [center + Vec2::new(-5.0, -5.0), center + Vec2::new(5.0, 5.0)],
                stroke,
            );
            painter.line_segment(
                [center + Vec2::new(5.0, -5.0), center + Vec2::new(-5.0, 5.0)],
                stroke,
            );
        }
    }
}

fn draw_headphones_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let stroke = Stroke::new(1.6, color);
    let left = rect.left() + 5.0;
    let right = rect.right() - 5.0;
    let top = rect.top() + 2.0;
    let points = (0..=12)
        .map(|index| {
            let t = index as f32 / 12.0;
            let x = left + (right - left) * t;
            let side = 2.0 * t - 1.0;
            Pos2::new(x, top + side * side * 7.0)
        })
        .collect();
    painter.add(Shape::line(points, stroke));
    for x in [left - 3.0, right - 2.0] {
        painter.rect_stroke(
            Rect::from_min_size(Pos2::new(x, top + 8.0), Vec2::new(5.0, rect.height() - 12.0)),
            CornerRadius::same(2),
            stroke,
            egui::StrokeKind::Inside,
        );
    }
}

fn draw_trash_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let center = rect.center();
    let stroke = Stroke::new(1.35, color);
    painter.line_segment(
        [Pos2::new(center.x - 6.0, center.y - 5.0), Pos2::new(center.x + 6.0, center.y - 5.0)],
        stroke,
    );
    painter.line_segment(
        [Pos2::new(center.x - 2.5, center.y - 8.0), Pos2::new(center.x + 2.5, center.y - 8.0)],
        stroke,
    );
    painter.rect_stroke(
        Rect::from_min_max(Pos2::new(center.x - 4.5, center.y - 3.0), Pos2::new(center.x + 4.5, center.y + 7.0)),
        CornerRadius::same(1),
        stroke,
        egui::StrokeKind::Inside,
    );
    for x in [-1.5, 1.5] {
        painter.line_segment(
            [Pos2::new(center.x + x, center.y - 1.0), Pos2::new(center.x + x, center.y + 5.0)],
            Stroke::new(1.0, color),
        );
    }
}

fn draw_anc_icon(painter: &egui::Painter, button: Rect, icon: AncIcon, color: Color32) {
    let center = button.center();
    let stroke = Stroke::new(1.8, color);
    match icon {
        AncIcon::On => {
            draw_headphones_icon(
                painter,
                Rect::from_center_size(center, Vec2::new(26.0, 30.0)),
                color,
            );
        }
        AncIcon::Transparency => {
            painter.circle_filled(center, 2.2, color);
            draw_arc(painter, center, 8.0, -1.1, 1.1, stroke);
            draw_arc(painter, center, 8.0, std::f32::consts::PI - 1.1, std::f32::consts::PI + 1.1, stroke);
            draw_arc(painter, center, 14.0, -0.8, 0.8, stroke);
            draw_arc(
                painter,
                center,
                14.0,
                std::f32::consts::PI - 0.8,
                std::f32::consts::PI + 0.8,
                stroke,
            );
        }
        AncIcon::Off => {
            painter.circle_stroke(center, 10.0, stroke);
            painter.line_segment(
                [center + Vec2::new(-7.0, -7.0), center + Vec2::new(7.0, 7.0)],
                stroke,
            );
        }
    }
}

fn draw_spatial_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let center = rect.center();
    let stroke = Stroke::new(1.4, color);
    painter.circle_filled(center, 2.0, color);
    for radius in [7.0, 12.0] {
        draw_arc(painter, center, radius, -1.0, 1.0, stroke);
        draw_arc(
            painter,
            center,
            radius,
            std::f32::consts::PI - 1.0,
            std::f32::consts::PI + 1.0,
            stroke,
        );
    }
}

fn draw_arc(painter: &egui::Painter, center: Pos2, radius: f32, start: f32, end: f32, stroke: Stroke) {
    let points = (0..=12)
        .map(|index| {
            let angle = start + (end - start) * index as f32 / 12.0;
            center + Vec2::new(angle.cos(), angle.sin()) * radius
        })
        .collect();
    painter.add(Shape::line(points, stroke));
}

fn toggle_row(ui: &mut Ui, label: &str, value: &mut bool, enabled: bool, colors: Palette) -> bool {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 28.0), Sense::click());
    let value = if response.clicked() && enabled { *value = !*value; *value } else { *value };
    let text_color = if enabled { colors.muted } else { colors.disabled_ink };
    ui.painter().text(
        Pos2::new(rect.left(), rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::new(13.0, FontFamily::Proportional),
        text_color,
    );
    let track = Rect::from_center_size(Pos2::new(rect.right() - 22.0, rect.center().y), Vec2::new(44.0, 25.0));
    ui.painter().rect_filled(
        track,
        CornerRadius::same(13),
        if value { colors.selected } else { colors.raised },
    );
    ui.painter().rect_stroke(
        track,
        CornerRadius::same(13),
        Stroke::new(1.0, colors.control_line),
        egui::StrokeKind::Inside,
    );
    let x = if value { track.right() - 12.0 } else { track.left() + 12.0 };
    ui.painter().circle_filled(
        Pos2::new(x, track.center().y),
        9.5,
        if value { colors.selected_ink } else { colors.muted },
    );
    let clicked = response.clicked();
    if !enabled {
        let _ = response.on_hover_text("Enable Experimental controls to use this firmware-dependent setting.");
    }
    clicked && enabled
}

fn draw_battery_icon(ui: &mut Ui, percent: Option<u8>, charging: bool, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(24.0, 17.0), Sense::hover());
    let painter = ui.painter();
    let outline = Rect::from_min_size(rect.min + Vec2::new(1.0, 3.0), Vec2::new(19.0, 11.0));
    let color = if percent.is_some_and(|level| level < 20) { Color32::from_rgb(240, 103, 55) } else { color };
    painter.rect_stroke(outline, CornerRadius::same(2), Stroke::new(1.2, color), egui::StrokeKind::Inside);
    painter.rect_filled(
        Rect::from_min_size(Pos2::new(outline.right() + 1.0, outline.center().y - 2.0), Vec2::new(2.0, 4.0)),
        CornerRadius::same(1),
        color,
    );
    if let Some(level) = percent {
        let fill = (15.0 * f32::from(level) / 100.0).clamp(0.0, 15.0);
        painter.rect_filled(
            Rect::from_min_size(outline.min + Vec2::new(2.0, 2.0), Vec2::new(fill, 7.0)),
            CornerRadius::same(1),
            color,
        );
    }
    if charging {
        let center = rect.center();
        let bolt = vec![
            Pos2::new(center.x + 1.0, center.y - 7.0),
            Pos2::new(center.x - 3.0, center.y + 1.0),
            Pos2::new(center.x, center.y + 1.0),
            Pos2::new(center.x - 1.0, center.y + 7.0),
            Pos2::new(center.x + 4.0, center.y - 1.0),
            Pos2::new(center.x + 1.0, center.y - 1.0),
        ];
        painter.add(Shape::convex_polygon(bolt, colors_contrast(color), Stroke::NONE));
    }
}

fn colors_contrast(color: Color32) -> Color32 {
    if color == Color32::WHITE { Color32::BLACK } else { Color32::WHITE }
}

fn eq_plot(
    ui: &mut Ui,
    curve: Option<&EqualizerProfile>,
    active: Option<&EqualizerProfile>,
    draft: bool,
    colors: Palette,
) {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 120.0), Sense::hover());
    let painter = ui.painter_at(rect);
    if rect.width() < 90.0 {
        return;
    }
    let plot = Rect::from_min_max(
        Pos2::new(rect.left() + 34.0, rect.top() + 17.0),
        Pos2::new(rect.right() - 12.0, rect.bottom() - 29.0),
    );
    let x_at = |frequency: f64| plot.left() + (EqualizerResponse::position_at(frequency) as f32) * plot.width();
    let y_at = |db: f64| plot.top() + ((18.0 - db) / 36.0) as f32 * plot.height();
    for db in [-12.0, 0.0, 12.0] {
        let y = y_at(db);
        painter.line_segment(
            [Pos2::new(plot.left(), y), Pos2::new(plot.right(), y)],
            Stroke::new(if db == 0.0 { 1.0 } else { 0.5 }, colors.line),
        );
        painter.text(
            Pos2::new(plot.left() - 8.0, y),
            Align2::RIGHT_CENTER,
            format!("{db:+.0}").replace("+0", "0"),
            FontId::proportional(10.0),
            colors.muted,
        );
    }
    for frequency in [20.0, 100.0, 1000.0, 10000.0, 20000.0] {
        let x = x_at(frequency);
        let mut y = plot.top();
        while y < plot.bottom() {
            let end = (y + 3.0).min(plot.bottom());
            painter.line_segment([Pos2::new(x, y), Pos2::new(x, end)], Stroke::new(0.5, colors.line));
            y += 6.0;
        }
        let label = match frequency as u32 {
            1000 => "1k".into(),
            10000 => "10k".into(),
            20000 => "20k".into(),
            value => value.to_string(),
        };
        painter.text(
            Pos2::new(if frequency == 20000.0 { x - 15.0 } else { x }, plot.bottom() + 12.0),
            if frequency == 20000.0 { Align2::RIGHT_CENTER } else { Align2::CENTER_CENTER },
            label,
            FontId::proportional(10.0),
            colors.muted,
        );
    }
    let Some(curve) = curve else {
        painter.text(
            Pos2::new(plot.left() + 10.0, plot.top() + 12.0),
            Align2::LEFT_CENTER,
            "Connect to load EQ",
            FontId::proportional(12.0),
            colors.muted,
        );
        return;
    };
    let samples = ((plot.width() as usize * 2).clamp(320, 2000)).max(320);
    let points = sample_curve(curve, samples, plot, y_at);
    let mut fill_points = vec![Pos2::new(plot.left(), y_at(0.0))];
    fill_points.extend(points.iter().copied());
    fill_points.push(Pos2::new(plot.right(), y_at(0.0)));
    painter.add(Shape::convex_polygon(
        fill_points,
        Color32::from_rgba_unmultiplied(colors.accent.r(), colors.accent.g(), colors.accent.b(), 28),
        Stroke::NONE,
    ));
    if let Some(active) = active {
        let points = sample_curve(active, samples, plot, y_at);
        for pair in points.windows(2).step_by(3) {
            if pair.len() == 2 {
                painter.line_segment([pair[0], pair[1]], Stroke::new(1.0, colors.muted));
            }
        }
    }
    painter.add(Shape::line(points.clone(), Stroke::new(1.8, colors.accent)));
    for band in &curve.bands {
        let db = EqualizerResponse::decibels(curve, f64::from(band.frequency)).unwrap_or(0.0);
        painter.circle_filled(Pos2::new(x_at(f64::from(band.frequency)), y_at(db)), 3.2, colors.accent);
        painter.circle_stroke(
            Pos2::new(x_at(f64::from(band.frequency)), y_at(db)),
            3.2,
            Stroke::new(1.0, colors.ink),
        );
    }
    if let Some(position) = response.hover_pos().filter(|position| plot.contains(*position)) {
        let ratio = f64::from((position.x - plot.left()) / plot.width());
        let frequency = EqualizerResponse::frequency_at(ratio);
        let db = EqualizerResponse::decibels(curve, frequency).unwrap_or(0.0);
        let mut y = plot.top();
        while y < plot.bottom() {
            painter.line_segment(
                [Pos2::new(position.x, y), Pos2::new(position.x, (y + 3.0).min(plot.bottom()))],
                Stroke::new(1.0, colors.muted),
            );
            y += 6.0;
        }
        painter.circle_filled(Pos2::new(position.x, y_at(db)), 4.0, colors.accent);
        response.on_hover_text(format!("{frequency:.0} Hz   {db:+.1} dB"));
    } else {
        let _ = response.on_hover_text("Modeled EQ response at 48 kHz, not a live audio spectrum or acoustic measurement.");
    }
    painter.text(
        Pos2::new(plot.left(), rect.top() + 2.0),
        Align2::LEFT_CENTER,
        if draft { "Draft" } else { "Custom slot" },
        FontId::proportional(10.0),
        colors.muted,
    );
    if active.is_some() {
        painter.text(
            Pos2::new(plot.right(), rect.top() + 2.0),
            Align2::RIGHT_CENTER,
            "Dashed: active",
            FontId::proportional(10.0),
            colors.muted,
        );
    }
}

fn sample_curve(
    profile: &EqualizerProfile,
    samples: usize,
    plot: Rect,
    y_at: impl Fn(f64) -> f32,
) -> Vec<Pos2> {
    (0..=samples)
        .map(|index| {
            let position = index as f64 / samples as f64;
            let frequency = EqualizerResponse::frequency_at(position);
            let db = EqualizerResponse::decibels(profile, frequency).unwrap_or(0.0);
            Pos2::new(plot.left() + position as f32 * plot.width(), y_at(db))
        })
        .collect()
}

fn key_value(ui: &mut Ui, label: &str, value: impl AsRef<str>, colors: Palette) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).color(colors.muted));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(value.as_ref()).color(colors.ink));
        });
    });
    ui.add_space(9.0);
}

fn battery_percent(percent: Option<u8>) -> String {
    percent.map_or_else(|| "Unavailable".into(), |value| format!("{value}%"))
}

fn anc_level_name(mode: u8) -> &'static str {
    match mode {
        1 => "High",
        2 => "Mid",
        3 => "Low",
        _ => "Adaptive",
    }
}

fn frequency_label(frequency: f32) -> String {
    if frequency >= 1000.0 {
        let value = frequency / 1000.0;
        format!("{value:.2}k").trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        format!("{frequency:.0}")
    }
}

fn medium_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("Space Grotesk Medium".into()))
}

fn now_text() -> String {
    crate::windows_native::local_time_string()
}

fn date_stamp() -> String {
    crate::windows_native::local_date_stamp()
}
