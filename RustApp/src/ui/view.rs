use std::{collections::HashMap, sync::LazyLock};

use cosmic::{
    Element,
    iced::{
        Length,
        alignment::{Horizontal, Vertical},
        widget::{pick_list, text_input},
    },
    widget::{
        self, Column, Row, about::About, button, canvas, container, context_menu, markdown, menu,
        radio, scrollable, settings, space, text, toggler, tooltip,
    },
};
use cpal::traits::DeviceTrait;

use super::{
    app::{AppState, ConnectionState},
    message::{AppMsg, ConfigMsg},
};
use crate::{
    config::{
        AppTheme, AudioEffect, AudioFormat, ChannelCount, ConnectionMode, DenoiseKind, SampleRate,
    },
    fl,
    metrics::{MetricsSnapshot, SPIKE_THRESHOLD_MS},
    ui::message::MenuMsg,
    utils::APP,
    widget_icon_button, widget_icon_handle,
};

fn row<'a, Message, Theme, Renderer>() -> Row<'a, Message, Theme, Renderer>
where
    Renderer: cosmic::iced::core::Renderer,
{
    Row::new()
}

fn column<'a, Message, Theme, Renderer>() -> Column<'a, Message, Theme, Renderer>
where
    Renderer: cosmic::iced::core::Renderer,
{
    Column::new()
}

pub static SCROLLABLE_ID: LazyLock<cosmic::widget::Id> = LazyLock::new(cosmic::widget::Id::unique);

pub fn main_window(app: &AppState) -> Element<'_, AppMsg> {
    let connection_mode = app.config.data().connection_mode;

    row()
        .padding(50)
        .spacing(50)
        .push(
            column()
                .width(Length::FillPortion(2))
                .height(Length::Fill)
                .spacing(50)
                .push(logs(app))
                .push(wave(app))
                .push_maybe(
                    app.metrics_visible()
                        .then(|| metrics_bar(&app.metrics_snapshot)),
                ),
        )
        .push(
            column()
                .width(Length::FillPortion(1))
                .height(Length::Fill)
                .spacing(20)
                .align_x(Horizontal::Center)
                .push_maybe(
                    (connection_mode == ConnectionMode::Tcp
                        || connection_mode == ConnectionMode::Udp
                        || connection_mode == ConnectionMode::Quic)
                        .then(|| network_adapter(app)),
                )
                .push(audio(app))
                .push(space::vertical())
                .push(connection_type(app)),
        )
        .into()
}

fn export_info(_app: &AppState) -> Element<'_, AppMsg> {
    row()
        .align_y(Vertical::Center)
        .push(text("Connection info"))
        .push(widget_icon_button!("info24").on_press(AppMsg::ToggleExportInfoWindow))
        .into()
}

fn logs(app: &AppState) -> Element<'_, AppMsg> {
    context_menu(
        container(
            scrollable(
                container(
                    markdown::view(
                        &app.logs,
                        markdown::Settings::with_text_size(
                            12,
                            markdown::Style::from_palette(
                                cosmic::iced::Theme::TokyoNightStorm.palette(),
                            ),
                        ),
                    )
                    .map(|url| AppMsg::LinkClicked(url.to_string())),
                )
                .width(Length::Fill),
            )
            .id(SCROLLABLE_ID.clone()),
        )
        .width(Length::Fill)
        .height(Length::FillPortion(3))
        .padding(13)
        .class(cosmic::theme::Container::Card),
        Some(menu::items(
            &HashMap::new(),
            vec![menu::Item::Button(
                fl!("clear_logs"),
                None,
                MenuMsg::ClearLogs,
            )],
        )),
    )
    .into()
}

fn wave(app: &AppState) -> Element<'_, AppMsg> {
    container(canvas(&app.audio_wave).width(Length::Fill))
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn metrics_bar(m: &MetricsSnapshot) -> Element<'_, AppMsg> {
    if !m.has_data {
        return container(text::caption(fl!("metrics_waiting")))
            .width(Length::Fill)
            .padding([6, 12])
            .class(cosmic::theme::Container::Card)
            .into();
    }

    let extra_ms = m.extra_buffer_ms();
    let auto_margin = if extra_ms >= 1.0 {
        format!(" ({} +{extra_ms:.0} ms)", fl!("metrics_auto_added"))
    } else {
        String::new()
    };

    let line1 = format!(
        "{} {:.1} ms / {} {:.0} ms{auto_margin}  |  {} {:.1} ms",
        fl!("metrics_buffered_audio"),
        m.buffered_ms,
        fl!("metrics_buffer_target"),
        m.effective_target_ms,
        fl!("metrics_buffer_silence"),
        m.buffer_silence_ms,
    );

    let spike_rate = m.spikes.map_or(0.0, |spikes| spikes.per_sec);
    let spike_details = m.spikes.map_or_else(String::new, |spikes| {
        format!(
            " ({} {:.1} ms / {} {:.1} ms)",
            fl!("metrics_avg"),
            spikes.avg_ms,
            fl!("metrics_longest"),
            spikes.max_ms,
        )
    });
    let packet_gap = format!(
        "{} {spike_rate:.1} {}{spike_details}",
        fl!("metrics_packet_gap", threshold = SPIKE_THRESHOLD_MS),
        fl!("metrics_per_sec"),
    );
    let line2 = match m.lost_packets {
        Some(lost_packets) => format!("{packet_gap}  |  {}: {lost_packets}", fl!("metrics_lost")),
        None => packet_gap,
    };

    tooltip(
        container(
            column()
                .spacing(2)
                .push(text::caption(line1))
                .push(text::caption(line2)),
        )
        .width(Length::Fill)
        .padding([6, 12])
        .class(cosmic::theme::Container::Card),
        container(text(fl!("metrics_buffer_tooltip"))).max_width(360.0),
        tooltip::Position::Top,
    )
    .class(cosmic::theme::Container::Tooltip)
    .into()
}

fn audio(app: &AppState) -> Element<'_, AppMsg> {
    #[cfg(target_os = "linux")]
    let selected_host = app
        .available_hosts
        .iter()
        .find(|d| **d == app.audio_host.id());

    let selected_device = app
        .audio_device
        .as_ref()
        .and_then(|d| d.id().ok())
        .and_then(|id| app.audio_devices.iter().find(|d| d.id == id.to_string()));

    column()
        .spacing(20)
        .align_x(Horizontal::Center)
        .push(text::title4(fl!("audio_device")))
        .push_maybe({
            #[cfg(target_os = "linux")]
            {
                Some(
                    tooltip(
                        pick_list(
                            app.available_hosts.clone(),
                            selected_host,
                            AppMsg::SelectedHost,
                        )
                        .width(Length::Fill),
                        selected_host.as_ref().map_or("None", |host| host.name()),
                        tooltip::Position::Top,
                    )
                    .class(cosmic::theme::Container::Tooltip),
                )
            }
            #[cfg(not(target_os = "linux"))]
            {
                Option::<Element<AppMsg>>::None
            }
        })
        .push(
            row()
                .width(Length::Fill)
                .spacing(5)
                .push(
                    tooltip(
                        pick_list(app.audio_devices.clone(), selected_device, |d| {
                            AppMsg::Device(Box::new(d))
                        })
                        .width(Length::Fill),
                        selected_device
                            .as_ref()
                            .map_or("None", |device| &device.name),
                        tooltip::Position::Top,
                    )
                    .class(cosmic::theme::Container::Tooltip),
                )
                .push(
                    widget_icon_button!("refresh24")
                        .on_press(AppMsg::RefreshAudioDevices)
                        .class(cosmic::theme::Button::Text)
                        .width(Length::Shrink),
                ),
        )
        .push(button::text(fl!("settings")).on_press(AppMsg::ToggleSettingsWindow))
        .into()
}

fn network_adapter(app: &AppState) -> Element<'_, AppMsg> {
    let selected = app.network_adapter.as_ref();
    column()
        .spacing(20)
        .align_x(Horizontal::Center)
        .push(text::title4(fl!("network_adapter")))
        .push(
            row()
                .width(Length::Fill)
                .spacing(5)
                .push(
                    tooltip(
                        pick_list(app.network_adapters.clone(), selected, AppMsg::Adapter)
                            .width(Length::Fill),
                        selected.map_or("None", |adapter| &adapter.name),
                        tooltip::Position::Top,
                    )
                    .class(cosmic::theme::Container::Tooltip),
                )
                .push(
                    widget_icon_button!("refresh24")
                        .on_press(AppMsg::RefreshNetworkAdapters)
                        .class(cosmic::theme::Button::Text)
                        .width(Length::Shrink),
                ),
        )
        .into()
}

fn connection_type(app: &AppState) -> Element<'_, AppMsg> {
    let connection_mode = &app.config.data().connection_mode;

    column()
        .spacing(20)
        .align_x(Horizontal::Center)
        .push(text::title4(fl!("connection")))
        .push(
            column()
                .push(radio(
                    text(fl!("connection_tcp")),
                    &ConnectionMode::Tcp,
                    Some(connection_mode),
                    |mode| AppMsg::ChangeConnectionMode(*mode),
                ))
                .push(radio(
                    text(fl!("connection_udp")),
                    &ConnectionMode::Udp,
                    Some(connection_mode),
                    |mode| AppMsg::ChangeConnectionMode(*mode),
                ))
                .push_maybe({
                    #[cfg(feature = "usb")]
                    {
                        Some(radio(
                            text(fl!("connection_usb")),
                            &ConnectionMode::Usb,
                            Some(connection_mode),
                            |mode| AppMsg::ChangeConnectionMode(*mode),
                        ))
                    }

                    #[cfg(not(feature = "usb"))]
                    {
                        Option::<Element<AppMsg>>::None
                    }
                })
                .push_maybe({
                    #[cfg(feature = "adb")]
                    {
                        Some(radio(
                            text(fl!("connection_adb")),
                            &ConnectionMode::Adb,
                            Some(connection_mode),
                            |mode| AppMsg::ChangeConnectionMode(*mode),
                        ))
                    }

                    #[cfg(not(feature = "adb"))]
                    {
                        Option::<Element<AppMsg>>::None
                    }
                })
                .push(radio(
                    text(fl!("connection_quic")),
                    &ConnectionMode::Quic,
                    Some(connection_mode),
                    |mode| AppMsg::ChangeConnectionMode(*mode),
                )),
        )
        .push(export_info(app))
        .push(connect_button(app))
        .into()
}

fn connect_button(app: &AppState) -> Element<'_, AppMsg> {
    match app.connection_state {
        ConnectionState::Default => button::text(fl!("connect")).on_press(AppMsg::Connect),
        ConnectionState::Listening => button::text(fl!("listening")).on_press(AppMsg::Stop),
        ConnectionState::Connected => button::destructive(fl!("disconnect")).on_press(AppMsg::Stop),
        ConnectionState::WaitingOnStatus => button::text(fl!("waiting")),
    }
    .into()
}

pub fn settings_window(app: &AppState) -> Element<'_, ConfigMsg> {
    let config = app.config.data();

    scrollable(
        column()
            .padding(50)
            .spacing(20)
            .push(
                settings::section()
                    .title(fl!("title_audio_format"))
                    .add(
                        row()
                            .align_y(Vertical::Center)
                            .push(text(fl!("sample_rate")))
                            .push(space::horizontal())
                            .push(pick_list(
                                SampleRate::VALUES,
                                Some(&config.sample_rate),
                                ConfigMsg::SampleRate,
                            )),
                    )
                    .add(
                        row()
                            .align_y(Vertical::Center)
                            .push(text(fl!("channel_count")))
                            .push(space::horizontal())
                            .push(pick_list(
                                ChannelCount::VALUES,
                                Some(&config.channel_count),
                                ConfigMsg::ChannelCount,
                            )),
                    )
                    .add(
                        row()
                            .align_y(Vertical::Center)
                            .push(text(fl!("audio_format")))
                            .push(space::horizontal())
                            .push(pick_list(
                                AudioFormat::VALUES,
                                Some(&config.audio_format),
                                ConfigMsg::AudioFormat,
                            )),
                    )
                    .add(
                        row()
                            .push(space::horizontal())
                            .push(
                                button::text(fl!("use_recommended_audio_format"))
                                    .on_press(ConfigMsg::UseRecommendedFormat),
                            )
                            .push(space::horizontal()),
                    ),
            )
            .push(
                settings::section()
                    .title(fl!("title_connection"))
                    .add(
                        row()
                            .width(Length::Fill)
                            .align_y(Vertical::Center)
                            .spacing(5)
                            .push(text(fl!("port")))
                            .push(space::horizontal())
                            .push(
                                text_input("", &app.port_input)
                                    .on_input(ConfigMsg::PortTextInput)
                                    .width(Length::Fixed(150.0)),
                            )
                            .push(button::text(fl!("save")).on_press(ConfigMsg::PortSave)),
                    )
                    .add(
                        row()
                            .align_y(Vertical::Center)
                            .spacing(10)
                            .push(text(fl!("target_latency")))
                            .push(text(format!("{} ms", config.target_latency_ms)))
                            .push(
                                widget::slider(
                                    5..=500,
                                    config.target_latency_ms,
                                    ConfigMsg::TargetLatency,
                                )
                                .step(5u32)
                                .on_release(ConfigMsg::TargetLatencyApply),
                            ),
                    ),
            )
            .push(
                settings::section()
                    .title(fl!("denoise"))
                    .add(
                        row()
                            .align_y(Vertical::Center)
                            .push(text(fl!("denoise_enabled")))
                            .push(space::horizontal())
                            .push(toggler(config.denoise).on_toggle(ConfigMsg::DeNoise)),
                    )
                    .add_maybe((config.denoise).then(|| {
                        row()
                            .align_y(Vertical::Center)
                            .push(text(fl!("denoise_type")))
                            .push(space::horizontal())
                            .push(pick_list(
                                DenoiseKind::VALUES,
                                Some(&config.denoise_kind),
                                ConfigMsg::DeNoiseKind,
                            ))
                    }))
                    .add_maybe(
                        (config.denoise && config.denoise_kind == DenoiseKind::Speexdsp).then(
                            || {
                                row()
                                    .align_y(Vertical::Center)
                                    .spacing(10)
                                    .push(text(format!("{} db", config.speex_noise_suppress)))
                                    .push(
                                        widget::slider(
                                            -100..=0,
                                            config.speex_noise_suppress,
                                            ConfigMsg::SpeexNoiseSuppress,
                                        )
                                        .step(1),
                                    )
                            },
                        ),
                    ),
            )
            .push(
                settings::section()
                    .title(fl!("voice_activity_detection"))
                    .add(
                        row()
                            .align_y(Vertical::Center)
                            .push(text(fl!("voice_activity_detection_enabled")))
                            .push(space::horizontal())
                            .push(
                                toggler(config.speex_vad_enabled)
                                    .on_toggle(ConfigMsg::SpeexVADEnabled),
                            ),
                    )
                    .add_maybe((config.speex_vad_enabled).then(|| {
                        row()
                            .align_y(Vertical::Center)
                            .spacing(10)
                            .push(text(format!("{}", config.speex_vad_threshold)))
                            .push(
                                widget::slider(
                                    0..=100,
                                    config.speex_vad_threshold as i32,
                                    ConfigMsg::SpeexVADThreshold,
                                )
                                .step(1),
                            )
                    })),
            )
            .push(
                settings::section()
                    .title(fl!("gain_control"))
                    .add(
                        row()
                            .align_y(Vertical::Center)
                            .push(text(fl!("auto_gain_control")))
                            .push(space::horizontal())
                            .push(
                                toggler(config.speex_agc_enabled)
                                    .on_toggle(ConfigMsg::SpeexAGCEnabled),
                            ),
                    )
                    .add_maybe((config.speex_agc_enabled).then(|| {
                        row()
                            .align_y(Vertical::Center)
                            .spacing(10)
                            .push(text(format!("{}", config.speex_agc_target)))
                            .push(
                                widget::slider(
                                    8000..=65535,
                                    config.speex_agc_target as i32,
                                    ConfigMsg::SpeexAGCTarget,
                                )
                                .step(1),
                            )
                    }))
                    .add(
                        row()
                            .align_y(Vertical::Center)
                            .push(text(fl!("amplify")))
                            .push(space::horizontal())
                            .push(toggler(config.amplify).on_toggle(ConfigMsg::Amplify)),
                    )
                    .add_maybe((config.amplify).then(|| {
                        row()
                            .align_y(Vertical::Center)
                            .spacing(10)
                            .push(text(format!("{:.1}", config.amplify_value)))
                            .push(
                                widget::slider(
                                    0.0..=10.0,
                                    config.amplify_value,
                                    ConfigMsg::AmplifyValue,
                                )
                                .step(0.1_f32),
                            )
                    })),
            )
            .push(
                settings::section()
                    .title(fl!("dereverberation"))
                    .add(
                        row()
                            .align_y(Vertical::Center)
                            .push(text(fl!("dereverberation_enabled")))
                            .push(space::horizontal())
                            .push(
                                toggler(config.speex_dereverb_enabled)
                                    .on_toggle(ConfigMsg::SpeexDereverbEnabled),
                            ),
                    )
                    .add_maybe((config.speex_dereverb_enabled).then(|| {
                        row()
                            .align_y(Vertical::Center)
                            .spacing(10)
                            .push(text(format!("{:.1}", config.speex_dereverb_level)))
                            .push(
                                widget::slider(
                                    0.0..=1.0,
                                    config.speex_dereverb_level,
                                    ConfigMsg::SpeexDereverbLevel,
                                )
                                .step(0.1_f32),
                            )
                    })),
            )
            .push(
                button::text(fl!("reset_denoise_settings"))
                    .on_press(ConfigMsg::ResetDenoiseSettings),
            )
            .push(
                settings::section().title("Audio Effect").add(
                    row()
                        .align_y(Vertical::Center)
                        .push(text("Audio Effect"))
                        .push(space::horizontal())
                        .push(pick_list(
                            AudioEffect::VALUES,
                            Some(&config.post_effect),
                            ConfigMsg::PostAudioEffect,
                        )),
                ),
            )
            .push(
                settings::section()
                    .title(fl!("title_app"))
                    .add_maybe(if cfg!(target_os = "windows") {
                        Some(
                            row()
                                .align_y(Vertical::Center)
                                .push(text(fl!("start_at_login")))
                                .push(space::horizontal())
                                .push(
                                    toggler(config.start_at_login)
                                        .on_toggle(ConfigMsg::StartAtLogin),
                                ),
                        )
                    } else {
                        None
                    })
                    .add(
                        row()
                            .align_y(Vertical::Center)
                            .push(text(fl!("start_minimized")))
                            .push(space::horizontal())
                            .push(
                                toggler(config.start_minimized)
                                    .on_toggle(ConfigMsg::StartMinimized),
                            ),
                    )
                    .add(
                        row()
                            .align_y(Vertical::Center)
                            .push(text(fl!("auto_connect")))
                            .push(space::horizontal())
                            .push(toggler(config.auto_connect).on_toggle(ConfigMsg::AutoConnect)),
                    )
                    .add(
                        row()
                            .align_y(Vertical::Center)
                            .push(text(fl!("show_stream_metrics")))
                            .push(space::horizontal())
                            .push(
                                toggler(config.show_stream_metrics)
                                    .on_toggle(ConfigMsg::ShowStreamMetrics),
                            ),
                    )
                    .add(
                        row()
                            .align_y(Vertical::Center)
                            .push(text(fl!("theme")))
                            .push(space::horizontal())
                            .push(pick_list(
                                AppTheme::VALUES,
                                Some(&config.theme),
                                ConfigMsg::Theme,
                            )),
                    )
                    .add(widget::settings::item::builder(fl!("about")).control(
                        button::text(fl!("about_open")).on_press(ConfigMsg::ToggleAboutWindow),
                    )),
            ),
    )
    .into()
}

static ABOUT: LazyLock<About> = LazyLock::new(|| {
    About::default()
        .name(APP)
        .icon(widget_icon_handle!("icon").symbolic(false))
        .license("GPL-3.0-only")
        .links([
            (
                fl!("repository"),
                "https://github.com/teamclouday/AndroidMic",
            ),
            (
                fl!("issues_tracker"),
                "https://github.com/teamclouday/AndroidMic/issues",
            ),
        ])
        .developers([
            ("wiiznokes", "wiiznokes2@gmail.com"),
            ("teamclouday", "teamclouday@gmail.com"),
        ])
        .version(format!(
            "{}-{}",
            env!("CARGO_PKG_VERSION"),
            env!("ANDROID_MIC_COMMIT")
        ))
});

pub fn about_window() -> Element<'static, AppMsg> {
    container(widget::about(&ABOUT, |url| {
        AppMsg::LinkClicked(url.to_owned())
    }))
    .padding(20)
    .into()
}

pub fn export_info_window(app: &AppState) -> Element<'_, AppMsg> {
    let mode = app.config.data().connection_mode.clone();

    column()
        .align_x(Horizontal::Center)
        .width(Length::Fill)
        .spacing(20)
        .padding(20)
        .push(text(fl!("scan_to_connect")))
        .push_maybe(app.qr_data.as_ref().map(|data| {
            container(widget::qr_code(data).cell_size(8))
                .width(Length::Fill)
                .align_x(Horizontal::Center)
        }))
        .push_maybe(
            app.endpoint_id
                .clone()
                .filter(|_| mode == ConnectionMode::Quic)
                .map(|endpoint_id| {
                    row()
                        .push(text("Endpoint ID: "))
                        .push(text(endpoint_id).selectable())
                }),
        )
        .into()
}
