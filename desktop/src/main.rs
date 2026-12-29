mod autostart;
mod format;
mod tray;
mod ui;

use adw::prelude::*;
use gtk4 as gtk;
use gtk4::{gdk, gio, glib};
use libadwaita as adw;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use tokio::sync::mpsc;
use wet_core::{Engine, StartOptions};

use crate::tray::TrayAction;
use crate::ui::WetWindow;

const APP_ID: &str = "run.ntsn.wet";

fn config_dir() -> std::path::PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join("wet")
}

fn default_downloads() -> std::path::PathBuf {
    dirs::download_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
        .unwrap_or_else(|| config_dir().join("received"))
}

fn main() -> glib::ExitCode {
    wet_core::init_logging();
    autostart::ensure_user_fonts();

    let start_background = std::env::args().any(|a| a == "--background");

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .expect("tokio runtime");

    let engine: Arc<Engine> = rt
        .block_on(Engine::start(StartOptions {
            data_dir: config_dir(),
            device_name: None,
            platform: "linux".into(),
            port: wet_core::DEFAULT_PORT,
            discovery_port: None,
            default_destination_dir: Some(default_downloads()),
        }))
        .expect("failed to start wet engine");

    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::FLAGS_NONE)
        .build();

    // Hold the application alive so closing the window keeps wet running quietly
    // in the background, discoverable and ready to receive transfers.
    let hold_guard: Rc<RefCell<Option<gio::ApplicationHoldGuard>>> = Rc::new(RefCell::new(None));
    let ui_cell: Rc<RefCell<Option<Rc<WetWindow>>>> = Rc::new(RefCell::new(None));
    let rt_handle = rt.handle().clone();

    {
        let engine = engine.clone();
        let ui_cell = ui_cell.clone();
        let hold_guard = hold_guard.clone();
        let rt_handle = rt_handle.clone();
        let first_activate = Rc::new(RefCell::new(true));

        app.connect_activate(move |app| {
            // If already created, just raise the existing window and probe Wi-Fi!
            if let Some(existing) = ui_cell.borrow().as_ref() {
                engine.probe_now();
                existing.window.present();
                return;
            }

            // Load custom CSS
            let provider = gtk::CssProvider::new();
            provider.load_from_string(include_str!("style.css"));
            if let Some(display) = gdk::Display::default() {
                gtk::style_context_add_provider_for_display(
                    &display,
                    &provider,
                    gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
                );
            }

            *hold_guard.borrow_mut() = Some(app.hold());

            let wet_ui = WetWindow::new(app, engine.clone(), rt_handle.clone());
            *ui_cell.borrow_mut() = Some(wet_ui.clone());

            // Bridge engine broadcast events directly into GLib MainContext (0% idle CPU!)
            let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
            let mut sub = engine.subscribe();
            rt_handle.spawn(async move {
                loop {
                    match sub.recv().await {
                        Ok(ev) => {
                            if ev_tx.send(ev).is_err() {
                                break;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            let _ = ev_tx.send(wet_core::EngineEvent::StateChanged);
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            });

            {
                let ui_ref = wet_ui.clone();
                glib::MainContext::default().spawn_local(async move {
                    while let Some(ev) = ev_rx.recv().await {
                        ui_ref.handle_event(ev);
                    }
                });
            }

            // System tray icon (StatusNotifierItem)
            let (tray_tx, mut tray_rx) = mpsc::unbounded_channel();
            tray::spawn_tray(&rt_handle, engine.clone(), tray_tx);
            {
                let ui_ref = wet_ui.clone();
                let eng = engine.clone();
                let app_ref = app.clone();
                let guard = hold_guard.clone();
                glib::MainContext::default().spawn_local(async move {
                    while let Some(action) = tray_rx.recv().await {
                        match action {
                            TrayAction::ShowWindow => {
                                eng.probe_now();
                                ui_ref.window.present();
                            }
                            TrayAction::OpenDestination => {
                                autostart::open_folder(&eng.snapshot().destination_dir);
                            }
                            TrayAction::Quit => {
                                guard.borrow_mut().take();
                                ui_ref.window.close();
                                app_ref.quit();
                                break;
                            }
                        }
                    }
                });
            }

            let is_first = *first_activate.borrow();
            *first_activate.borrow_mut() = false;
            if !(is_first && start_background) {
                wet_ui.window.present();
            }
        });
    }

    // Pass only argv[0] to GTK so our custom `--background` flag doesn't confuse GApplication.
    let args: Vec<String> = std::env::args().take(1).collect();
    let code = app.run_with_args(&args);

    rt.block_on(engine.shutdown());
    code
}
