use ksni::menu::StandardItem;
use ksni::{Icon, MenuItem, Tray, TrayMethods};
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedSender;
use wet_core::Engine;

use crate::updater::{DesktopUpdater, UpdatePhase};

#[derive(Debug, Clone)]
pub enum TrayAction {
    ShowWindow,
    OpenDestination,
    CheckUpdates,
    OpenUpdate,
    Quit,
}

struct WetTray {
    engine: Arc<Engine>,
    updater: Arc<DesktopUpdater>,
    tx: UnboundedSender<TrayAction>,
    icon_pixmap: Vec<Icon>,
}

fn load_embedded_tray_icon() -> Vec<Icon> {
    let bytes = include_bytes!("../assets/wet-tray.png");
    let Ok(img) = image::load_from_memory(bytes) else {
        return Vec::new();
    };
    let rgba = img.to_rgba8();
    let (width, height) = rgba.dimensions();
    let mut argb = Vec::with_capacity((width * height * 4) as usize);
    for px in rgba.pixels() {
        argb.push(px[3]);
        argb.push(px[0]);
        argb.push(px[1]);
        argb.push(px[2]);
    }
    vec![Icon {
        width: width as i32,
        height: height as i32,
        data: argb,
    }]
}

impl Tray for WetTray {
    fn id(&self) -> String {
        "run.ntsn.wet".into()
    }

    fn title(&self) -> String {
        "wet".into()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        self.icon_pixmap.clone()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        let snap = self.engine.snapshot();
        let upd = self.updater.state();
        let online = snap.devices.iter().filter(|d| d.online).count();
        let desc = if snap.active_transfers > 0 {
            format!("{} active transfer(s)", snap.active_transfers)
        } else if upd.phase == UpdatePhase::ReadyToInstall {
            let v = upd
                .release
                .as_ref()
                .map(|r| r.version.as_str())
                .unwrap_or("update");
            format!("update v{v} ready to install")
        } else if online > 0 {
            format!("ready · {online} device(s) on wi-fi")
        } else {
            format!("discoverable as {}", snap.device_name)
        };
        ksni::ToolTip {
            title: "wet".into(),
            description: desc,
            icon_name: String::new(),
            icon_pixmap: Vec::new(),
        }
    }

    fn activate(&mut self, _x: i32, _y: i32, _xdg_token: Option<String>) {
        let _ = self.tx.send(TrayAction::ShowWindow);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let snap = self.engine.snapshot();
        let upd = self.updater.state();
        let status_label = format!("save to {}", crate::format::short_path(&snap.destination_dir));

        let (update_label, update_action) = match upd.phase {
            UpdatePhase::ReadyToInstall => {
                let v = upd
                    .release
                    .as_ref()
                    .map(|r| format!("v{}", r.version))
                    .unwrap_or_else(|| "update".into());
                (format!("restart to install {v}"), TrayAction::OpenUpdate)
            }
            UpdatePhase::Available => {
                let v = upd
                    .release
                    .as_ref()
                    .map(|r| format!("v{}", r.version))
                    .unwrap_or_else(|| "update".into());
                (format!("update available ({v})"), TrayAction::OpenUpdate)
            }
            UpdatePhase::Downloading => (
                format!("downloading update ({}%)", upd.download_percent()),
                TrayAction::OpenUpdate,
            ),
            UpdatePhase::Checking => ("checking for updates…".into(), TrayAction::CheckUpdates),
            _ => ("check for updates".into(), TrayAction::CheckUpdates),
        };

        vec![
            MenuItem::Standard(StandardItem {
                label: "open wet".into(),
                activate: Box::new(|this: &mut Self, _| {
                    let _ = this.tx.send(TrayAction::ShowWindow);
                }),
                ..Default::default()
            }),
            MenuItem::Standard(StandardItem {
                label: status_label,
                activate: Box::new(|this: &mut Self, _| {
                    let _ = this.tx.send(TrayAction::OpenDestination);
                }),
                ..Default::default()
            }),
            MenuItem::Standard(StandardItem {
                label: update_label,
                activate: Box::new(move |this: &mut Self, _| {
                    let _ = this.tx.send(update_action.clone());
                }),
                ..Default::default()
            }),
            MenuItem::Separator,
            MenuItem::Standard(StandardItem {
                label: "quit wet".into(),
                activate: Box::new(|this: &mut Self, _| {
                    let _ = this.tx.send(TrayAction::Quit);
                }),
                ..Default::default()
            }),
        ]
    }
}

pub fn spawn_tray(
    rt: &tokio::runtime::Handle,
    engine: Arc<Engine>,
    updater: Arc<DesktopUpdater>,
    tx: UnboundedSender<TrayAction>,
) {
    let icon_pixmap = load_embedded_tray_icon();
    rt.spawn(async move {
        let tray = WetTray {
            engine,
            updater,
            tx,
            icon_pixmap,
        };
        let _ = tray.spawn().await;
    });
}
