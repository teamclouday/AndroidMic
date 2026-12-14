use super::app::AudioDevice;
use super::tray::SystemTrayMsg;
use crate::{
    config::{
        AppTheme, AudioEffect, AudioFormat, ChannelCount, ConnectionMode, DenoiseKind,
        NetworkAdapter, SampleRate,
    },
    streamer::StreamerMsg,
};

#[derive(Debug, Clone)]
pub enum AppMsg {
    ChangeConnectionMode(ConnectionMode),
    Streamer(StreamerMsg),
    Device(Box<AudioDevice>),
    #[cfg(target_os = "linux")]
    SelectedHost(HostId),
    Adapter(NetworkAdapter),
    Connect,
    Stop,
    ToggleSettingsWindow,
    Config(ConfigMsg),
    RefreshAudioDevices,
    RefreshNetworkAdapters,
    HideWindow,
    ShowWindow,
    Menu(MenuMsg),
    LinkClicked(String),
    SystemTray(SystemTrayMsg),
    ToggleExportInfoWindow,
    TickMetrics,
    Exit,
}

#[derive(Debug, Clone)]
pub enum ConfigMsg {
    SampleRate(SampleRate),
    ChannelCount(ChannelCount),
    AudioFormat(AudioFormat),
    UseRecommendedFormat,
    ResetDenoiseSettings,
    StartAtLogin(bool),
    StartMinimized(bool),
    AutoConnect(bool),
    DeNoise(bool),
    DeNoiseKind(DenoiseKind),
    SpeexNoiseSuppress(i32),
    SpeexVADEnabled(bool),
    SpeexVADThreshold(i32),
    SpeexAGCEnabled(bool),
    SpeexAGCTarget(i32),
    SpeexDereverbEnabled(bool),
    SpeexDereverbLevel(f32),
    Theme(AppTheme),
    Amplify(bool),
    AmplifyValue(f32),
    ToggleAboutWindow,
    PortTextInput(String),
    PortSave,
    PostAudioEffect(AudioEffect),
    TargetLatency(u32),
    TargetLatencyApply,
    ShowStreamMetrics(bool),
}

#[derive(Debug, Clone, PartialEq, Eq, Copy)]
pub enum MenuMsg {
    ClearLogs,
}

use cosmic::widget::menu::action::MenuAction;
#[cfg(target_os = "linux")]
use cpal::HostId;

impl MenuAction for MenuMsg {
    type Message = AppMsg;

    fn message(&self) -> Self::Message {
        AppMsg::Menu(*self)
    }
}
