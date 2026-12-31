use std::{
    fmt::{Debug, Display},
    net::{IpAddr, Ipv4Addr},
    sync::Arc,
    time::Duration,
};

use cpal::{
    Device, Host,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use iroh::SecretKey;
use local_ip_address::list_afinet_netifas;
use notify_rust::Notification;
use tokio::sync::mpsc::Sender;

use cosmic::{
    Application, ApplicationExt, Element,
    app::{Core, Settings, Task},
    executor,
    iced::{Size, Subscription, futures::StreamExt, widget::scrollable, window},
    theme,
    widget::markdown,
};

#[cfg(target_os = "linux")]
use cpal::HostId;

use super::{
    message::{AppMsg, ConfigMsg},
    tray::{SystemTrayMsg, TrayAction, TrayMenuState},
    view::{main_window, settings_window},
    wave::AudioWave,
};

use crate::{
    audio::{AudioPacketFormat, AudioProcessParams, playout},
    config::{
        AppTheme, AudioFormat, ChannelCount, Config, ConnectionMode, NetworkAdapter, SampleRate,
    },
    fl,
    metrics::{MetricsSnapshot, StreamMetrics},
    single_instance,
    streamer::{self, ConnectOption, DEFAULT_PC_PORT, StreamerCommand, StreamerMsg},
    ui::{
        tray::SystemTray,
        view::{SCROLLABLE_ID, about_window, export_info_window},
    },
    utils::APP_ID,
    window_icon,
};
use zconf::ConfigManager;

pub fn run_ui(flags: Flags) {
    let settings = Settings::default()
        .no_main_window(true)
        .theme(to_cosmic_theme(&flags.config.data().theme));

    cosmic::app::run::<AppState>(settings, flags).unwrap();
}

#[derive(Clone)]
pub struct AudioDevice {
    pub device: Device,
    pub name: String,
    pub id: String,
}

impl Debug for AudioDevice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioDevice")
            .field("name", &self.name)
            .finish()
    }
}

impl Display for AudioDevice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.name)
    }
}

impl PartialEq for AudioDevice {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl AudioDevice {
    fn new(device: Device) -> anyhow::Result<Self> {
        let desc = device.description()?;
        let id = device.id()?;

        Ok(Self {
            name: desc
                .extended()
                .next()
                .map(String::from)
                .unwrap_or(desc.name().to_owned()),
            id: id.to_string(),
            device,
        })
    }
}

/// Lists the output devices of a host, or returns a message for the log.
fn get_audio_devices(
    audio_host: &impl HostTrait<Device = Device>,
) -> Result<Vec<AudioDevice>, String> {
    match audio_host.output_devices() {
        Ok(devices) => Ok(devices
            .filter_map(|device| AudioDevice::new(device).ok())
            .collect()),
        Err(e) => {
            let message = format!("Failed to list audio devices: {e}");
            error!("{message}");
            Err(message)
        }
    }
}

/// capacity of the buffer between the network and the player, the player keeps
/// the actual latency at `Config::target_latency_ms`
const SHARED_BUF_SIZE_S: f32 = 2.;
const METRICS_REFRESH_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionState {
    Default,
    WaitingOnStatus,
    Connected,
    Listening,
}

fn tray_menu_state(connection_state: ConnectionState) -> TrayMenuState {
    let mut menu_state = match connection_state {
        ConnectionState::Default => TrayMenuState {
            connect_enabled: true,
            stop_enabled: false,
            action: TrayAction::Connect,
            ..Default::default()
        },
        ConnectionState::WaitingOnStatus => TrayMenuState {
            connect_enabled: false,
            stop_enabled: false,
            action: TrayAction::None,
            ..Default::default()
        },
        ConnectionState::Listening => TrayMenuState {
            connect_enabled: false,
            stop_enabled: true,
            action: TrayAction::StopListening,
            ..Default::default()
        },
        ConnectionState::Connected => TrayMenuState {
            connect_enabled: false,
            stop_enabled: true,
            action: TrayAction::Disconnect,
            ..Default::default()
        },
    };

    menu_state.status = match connection_state {
        ConnectionState::Default => fl!("state_disconnected"),
        ConnectionState::WaitingOnStatus => fl!("waiting"),
        ConnectionState::Listening => fl!("state_listening"),
        ConnectionState::Connected => fl!("state_connected"),
    };

    menu_state.stop_label = match menu_state.action {
        TrayAction::StopListening => fl!("tray_stop_listening"),
        _ => fl!("tray_disconnect"),
    };

    menu_state
}

pub struct Stream {
    pub stream: cpal::Stream,
    /// Runtime audio PC side configuration
    pub config: AudioPacketFormat,
}

pub struct AppState {
    core: Core,
    pub streamer: Option<Sender<StreamerCommand>>,
    pub config: ConfigManager<Config>,
    #[cfg(target_os = "linux")]
    pub available_hosts: Vec<HostId>,
    pub audio_host: Host,
    pub audio_devices: Vec<AudioDevice>,
    pub audio_device: Option<cpal::Device>,
    pub audio_stream: Option<Stream>,
    pub audio_wave: AudioWave,
    pub stream_metrics: Option<Arc<StreamMetrics>>,
    pub metrics_snapshot: MetricsSnapshot,
    pub connection_state: ConnectionState,
    pub network_adapters: Vec<NetworkAdapter>,
    pub network_adapter: Option<NetworkAdapter>,
    pub port_input: String,
    pub main_window: Option<CustomWindow>,
    pub settings_window: Option<CustomWindow>,
    pub about_window: Option<CustomWindow>,
    pub export_info_window: Option<CustomWindow>,
    pub logs: Vec<markdown::Item>,
    log_path: String,
    pub system_tray: Option<SystemTray>,
    has_shown_minimize_notification: bool,
    launched_automatically: bool,
    pub endpoint_id: Option<String>,
    pub qr_data: Option<cosmic::widget::qr_code::Data>,
}

pub struct CustomWindow {
    pub window_id: window::Id,
}

impl AppState {
    fn send_command(&self, cmd: StreamerCommand) {
        self.streamer.as_ref().unwrap().blocking_send(cmd).unwrap();
    }

    // Builds the deep link the phone app opens, carrying the connection info as JSON.
    fn connection_url(&self) -> String {
        let config = self.config.data();
        let mode = config.connection_mode;
        let mut info = serde_json::json!({
            "mode": mode.to_string().to_lowercase(),
            "ip": config.ip.map(|ip| ip.to_string()),
            "port": config.port,
        });
        if mode == ConnectionMode::Quic {
            info["endpoint_id"] = serde_json::json!(self.endpoint_id);
        }

        let scheme = if cfg!(debug_assertions) {
            "androidmic-dev"
        } else {
            "androidmic"
        };
        let mut url = format!("{scheme}://connect?data=");
        // urlencode the string
        for byte in info.to_string().bytes() {
            if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
                url.push(byte as char);
            } else {
                url.push_str(&format!("%{byte:02X}"));
            }
        }
        url
    }

    fn update_audio_stream(&mut self) -> Task<AppMsg> {
        if self.connection_state != ConnectionState::Connected {
            return Task::none();
        }
        let (producer, consumer) = playout::channel(self.get_shared_buf_size());
        let config = self.config.data().clone();
        let metrics = self.stream_metrics.clone();

        match self.create_audio_stream(consumer, true, metrics.clone()) {
            Ok(audio_config) => {
                self.send_command(StreamerCommand::ReconfigureStream {
                    buff: producer,
                    audio_params: AudioProcessParams::new(audio_config, config),
                    is_window_visible: self.main_window.is_some(),
                    metrics,
                });

                Task::none()
            }
            Err(e) => {
                error!("failed to start audio stream: {e}");
                let _ = self.disconnect();
                self.add_log(&e.to_string())
            }
        }
    }

    fn add_log(&mut self, log: &str) -> Task<AppMsg> {
        self.logs.extend(markdown::parse(log));
        scrollable::snap_to(
            SCROLLABLE_ID.clone(),
            scrollable::RelativeOffset::END.into(),
        )
    }

    fn get_shared_buf_size(&self) -> usize {
        // in samples, the player reads interleaved f32 frames
        let size = ((self.config.data().sample_rate.to_number() as f32
            * self.config.data().channel_count.to_number() as f32)
            * SHARED_BUF_SIZE_S)
            .ceil() as usize;
        info!("shared buf size: {size}");

        size
    }

    fn connect(&mut self) -> Task<AppMsg> {
        let config = self.config.data().clone();
        let (producer, consumer) = playout::channel(self.get_shared_buf_size());
        let metrics = Some(Arc::new(StreamMetrics::new(
            config.connection_mode == ConnectionMode::Udp,
        )));

        let audio_config = match self.create_audio_stream(consumer, false, metrics.clone()) {
            Ok(audio_config) => audio_config,
            Err(e) => {
                error!("failed to start audio stream: {e}");
                return self.add_log(&e.to_string());
            }
        };

        let connect_options = match config.connection_mode {
            ConnectionMode::Tcp => {
                let Some(ip) = config.ip_or_default() else {
                    let e = "no address ip found";

                    error!("failed to start audio stream: {e}");
                    return self.add_log(e);
                };

                ConnectOption::Tcp {
                    ip,
                    port: config.port,
                }
            }
            ConnectionMode::Udp => {
                let Some(ip) = config.ip_or_default() else {
                    let e = "no address ip found";

                    error!("failed to start audio stream: {e}");
                    return self.add_log(e);
                };
                ConnectOption::Udp {
                    ip,
                    port: config.port,
                }
            }
            #[cfg(feature = "adb")]
            ConnectionMode::Adb => ConnectOption::Adb { port: config.port },
            #[cfg(feature = "usb")]
            ConnectionMode::Usb => ConnectOption::Usb,
            ConnectionMode::Quic => {
                let Some(ip) = config.ip_or_default() else {
                    let e = "no address ip found";

                    error!("failed to start audio stream: {e}");
                    return self.add_log(e);
                };

                let secret_key = match &config.secret_key {
                    Some(_secret_key) => match config.decode_secret_key() {
                        Ok(secret_key) => secret_key,
                        Err(e) => {
                            error!("failed to decode secret key: {e}");
                            return self.add_log(&format!("failed to decode secret key: {e}"));
                        }
                    },
                    None => {
                        let secret_key = SecretKey::generate();
                        let key_string = data_encoding::HEXLOWER.encode(&secret_key.to_bytes());

                        self.config.update(|c| {
                            c.secret_key.replace(key_string);
                        });
                        secret_key
                    }
                };

                ConnectOption::Quic {
                    ip,
                    port: config.port,
                    secret_key: Box::new(secret_key),
                }
            }
        };

        self.connection_state = ConnectionState::WaitingOnStatus;
        self.stream_metrics = metrics.clone();
        self.metrics_snapshot = MetricsSnapshot::default();
        self.sync_tray();

        self.send_command(StreamerCommand::Connect {
            connect_options,
            buff: producer,
            audio_params: AudioProcessParams::new(audio_config, config),
            is_window_visible: self.main_window.is_some(),
            metrics,
        });

        Task::none()
    }

    fn disconnect(&mut self) -> Task<AppMsg> {
        self.send_command(StreamerCommand::Stop);
        self.connection_state = ConnectionState::Default;
        self.audio_stream = None;
        self.audio_wave.clear();
        self.stream_metrics = None;
        self.metrics_snapshot = MetricsSnapshot::default();

        self.sync_tray();

        Task::none()
    }

    /// Sync the tray menu with `connection_state`, the single source of truth
    /// shared with the main window.
    fn sync_tray(&self) {
        let menu_state = tray_menu_state(self.connection_state);

        if let Some(system_tray) = &self.system_tray
            && let Err(e) = system_tray.apply_state(menu_state)
        {
            error!("{e}");
        }
    }

    pub(super) fn metrics_visible(&self) -> bool {
        self.config.data().show_stream_metrics
            && self.connection_state == ConnectionState::Connected
            && self.main_window.is_some()
    }

    fn start_metrics_window(&mut self) {
        self.metrics_snapshot = MetricsSnapshot::default();
        if self.metrics_visible()
            && let Some(metrics) = &self.stream_metrics
        {
            metrics.start_window();
        }
    }

    fn open_main_window(&mut self) -> Task<AppMsg> {
        let mut commands = Vec::new();
        let settings = window::Settings {
            size: Size::new(800.0, 650.0),
            position: window::Position::Centered,
            icon: window_icon!("icon"),
            ..Default::default()
        };

        let (window_id, command) = cosmic::iced::window::open(settings);

        commands.push(command.map(|_| cosmic::action::Action::None));

        commands.push(self.set_window_title(fl!("main_window_title"), window_id));

        self.main_window = Some(CustomWindow { window_id });
        self.start_metrics_window();

        Task::batch(commands)
    }
}

pub struct Flags {
    pub config: ConfigManager<Config>,
    pub config_path: String,
    pub log_path: String,
    pub launched_automatically: bool,
}

// used because the markdown parsing only detect https links
const HTTPS_PREFIX_WORKAROUND: &str = "https://-file-";

const LOG_PATH_WORKAROUND: &str = constcat::concat!(HTTPS_PREFIX_WORKAROUND, "log");
const CONFIG_PATH_WORKAROUND: &str = constcat::concat!(HTTPS_PREFIX_WORKAROUND, "config");

impl Application for AppState {
    type Executor = executor::Default;

    type Flags = Flags;

    type Message = AppMsg;

    const APP_ID: &'static str = APP_ID;

    fn core(&self) -> &cosmic::app::Core {
        &self.core
    }

    fn style(&self) -> Option<cosmic::iced::theme::Style> {
        Some(cosmic::style::iced::application::style(
            &cosmic::theme::Theme::dark(),
        ))
    }

    fn core_mut(&mut self) -> &mut cosmic::app::Core {
        &mut self.core
    }

    fn init(
        core: cosmic::app::Core,
        flags: Self::Flags,
    ) -> (Self, cosmic::app::Task<Self::Message>) {
        // initialize audio device
        let audio_host = cpal::default_host();

        let mut audio_devices_error = None;
        let audio_devices = get_audio_devices(&audio_host).unwrap_or_else(|e| {
            audio_devices_error = Some(e);
            Vec::new()
        });
        let audio_device = match &flags.config.data().device_id {
            Some(id) => {
                match audio_devices
                    .iter()
                    .find(|audio_device| &audio_device.id == id)
                {
                    Some(audio_device) => Some(audio_device.device.clone()),
                    None => {
                        warn!("can't find audio device {}", id);
                        audio_host.default_output_device()
                    }
                }
            }
            None => audio_host.default_output_device(),
        };

        // initialize network adapter
        let network_adapters = list_afinet_netifas()
            .unwrap()
            .iter()
            .filter(|(_, ip)| ip.is_ipv4())
            .map(|(name, ip)| NetworkAdapter {
                name: name.clone(),
                ip: *ip,
            })
            .collect::<Vec<_>>();
        let network_adapter = match &flags.config.data().ip_or_default() {
            Some(ip) => match network_adapters.iter().find(|adapter| adapter.ip == *ip) {
                Some(adapter) => Some(adapter.clone()),
                None => {
                    warn!("can't find network adapter for IP {}", ip);
                    network_adapters.first().cloned()
                }
            },
            None => None,
        };

        let mut commands = Vec::new();

        let system_tray = match SystemTray::new() {
            Ok((tray, tray_stream)) => {
                let stream = cosmic::Task::stream(tray_stream)
                    .map(|m| cosmic::Action::App(AppMsg::SystemTray(m)));

                commands.push(stream);

                Some(tray)
            }
            Err(e) => {
                error!("can't create system tray {e}");
                None
            }
        };

        let config = flags.config.data().clone();
        let mut app = Self {
            core,
            audio_stream: None,
            streamer: None,
            config: flags.config,
            audio_device,
            #[cfg(target_os = "linux")]
            available_hosts: cpal::available_hosts(),
            audio_host,
            audio_devices,
            audio_wave: AudioWave::new(),
            stream_metrics: None,
            metrics_snapshot: MetricsSnapshot::default(),
            connection_state: ConnectionState::Default,
            network_adapters,
            network_adapter,
            port_input: config.port.to_string(),
            main_window: None,
            settings_window: None,
            about_window: None,
            export_info_window: None,
            logs: Vec::new(),
            log_path: flags.log_path.clone(),
            system_tray,
            has_shown_minimize_notification: false,
            launched_automatically: flags.launched_automatically,
            endpoint_id: None,
            qr_data: None,
        };

        commands
            .push(app.add_log(format!("app version: `{}`", env!("CARGO_PKG_VERSION")).as_str()));
        commands.push(
            app.add_log(
                format!(
                    "config path: [{}]({CONFIG_PATH_WORKAROUND})",
                    flags.config_path
                )
                .as_str(),
            ),
        );
        commands.push(
            app.add_log(format!("log path: [{}]({LOG_PATH_WORKAROUND})", flags.log_path).as_str()),
        );
        if let Some(e) = audio_devices_error {
            commands.push(app.add_log(&e));
        }
        info!("app version: {}", env!("CARGO_PKG_VERSION"));
        info!("config path: {}", flags.config_path);
        info!("log path: {}", flags.log_path);

        // linux has no "launched automatically" authostart flow, so the
        // start minimized setting always applies there
        #[cfg(target_os = "linux")]
        if !app.config.data().start_minimized {
            commands.push(app.open_main_window());
        }

        #[cfg(not(target_os = "linux"))]
        if !flags.launched_automatically || !app.config.data().start_minimized {
            commands.push(app.open_main_window());
        }

        match single_instance::stream() {
            Ok(stream) => {
                commands.push(cosmic::iced::task::Task::run(stream, |event| match event {
                    single_instance::IpcEvent::Show => cosmic::Action::App(AppMsg::ShowWindow),
                }));
            }
            Err(e) => {
                error!("can't create ipc stream {e}")
            }
        }

        (app, Task::batch(commands))
    }

    fn update(&mut self, message: Self::Message) -> Task<Self::Message> {
        let config = self.config.data();

        match message {
            AppMsg::ChangeConnectionMode(connection_mode) => {
                let previous_mode = self.config.data().connection_mode;

                // Selecting the already active mode is a no-op. Rebuilding the
                // streamer here would unnecessarily drop a live connection.
                if previous_mode == connection_mode {
                    return Task::none();
                }

                self.config.update(|config| {
                    config.connection_mode = connection_mode;
                });

                // A mode change while Listening/Connected/WaitingOnStatus must
                // not leave the old streamer alive. Otherwise the old mode keeps
                // its listener (ADB binds 127.0.0.1 and installs `adb reverse`),
                // the UI stays in the old state, and the phone has no listener
                // for the newly selected mode.
                if self.connection_state != ConnectionState::Default {
                    let auto_connect = self.config.data().auto_connect;
                    info!(
                        "connection mode changed from {previous_mode} to {connection_mode}; resetting active streamer"
                    );
                    // disconnect() only queues Stop and resets UI state; no task
                    // needs to be polled.
                    let _ = self.disconnect();

                    if auto_connect {
                        return self.connect();
                    }
                }
            }
            AppMsg::RefreshAudioDevices => {
                #[cfg(not(target_os = "linux"))]
                let audio_host = cpal::default_host();

                #[cfg(target_os = "linux")]
                let audio_host =
                    cpal::host_from_id(self.audio_host.id()).unwrap_or(cpal::default_host());

                match get_audio_devices(&audio_host) {
                    Ok(audio_devices) => self.audio_devices = audio_devices,
                    Err(e) => {
                        self.audio_devices.clear();
                        return self.add_log(&e);
                    }
                }
            }
            AppMsg::RefreshNetworkAdapters => {
                let network_adapters = list_afinet_netifas()
                    .unwrap()
                    .iter()
                    .filter(|(_, ip)| ip.is_ipv4())
                    .map(|(name, ip)| NetworkAdapter {
                        name: name.clone(),
                        ip: *ip,
                    })
                    .collect::<Vec<_>>();
                self.network_adapters = network_adapters;
            }
            AppMsg::Streamer(streamer_msg) => match streamer_msg {
                StreamerMsg::Error(e) => {
                    self.connection_state = ConnectionState::Default;
                    self.audio_stream = None;
                    self.audio_wave.clear();
                    self.stream_metrics = None;
                    self.metrics_snapshot = MetricsSnapshot::default();
                    self.sync_tray();
                    return self.add_log(&e);
                }
                StreamerMsg::Listening {
                    ip,
                    port,
                    endpoint_id,
                } => {
                    if let Err(e) = self.audio_stream.as_ref().unwrap().stream.pause() {
                        error!("{e}");
                    }
                    self.audio_wave.clear();
                    self.metrics_snapshot = MetricsSnapshot::default();

                    self.connection_state = ConnectionState::Listening;
                    self.sync_tray();
                    if let (Some(ip), Some(port)) = (ip, port) {
                        info!("listening on {ip}:{port}");
                        let _ = self.add_log(format!("Listening on `{ip}:{port}`").as_str());
                    }
                    if let Some(endpoint_id) = endpoint_id {
                        self.endpoint_id.replace(endpoint_id.clone());
                        self.qr_data =
                            cosmic::widget::qr_code::Data::new(self.connection_url()).ok();
                        return self.add_log("Your endpoint ID is in the info panel.");
                    }
                }
                StreamerMsg::Connected {
                    ip,
                    port,
                    mode: _,
                    endpoint_id: _,
                } => {
                    self.connection_state = ConnectionState::Connected;
                    self.start_metrics_window();

                    if let Err(e) = self.audio_stream.as_ref().unwrap().stream.play() {
                        error!("{e}");
                    }

                    if self.main_window.is_none() {
                        let address = format!(
                            "{}:{}",
                            ip.unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED)),
                            port.unwrap_or_default()
                        );

                        // show notification when app is minimized
                        let _ = Notification::new()
                            .summary("AndroidMic")
                            .body(format!("Connected to {address}").as_str())
                            .auto_icon()
                            .show()
                            .map_err(|e| {
                                error!("failed to show notification: {e}");
                            });
                    }

                    self.sync_tray();
                    // automatically close the QR code once connection is established
                    let close_task = if self.export_info_window.is_some() {
                        self.update(AppMsg::ToggleExportInfoWindow)
                    } else {
                        Task::none()
                    };
                    if let (Some(ip), Some(port)) = (ip, port) {
                        info!("connected to {ip}:{port}");
                        return Task::batch([
                            close_task,
                            self.add_log(format!("Connected to `{ip}:{port}`").as_str()),
                        ]);
                    }
                    return close_task;
                }
                StreamerMsg::UpdateAudioWave { data } => {
                    self.audio_wave.write_chunk(&data);
                }
                StreamerMsg::Ready(sender) => {
                    self.streamer = Some(sender);
                    if config.auto_connect {
                        return self.connect();
                    }
                }
            },
            AppMsg::Device(audio_device) => {
                self.audio_device = Some(audio_device.device.clone());
                self.config
                    .update(|c| c.device_id = Some(audio_device.id.clone()));
                return self.update_audio_stream();
            }
            #[cfg(target_os = "linux")]
            AppMsg::SelectedHost(selected_host) => {
                self.audio_host = cpal::host_from_id(selected_host).unwrap_or(cpal::default_host());
                match get_audio_devices(&self.audio_host) {
                    Ok(audio_devices) => self.audio_devices = audio_devices,
                    Err(e) => {
                        self.audio_devices.clear();
                        return self.add_log(&e);
                    }
                }
            }
            AppMsg::Adapter(adapter) => {
                self.config.update(|c| c.ip = Some(adapter.ip));
                self.network_adapter = Some(adapter.clone());
                return self.add_log(format!("Selected network adapter: {adapter}").as_str());
            }
            AppMsg::Connect => {
                // automatically launch the QR code window when connecting
                let connect_task = self.connect();
                if self.export_info_window.is_none() {
                    let open_task = self.update(AppMsg::ToggleExportInfoWindow);
                    return Task::batch([connect_task, open_task]);
                }
                return connect_task;
            }
            AppMsg::Stop => {
                return self.disconnect();
            }
            AppMsg::ToggleSettingsWindow => match &self.settings_window {
                Some(settings_window) => {
                    let id = settings_window.window_id;
                    self.settings_window = None;
                    return cosmic::iced::runtime::task::effect(
                        cosmic::iced::runtime::Action::Window(window::Action::Close(id)),
                    );
                }
                None => {
                    let settings = window::Settings {
                        size: Size::new(500.0, 600.0),
                        position: window::Position::Centered,
                        icon: window_icon!("icon"),
                        ..Default::default()
                    };

                    let (new_id, command) = cosmic::iced::window::open(settings);
                    self.settings_window = Some(CustomWindow { window_id: new_id });
                    let set_window_title =
                        self.set_window_title(fl!("settings_window_title"), new_id);
                    return command
                        .map(|_| cosmic::action::Action::None)
                        .chain(set_window_title);
                }
            },
            AppMsg::Config(msg) => match msg {
                ConfigMsg::PortTextInput(text) => {
                    self.port_input = text;
                }
                ConfigMsg::PortSave => {
                    let port = if self.port_input.is_empty() {
                        DEFAULT_PC_PORT
                    } else {
                        match self.port_input.parse() {
                            Ok(p) => p,
                            Err(_) => {
                                self.port_input = DEFAULT_PC_PORT.to_string();
                                self.config.update(|c| c.port = DEFAULT_PC_PORT);
                                return self.add_log(
                                    format!(
                                        "Invalid port number, using default {}",
                                        DEFAULT_PC_PORT
                                    )
                                    .as_str(),
                                );
                            }
                        }
                    };
                    self.config.update(|c| c.port = port);
                    self.port_input = port.to_string();
                    return self.add_log(format!("Changed port to {}", port).as_str());
                }

                ConfigMsg::SampleRate(sample_rate) => {
                    self.config.update(|s| s.sample_rate = sample_rate);
                    return self.update_audio_stream();
                }
                ConfigMsg::ChannelCount(channel_count) => {
                    self.config.update(|s| s.channel_count = channel_count);
                    return self.update_audio_stream();
                }
                ConfigMsg::AudioFormat(audio_format) => {
                    self.config.update(|s| s.audio_format = audio_format);
                    return self.update_audio_stream();
                }
                ConfigMsg::StartAtLogin(start_at_login) => {
                    crate::start_at_login::start_at_login(start_at_login, &mut self.config);
                }
                ConfigMsg::AutoConnect(auto_connect) => {
                    self.config.update(|s| s.auto_connect = auto_connect);
                }
                ConfigMsg::UseRecommendedFormat => {
                    if let Some(device) = &self.audio_device
                        && let Ok(format) = device.default_output_config()
                    {
                        info!(
                            "using recommended audio format: sample rate = {}, channels = {}, audio format = {}",
                            format.sample_rate(),
                            format.channels(),
                            format.sample_format()
                        );
                        self.config.update(|s| {
                            s.sample_rate =
                                SampleRate::from_number(format.sample_rate()).unwrap_or_default();
                            s.channel_count =
                                ChannelCount::from_number(format.channels()).unwrap_or_default();
                            s.audio_format = AudioFormat::from_cpal_format(format.sample_format())
                                .unwrap_or_default();
                        });
                        return self.update_audio_stream();
                    }
                }
                ConfigMsg::ResetDenoiseSettings => {
                    self.config.update(|c| c.reset_denoise_settings());
                }
                ConfigMsg::DeNoise(denoise) => {
                    self.config.update(|c| c.denoise = denoise);
                    return self.update_audio_stream();
                }
                ConfigMsg::Theme(app_theme) => {
                    let cmd = cosmic::command::set_theme(to_cosmic_theme(&app_theme));
                    self.config.update(|s| s.theme = app_theme);
                    return cmd;
                }
                ConfigMsg::ToggleAboutWindow => match &self.about_window {
                    Some(about_window) => {
                        let id = about_window.window_id;
                        self.about_window = None;
                        return cosmic::iced::runtime::task::effect(
                            cosmic::iced::runtime::Action::Window(window::Action::Close(id)),
                        );
                    }
                    None => {
                        let settings = window::Settings {
                            size: Size::new(500.0, 600.0),
                            position: window::Position::Centered,
                            icon: window_icon!("icon"),
                            ..Default::default()
                        };

                        let (new_id, command) = cosmic::iced::window::open(settings);
                        self.about_window = Some(CustomWindow { window_id: new_id });
                        let set_window_title = self.set_window_title(fl!("about"), new_id);
                        return command
                            .map(|_| cosmic::action::Action::None)
                            .chain(set_window_title);
                    }
                },
                ConfigMsg::Amplify(amplify) => {
                    self.config.update(|c| c.amplify = amplify);
                    return self.update_audio_stream();
                }
                ConfigMsg::AmplifyValue(amplify_value) => {
                    self.config.update(|c| c.amplify_value = amplify_value);
                    return self.update_audio_stream();
                }
                ConfigMsg::TargetLatency(target_latency_ms) => {
                    self.config
                        .update(|c| c.target_latency_ms = target_latency_ms);
                }
                // rebuilding the stream on every slider step would glitch
                ConfigMsg::TargetLatencyApply => {
                    return self.update_audio_stream();
                }
                ConfigMsg::ShowStreamMetrics(enabled) => {
                    self.config.update(|s| s.show_stream_metrics = enabled);
                    self.start_metrics_window();
                }
                ConfigMsg::DeNoiseKind(denoise_kind) => {
                    self.config.update(|c| c.denoise_kind = denoise_kind);
                    return self.update_audio_stream();
                }
                ConfigMsg::SpeexNoiseSuppress(speex_noise_suppress) => {
                    self.config
                        .update(|c| c.speex_noise_suppress = speex_noise_suppress);
                    return self.update_audio_stream();
                }
                ConfigMsg::SpeexVADEnabled(speex_vad_enabled) => {
                    self.config
                        .update(|c| c.speex_vad_enabled = speex_vad_enabled);
                    return self.update_audio_stream();
                }
                ConfigMsg::SpeexVADThreshold(speex_vad_threshold) => {
                    self.config
                        .update(|c| c.speex_vad_threshold = speex_vad_threshold as u32);
                    return self.update_audio_stream();
                }
                ConfigMsg::SpeexAGCEnabled(speex_agc_enabled) => {
                    self.config
                        .update(|c| c.speex_agc_enabled = speex_agc_enabled);
                    return self.update_audio_stream();
                }
                ConfigMsg::SpeexAGCTarget(speex_agc_target) => {
                    self.config
                        .update(|c| c.speex_agc_target = speex_agc_target as u32);
                    return self.update_audio_stream();
                }
                ConfigMsg::SpeexDereverbEnabled(speex_dereverb_enabled) => {
                    self.config
                        .update(|c| c.speex_dereverb_enabled = speex_dereverb_enabled);
                    return self.update_audio_stream();
                }
                ConfigMsg::SpeexDereverbLevel(speex_dereverb_level) => {
                    self.config
                        .update(|c| c.speex_dereverb_level = speex_dereverb_level);
                    return self.update_audio_stream();
                }
                ConfigMsg::PostAudioEffect(post_effect) => {
                    self.config.update(|c| c.post_effect = post_effect);
                    return self.update_audio_stream();
                }
                ConfigMsg::StartMinimized(start_minimized) => {
                    self.config.update(|s| s.start_minimized = start_minimized);
                }
            },
            AppMsg::HideWindow => {
                let mut effects = Vec::new();

                if let Some(main_window) = &self.main_window {
                    effects.push(cosmic::iced::runtime::task::effect(
                        cosmic::iced::runtime::Action::Window(window::Action::Close(
                            main_window.window_id,
                        )),
                    ));
                    self.main_window = None;
                }
                if let Some(settings_window) = &self.settings_window {
                    effects.push(cosmic::iced::runtime::task::effect(
                        cosmic::iced::runtime::Action::Window(window::Action::Close(
                            settings_window.window_id,
                        )),
                    ));
                    self.settings_window = None;
                }
                if let Some(about_window) = &self.about_window {
                    effects.push(cosmic::iced::runtime::task::effect(
                        cosmic::iced::runtime::Action::Window(window::Action::Close(
                            about_window.window_id,
                        )),
                    ));
                    self.about_window = None;
                }

                if !self.launched_automatically && !self.has_shown_minimize_notification {
                    let _ = Notification::new()
                        .summary("AndroidMic")
                        .body(&fl!("minimized_to_tray"))
                        .auto_icon()
                        .show()
                        .map_err(|e| {
                            error!("failed to show notification: {e}");
                        });
                    self.has_shown_minimize_notification = true;
                }

                effects.push(self.update_audio_stream());

                return cosmic::iced::runtime::Task::batch(effects);
            }
            AppMsg::Menu(menu_msg) => match menu_msg {
                super::message::MenuMsg::ClearLogs => self.logs.clear(),
            },
            AppMsg::LinkClicked(mut url) => {
                if url.starts_with(CONFIG_PATH_WORKAROUND) {
                    url = self.config.path().to_str().unwrap_or_default().to_string();
                }

                if url.starts_with(LOG_PATH_WORKAROUND) {
                    url = self.log_path.clone();
                }

                info!("open: {url}");

                if let Err(e) = open::that(url) {
                    error!("{e}");
                }
            }
            AppMsg::SystemTray(tray_msg) => match tray_msg {
                SystemTrayMsg::Show => {
                    if let Some(main_window) = &self.main_window {
                        // avoid duplicate window
                        return cosmic::iced::runtime::task::effect(
                            cosmic::iced::runtime::Action::Window(window::Action::GainFocus(
                                main_window.window_id,
                            )),
                        );
                    } else {
                        let command = self.open_main_window();

                        return Task::batch(vec![command, self.update_audio_stream()]);
                    }
                }
                SystemTrayMsg::Exit => {
                    return cosmic::iced::runtime::task::effect(
                        cosmic::iced::runtime::Action::Exit,
                    );
                }
                SystemTrayMsg::Connect => return self.connect(),
                SystemTrayMsg::Disconnect => return self.disconnect(),
            },
            AppMsg::ShowWindow => {
                if let Some(main_window) = &self.main_window {
                    // avoid duplicate window
                    return cosmic::iced::runtime::task::effect(
                        cosmic::iced::runtime::Action::Window(window::Action::GainFocus(
                            main_window.window_id,
                        )),
                    );
                } else {
                    let command = self.open_main_window();

                    return Task::batch(vec![command, self.update_audio_stream()]);
                }
            }
            AppMsg::TickMetrics => {
                if self.metrics_visible()
                    && let Some(metrics) = &self.stream_metrics
                {
                    self.metrics_snapshot = metrics.take_snapshot();
                }
            }
            AppMsg::Exit => {
                return cosmic::iced::runtime::task::effect(cosmic::iced::runtime::Action::Exit);
            }
            AppMsg::ToggleExportInfoWindow => match &self.export_info_window {
                Some(export_window) => {
                    let id = export_window.window_id;
                    self.export_info_window = None;
                    return cosmic::iced::runtime::task::effect(
                        cosmic::iced::runtime::Action::Window(window::Action::Close(id)),
                    );
                }
                None => {
                    self.qr_data = cosmic::widget::qr_code::Data::new(self.connection_url()).ok();
                    let settings = window::Settings {
                        size: Size::new(650.0, 500.0),
                        position: window::Position::Centered,
                        icon: window_icon!("icon"),
                        ..Default::default()
                    };

                    let (new_id, command) = cosmic::iced::window::open(settings);
                    self.export_info_window = Some(CustomWindow { window_id: new_id });
                    let set_window_title = self.set_window_title(fl!("export_info"), new_id);
                    return command
                        .map(|_| cosmic::action::Action::None)
                        .chain(set_window_title);
                }
            },
        }

        Task::none()
    }

    fn view(&self) -> Element<'_, Self::Message> {
        self.view_window(self.core.main_window_id().unwrap())
    }

    fn view_window(&self, id: window::Id) -> Element<'_, Self::Message> {
        if let Some(window) = &self.settings_window
            && window.window_id == id
        {
            return settings_window(self).map(AppMsg::Config);
        }
        if let Some(window) = &self.main_window
            && window.window_id == id
        {
            return main_window(self);
        }

        if let Some(window) = &self.about_window
            && window.window_id == id
        {
            return about_window();
        }

        if let Some(window) = &self.export_info_window
            && window.window_id == id
        {
            return export_info_window(self);
        }

        cosmic::widget::text(format!("no view for window {id:?}")).into()
    }

    fn subscription(&self) -> cosmic::iced::Subscription<Self::Message> {
        let mut subscriptions = vec![Subscription::run(|| streamer::sub().map(AppMsg::Streamer))];

        if self.metrics_visible() {
            subscriptions.push(
                cosmic::iced::time::every(METRICS_REFRESH_INTERVAL).map(|_| AppMsg::TickMetrics),
            );
        }

        Subscription::batch(subscriptions)
    }

    fn on_close_requested(&self, id: window::Id) -> Option<Self::Message> {
        if let Some(window) = &self.settings_window
            && window.window_id == id
        {
            return Some(AppMsg::ToggleSettingsWindow);
        }
        if let Some(window) = &self.about_window
            && window.window_id == id
        {
            return Some(AppMsg::Config(ConfigMsg::ToggleAboutWindow));
        }
        if let Some(window) = &self.main_window
            && window.window_id == id
        {
            return Some(AppMsg::HideWindow);
        }

        None
    }
}

fn to_cosmic_theme(theme: &AppTheme) -> theme::Theme {
    match theme {
        AppTheme::Dark => theme::Theme::dark(),
        AppTheme::Light => theme::Theme::light(),
        AppTheme::HighContrastDark => theme::Theme::dark_hc(),
        AppTheme::HighContrastLight => theme::Theme::light_hc(),
        AppTheme::System => theme::system_preference(),
    }
}

#[cfg(test)]
mod tray_menu_state_tests {
    use super::*;

    #[test]
    fn maps_all_connection_states() {
        let cases = [
            (ConnectionState::Default, true, false, TrayAction::Connect),
            (
                ConnectionState::WaitingOnStatus,
                false,
                false,
                TrayAction::None,
            ),
            (
                ConnectionState::Listening,
                false,
                true,
                TrayAction::StopListening,
            ),
            (
                ConnectionState::Connected,
                false,
                true,
                TrayAction::Disconnect,
            ),
        ];

        for (state, connect_enabled, stop_enabled, action) in cases {
            let menu = tray_menu_state(state);

            assert_eq!(menu.connect_enabled, connect_enabled);
            assert_eq!(menu.stop_enabled, stop_enabled);
            assert_eq!(menu.action, action);
        }
    }
}

#[cfg(test)]
mod audio_device_list_tests {
    use super::*;

    /// A host whose device listing fails, like PulseAudio with a sink that
    /// offers a format the client library can't decode.
    struct BrokenHost;

    impl HostTrait for BrokenHost {
        type Devices = std::iter::Empty<Device>;
        type Device = Device;

        fn is_available() -> bool {
            true
        }

        fn devices(&self) -> Result<Self::Devices, cpal::Error> {
            Err(cpal::Error::with_message(
                cpal::ErrorKind::InvalidInput,
                "Failed to list sinks: invalid IPC message: invalid format encoding: 0x 7",
            ))
        }

        fn default_input_device(&self) -> Option<Self::Device> {
            None
        }

        fn default_output_device(&self) -> Option<Self::Device> {
            None
        }
    }

    #[test]
    fn listing_failure_is_reported_instead_of_panicking() {
        let error = get_audio_devices(&BrokenHost).err().unwrap();

        assert!(error.contains("invalid format encoding"));
    }
}
