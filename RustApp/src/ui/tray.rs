use cosmic::iced::{futures::Stream, stream};
use futures::SinkExt;
use tokio::sync::mpsc;

use crate::fl;

#[derive(Debug, Clone)]
pub enum SystemTrayMsg {
    Show,
    Connect,
    Disconnect,
    Exit,
    Ready(mpsc::Sender<TrayMenuState>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayAction {
    Connect,
    StopListening,
    Disconnect,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayMenuState {
    pub connect_enabled: bool,
    pub stop_enabled: bool,
    pub action: TrayAction,
    pub status: String,
    pub stop_label: String,
}

impl Default for TrayMenuState {
    fn default() -> Self {
        TrayMenuState {
            connect_enabled: true,
            stop_enabled: false,
            action: TrayAction::None,
            status: fl!("state_disconnected"),
            stop_label: fl!("tray_disconnect"),
        }
    }
}

struct SystemTray {
    // sub to backend
    tx: mpsc::UnboundedSender<TrayMenuState>,
    // backend to sub
    rx: mpsc::UnboundedReceiver<SystemTrayMsg>,
}

pub fn sub() -> impl Stream<Item = SystemTrayMsg> {
    stream::channel(
        1,
        |mut sender: futures::channel::mpsc::Sender<SystemTrayMsg>| async move {
            let mut tray = match create_system_tray() {
                Ok(tray) => tray,
                Err(e) => {
                    error!("tray {e}");
                    return;
                }
            };

            let (tx, mut rx) = mpsc::channel(5);

            let _ = sender.send(SystemTrayMsg::Ready(tx)).await;

            loop {
                tokio::select! {
                    msg = rx.recv() => {
                        match msg {
                            Some(state) => {
                                let _ = tray.tx.send(state);
                            }
                            None => {
                                debug!("tray channel closed");
                                return;
                            }
                        }
                    }
                    msg = tray.rx.recv() => {
                         match msg {
                            Some(event) => {
                                let _ = sender.send(event).await;
                            }
                            None => {
                                debug!("tray channel closed");
                                return;
                            }
                        }
                    }
                }
            }
        },
    )
}

#[cfg(not(target_os = "linux"))]
mod tray_icon_backend {
    use std::sync::Arc;
    use tokio::sync::{Mutex, mpsc};
    use tray_icon::{
        TrayIcon, TrayIconBuilder, TrayIconEvent,
        menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    };

    use crate::{fl, tray_icon};

    use super::{SystemTrayMsg, SystemTrayStream};

    pub struct SystemTray {
        tray_icon: TrayIcon,
        item_status: MenuItem,
        item_connect: MenuItem,
        item_disconnect: MenuItem,
    }

    impl SystemTray {
        pub fn new() -> anyhow::Result<(Self, SystemTrayStream)> {
            let item_show = MenuItem::new(fl!("tray_show_window"), true, None);
            let item_status = MenuItem::new(fl!("state_disconnected"), false, None);
            let item_connect = MenuItem::new(fl!("tray_connect"), true, None);
            let item_disconnect = MenuItem::new(fl!("tray_disconnect"), true, None);
            let item_exit = MenuItem::new(fl!("tray_exit"), true, None);

            let item_show_id = item_show.id().clone();
            let item_connect_id = item_connect.id().clone();
            let item_disconnect_id = item_disconnect.id().clone();
            let item_exit_id = item_exit.id().clone();

            let menu = Menu::with_items(&[
                &item_show,
                &item_status,
                &item_connect,
                &item_disconnect,
                &PredefinedMenuItem::separator(),
                &item_exit,
            ])?;

            let tray_icon = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_tooltip("AndroidMic")
                .with_icon(tray_icon!("icon")?)
                .build()?;

            // set up event channel
            let (sender, receiver) = mpsc::unbounded_channel();

            let menu_sender = sender.clone();
            MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
                let _ = match event.id {
                    id if id == item_show_id => menu_sender.send(SystemTrayMsg::Show),
                    id if id == item_connect_id => menu_sender.send(SystemTrayMsg::Connect),
                    id if id == item_disconnect_id => menu_sender.send(SystemTrayMsg::Disconnect),
                    id if id == item_exit_id => menu_sender.send(SystemTrayMsg::Exit),
                    _ => return,
                };
            }));

            let tray_sender = sender.clone();
            TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
                if let TrayIconEvent::DoubleClick { .. } = event {
                    let _ = tray_sender.send(SystemTrayMsg::Show);
                }
            }));

            Ok((
                Self {
                    tray_icon,
                    item_status,
                    item_connect,
                    item_disconnect,
                },
                SystemTrayStream {
                    receiver: Arc::new(Mutex::new(receiver)),
                },
            ))
        }

        pub fn update_menu_state(
            &mut self,
            status: &str,
            connect_enabled: bool,
            stop_enabled: bool,
            stop_label: &str,
        ) {
            self.item_status.set_text(status);
            self.item_status.set_enabled(false);
            self.item_connect.set_enabled(connect_enabled);
            self.item_disconnect.set_text(stop_label);
            self.item_disconnect.set_enabled(stop_enabled);
            let _ = self
                .tray_icon
                .set_tooltip(Some(format!("AndroidMic - {}", status)))
                .map_err(|e| {
                    error!("failed to set tray icon tooltip: {e}");
                });
        }
    }
}

#[cfg(target_os = "linux")]
use ksni_backend::create_system_tray;

#[cfg(target_os = "linux")]
mod ksni_backend {
    use futures::SinkExt;
    use ksni::TrayMethods;
    use ksni::menu::{MenuItem as MenuEntry, StandardItem};

    use tokio::sync::mpsc;

    use crate::ui::tray::{SystemTray, TrayMenuState};
    use crate::{fl, utils::APP_ID};

    use super::SystemTrayMsg;

    struct KsniTray {
        event_sender: mpsc::UnboundedSender<SystemTrayMsg>,
        description: String,
        state: TrayMenuState,
    }

    impl KsniTray {
        fn notify(&self, msg: SystemTrayMsg) {
            let _ = self.event_sender.send(msg);
        }

        fn apply(&mut self, state: TrayMenuState) {
            self.description = format!("AndroidMic - {}", state.status);
            self.state = state;
        }

        fn icon_pixmap() -> Vec<ksni::Icon> {
            let svg = include_bytes!("../../res/icons/icon.svg");

            [32, 64]
                .into_iter()
                .filter_map(|size| {
                    let opt = resvg::usvg::Options::default();
                    let resolver = resvg::usvg::Resolvers::default();
                    let tree = resvg::usvg::Tree::from_data(svg, &opt, &resolver).ok()?;
                    let viewbox = tree.size();

                    let mut pixmap = resvg::tiny_skia::Pixmap::new(size, size)?;
                    resvg::render(
                        &tree,
                        resvg::tiny_skia::Transform::from_scale(
                            size as f32 / viewbox.width(),
                            size as f32 / viewbox.height(),
                        ),
                        &mut pixmap.as_mut(),
                    );

                    let mut data = pixmap.data().to_vec();
                    // RGBA to ARGB32, network byte order
                    for pixel in data.as_chunks_mut::<4>().0 {
                        pixel.rotate_right(1);
                    }

                    Some(ksni::Icon {
                        width: size as i32,
                        height: size as i32,
                        data,
                    })
                })
                .collect()
        }
    }

    impl ksni::Tray for KsniTray {
        fn id(&self) -> String {
            APP_ID.into()
        }

        fn title(&self) -> String {
            "AndroidMic".into()
        }

        fn status(&self) -> ksni::Status {
            ksni::Status::Active
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            Self::icon_pixmap()
        }

        fn tool_tip(&self) -> ksni::ToolTip {
            ksni::ToolTip {
                icon_name: String::new(),
                icon_pixmap: Self::icon_pixmap(),
                title: "AndroidMic".into(),
                description: self.description.clone(),
            }
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            self.notify(SystemTrayMsg::Show);
        }

        fn menu(&self) -> Vec<MenuEntry<Self>> {
            vec![
                StandardItem {
                    label: fl!("tray_show_window"),
                    activate: Box::new(|this: &mut Self| this.notify(SystemTrayMsg::Show)),
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: self.state.status.clone(),
                    enabled: false,
                    activate: Box::new(|_this: &mut Self| {}),
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: fl!("tray_connect"),
                    enabled: self.state.connect_enabled,
                    activate: Box::new(|this: &mut Self| this.notify(SystemTrayMsg::Connect)),
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: self.state.stop_label.clone(),
                    enabled: self.state.stop_enabled,
                    activate: Box::new(|this: &mut Self| this.notify(SystemTrayMsg::Disconnect)),
                    ..Default::default()
                }
                .into(),
                MenuEntry::Separator,
                StandardItem {
                    label: fl!("tray_exit"),
                    activate: Box::new(|this: &mut Self| this.notify(SystemTrayMsg::Exit)),
                    ..Default::default()
                }
                .into(),
            ]
        }
    }

    pub fn create_system_tray() -> anyhow::Result<SystemTray> {
        let (event_sender, event_receiver) = mpsc::unbounded_channel();
        let (state_sender, mut state_receiver) = mpsc::unbounded_channel();

        // run the tray service on a dedicated thread with its own runtime
        // so dbus calls never block the UI event loop
        std::thread::Builder::new()
            .name("tray".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        error!("failed to create tray runtime: {e}");
                        return;
                    }
                };

                rt.block_on(async move {
                    let tray = KsniTray {
                        event_sender,
                        description: "AndroidMic".into(),
                        state: TrayMenuState::default(),
                    };

                    let handle = match tray.spawn().await {
                        Ok(handle) => handle,
                        Err(e) => {
                            error!("failed to create system tray: {e}");
                            return;
                        }
                    };

                    while let Some(state) = state_receiver.recv().await {
                        handle.update(|tray: &mut KsniTray| tray.apply(state)).await;
                    }

                    handle.shutdown().await;
                });
            })
            .map_err(|e| anyhow::anyhow!("failed to spawn tray thread: {e}"))?;

        Ok(SystemTray {
            tx: state_sender,
            rx: event_receiver,
        })
    }
}
