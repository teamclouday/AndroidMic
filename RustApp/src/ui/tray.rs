use tokio::sync::mpsc;

use std::sync::Arc;
use tray_icon::{
    MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

use tokio_stream::wrappers::UnboundedReceiverStream;

use crate::fl;

use crate::tray_icon;

#[derive(Debug, Clone)]
pub enum SystemTrayMsg {
    Show,
    Connect,
    Disconnect,
    Exit,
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

pub struct SystemTray {
    tray_icon: TrayIcon,
    item_connect: MenuItem,
    item_disconnect: MenuItem,
}

impl SystemTray {
    pub fn new() -> anyhow::Result<(SystemTray, UnboundedReceiverStream<SystemTrayMsg>)> {
        let item_show = MenuItem::new(fl!("tray_show_window"), true, None);
        let item_connect = MenuItem::new(fl!("tray_connect"), true, None);
        let item_disconnect = MenuItem::new(fl!("tray_disconnect"), true, None);
        let item_exit = MenuItem::new(fl!("tray_exit"), true, None);

        let item_show_id = item_show.id().clone();
        let item_connect_id = item_connect.id().clone();
        let item_disconnect_id = item_disconnect.id().clone();
        let item_exit_id = item_exit.id().clone();

        let menu = Menu::with_items(&[
            &item_show,
            &item_connect,
            &item_disconnect,
            &PredefinedMenuItem::separator(),
            &item_exit,
        ])?;

        let tray_icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(cfg!(not(target_os = "windows")))
            .with_tooltip("AndroidMic")
            .with_icon(tray_icon!("icon")?)
            .build()?;

        // set up event channel
        let (sender, receiver) = mpsc::unbounded_channel();

        let menu_sender = sender.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            let _ = match event.id {
                id if id == item_show_id => menu_sender.send(SystemTrayMsg::Show),
                id if id == item_connect_id => menu_sender.send(SystemTrayMsg::Connect),
                id if id == item_disconnect_id => menu_sender.send(SystemTrayMsg::Disconnect),
                id if id == item_exit_id => menu_sender.send(SystemTrayMsg::Exit),
                _ => return,
            };
        })));

        let tray_sender = sender.clone();
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            let show = match event {
                TrayIconEvent::DoubleClick { .. } => true,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } => cfg!(target_os = "windows"),
                _ => false,
            };
            if show {
                let _ = tray_sender.send(SystemTrayMsg::Show);
            }
        }));

        Ok((
            SystemTray {
                tray_icon,
                item_connect,
                item_disconnect,
            },
            UnboundedReceiverStream::new(receiver),
        ))
    }

    pub fn apply_state(&self, state: TrayMenuState) -> anyhow::Result<()> {
        self.item_connect.set_enabled(state.connect_enabled);
        self.item_disconnect.set_text(state.stop_label);
        self.item_disconnect.set_enabled(state.stop_enabled);
        let _ = self
            .tray_icon
            .set_tooltip(Some(format!("AndroidMic - {}", state.status)))
            .map_err(|e| {
                error!("failed to set tray icon tooltip: {e}");
            });

        Ok(())
    }
}
