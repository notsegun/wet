use ksni::menu::StandardItem;
use ksni::{Icon, MenuItem, Tray, TrayMethods};
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedSender;
use wet_core::Engine;

#[derive(Debug, Clone)]
pub enum TrayAction {
    ShowWindow,
    OpenDestination,
    Quit,
}

struct WetTray {
    engine: Arc<Engine>,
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
    // StatusNotifierItem expects ARGB32 network byte order (big-endian: A, R, G, B).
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
        let online = snap.devices.iter().filter(|d| d.online).count();
        let desc = if snap.active_transfers > 0 {
            format!("{} active transfer(s)", snap.active_transfers)
        } else if online > 0 {
            format!("Ready · {online} device(s) on Wi-Fi")
        } else {
            format!("Discoverable as {}", snap.device_name)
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
        let status_label = format!("Save to {}", crate::format::short_path(&snap.destination_dir));
        vec![
            MenuItem::Standard(StandardItem {
                label: "Open wet".into(),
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
            MenuItem::Separator,
            MenuItem::Standard(StandardItem {
                label: "Quit wet".into(),
                activate: Box::new(|this: &mut Self, _| {
                    let _ = this.tx.send(TrayAction::Quit);
                }),
                ..Default::default()
            }),
        ]
    }
}

pub fn spawn_tray(rt: &tokio::runtime::Handle, engine: Arc<Engine>, tx: UnboundedSender<TrayAction>) {
    let icon_pixmap = load_embedded_tray_icon();
    rt.spawn(async move {
        let tray = WetTray {
            engine,
            tx,
            icon_pixmap,
        };
        let _ = tray.spawn().await;
    });
}
