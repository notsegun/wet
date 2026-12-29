use adw::prelude::*;
use gtk4 as gtk;
use gtk4::{gdk, gio, glib};
use libadwaita as adw;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use wet_core::{DeviceView, Engine, EngineEvent, EngineSnapshot, SettingsPatch, TransferView, TrustPromptView};

use crate::autostart;
use crate::format::{format_bytes, format_eta, format_speed, format_transfer_stats, short_path};
use crate::updater::{
    DesktopUpdater, UpdateErrorContext, UpdatePhase, UpdateState, DEFAULT_RELEASE_HISTORY_URL,
};

struct SettingsUpdateRefs {
    row: glib::WeakRef<adw::ActionRow>,
    btn: glib::WeakRef<gtk::Button>,
}

pub struct WetWindow {
    pub window: adw::ApplicationWindow,
    engine: Arc<Engine>,
    updater: Arc<DesktopUpdater>,
    rt: tokio::runtime::Handle,
    on_restart: Rc<dyn Fn(PathBuf)>,
    selected_device_id: Rc<RefCell<Option<String>>>,
    update_pill_btn: gtk::Button,
    update_box: gtk::Box,
    devices_box: gtk::Box,
    trust_box: gtk::Box,
    drop_frame: gtk::Box,
    drop_title: gtk::Label,
    drop_subtitle: gtk::Label,
    status_pill: gtk::Label,
    transfers_section: gtk::Box,
    transfers_list: gtk::Box,
    footer_dest_btn: gtk::Button,
    toast_overlay: adw::ToastOverlay,
    is_dragging: Rc<RefCell<bool>>,
    notified_update_version: Rc<RefCell<Option<String>>>,
    settings_update_refs: Rc<RefCell<Option<SettingsUpdateRefs>>>,
}

impl WetWindow {
    pub fn new(
        app: &adw::Application,
        engine: Arc<Engine>,
        updater: Arc<DesktopUpdater>,
        rt: tokio::runtime::Handle,
        on_restart: Rc<dyn Fn(PathBuf)>,
    ) -> Rc<Self> {
        let style_manager = adw::StyleManager::default();
        let initial = engine.snapshot();
        apply_theme_preference(&style_manager, &initial.settings.theme);

        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("wet")
            .default_width(470)
            .default_height(640)
            .width_request(390)
            .height_request(520)
            .build();
        window.add_css_class("wet-window");
        sync_window_theme_class(&window, style_manager.is_dark());

        // Keep window dark/light CSS class in sync when GNOME toggles theme live!
        {
            let win_weak = window.downgrade();
            style_manager.connect_dark_notify(move |sm| {
                if let Some(w) = win_weak.upgrade() {
                    sync_window_theme_class(&w, sm.is_dark());
                }
            });
        }

        // Header bar: crisp lowercase "wet." wordmark left, status & settings right
        let header = adw::HeaderBar::new();
        header.add_css_class("wet-header");
        header.set_show_title(false);

        let brand_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        brand_box.set_margin_start(6);
        let word = gtk::Label::new(Some("wet"));
        word.add_css_class("wet-wordmark");
        let dot = gtk::Label::new(Some("."));
        dot.add_css_class("wet-wordmark-dot");
        brand_box.append(&word);
        brand_box.append(&dot);
        header.pack_start(&brand_box);

        let status_pill = gtk::Label::new(Some("ready"));
        status_pill.add_css_class("wet-status-pill");
        header.pack_end(&status_pill);

        let update_pill_btn = gtk::Button::with_label("update");
        update_pill_btn.add_css_class("wet-update-pill");
        update_pill_btn.set_visible(false);
        header.pack_end(&update_pill_btn);

        let settings_btn = gtk::Button::from_icon_name("emblem-system-symbolic");
        settings_btn.set_tooltip_text(Some("settings"));
        settings_btn.add_css_class("flat");
        header.pack_end(&settings_btn);

        let refresh_btn = gtk::Button::from_icon_name("view-refresh-symbolic");
        refresh_btn.set_tooltip_text(Some("scan wi-fi for devices"));
        refresh_btn.add_css_class("flat");
        header.pack_end(&refresh_btn);

        // Main scrollable content
        let content = gtk::Box::new(gtk::Orientation::Vertical, 18);
        content.set_margin_top(18);
        content.set_margin_bottom(18);
        content.set_margin_start(20);
        content.set_margin_end(20);

        // 0. In-app update card container (hidden when up to date)
        let update_box = gtk::Box::new(gtk::Orientation::Vertical, 10);
        update_box.set_visible(false);
        content.append(&update_box);

        // 1. Trust prompt container (hidden when empty)
        let trust_box = gtk::Box::new(gtk::Orientation::Vertical, 10);
        trust_box.set_visible(false);
        content.append(&trust_box);

        // 2. Devices strip
        let devices_header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let dev_label = gtk::Label::new(Some("devices on wi-fi"));
        dev_label.add_css_class("wet-section-label");
        dev_label.set_halign(gtk::Align::Start);
        dev_label.set_hexpand(true);
        devices_header.append(&dev_label);
        content.append(&devices_header);

        let devices_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .min_content_height(52)
            .build();
        let devices_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        devices_scroll.set_child(Some(&devices_box));
        content.append(&devices_scroll);

        // 3. Hero Drop Zone
        let drop_frame = gtk::Box::new(gtk::Orientation::Vertical, 12);
        drop_frame.add_css_class("wet-dropzone");
        drop_frame.set_halign(gtk::Align::Fill);
        drop_frame.set_valign(gtk::Align::Fill);
        drop_frame.set_vexpand(true);
        drop_frame.set_hexpand(true);

        let drop_inner = gtk::Box::new(gtk::Orientation::Vertical, 10);
        drop_inner.set_valign(gtk::Align::Center);
        drop_inner.set_halign(gtk::Align::Center);
        drop_inner.set_vexpand(true);

        let glyph_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        glyph_box.add_css_class("wet-drop-glyph");
        glyph_box.set_halign(gtk::Align::Center);
        glyph_box.set_valign(gtk::Align::Center);
        let glyph_icon = gtk::Image::from_icon_name("document-send-symbolic");
        glyph_icon.set_pixel_size(24);
        glyph_icon.set_halign(gtk::Align::Center);
        glyph_icon.set_valign(gtk::Align::Center);
        glyph_icon.set_vexpand(true);
        glyph_box.append(&glyph_icon);

        let drop_title = gtk::Label::new(Some("drop files or folders"));
        drop_title.add_css_class("wet-drop-title");
        drop_title.set_wrap(true);
        drop_title.set_justify(gtk::Justification::Center);

        let drop_subtitle = gtk::Label::new(Some("click anywhere here to browse"));
        drop_subtitle.add_css_class("wet-drop-subtitle");
        drop_subtitle.set_wrap(true);
        drop_subtitle.set_justify(gtk::Justification::Center);

        let pick_btns = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        pick_btns.set_halign(gtk::Align::Center);
        pick_btns.set_margin_top(6);

        let choose_files_btn = gtk::Button::with_label("choose files");
        choose_files_btn.add_css_class("wet-primary");

        let choose_folder_btn = gtk::Button::with_label("choose folder");
        choose_folder_btn.add_css_class("wet-secondary");

        pick_btns.append(&choose_files_btn);
        pick_btns.append(&choose_folder_btn);

        drop_inner.append(&glyph_box);
        drop_inner.append(&drop_title);
        drop_inner.append(&drop_subtitle);
        drop_inner.append(&pick_btns);
        drop_frame.append(&drop_inner);
        content.append(&drop_frame);

        // 4. Transfers section (active & recent)
        let transfers_section = gtk::Box::new(gtk::Orientation::Vertical, 10);
        transfers_section.set_visible(false);

        let tx_hdr = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let tx_lbl = gtk::Label::new(Some("transfers"));
        tx_lbl.add_css_class("wet-section-label");
        tx_lbl.set_hexpand(true);
        tx_lbl.set_halign(gtk::Align::Start);
        let clear_btn = gtk::Button::with_label("clear");
        clear_btn.add_css_class("flat");
        clear_btn.add_css_class("wet-muted");
        tx_hdr.append(&tx_lbl);
        tx_hdr.append(&clear_btn);
        transfers_section.append(&tx_hdr);

        let transfers_list = gtk::Box::new(gtk::Orientation::Vertical, 8);
        transfers_section.append(&transfers_list);
        content.append(&transfers_section);

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .vexpand(true)
            .child(&content)
            .build();

        // Subtle footer bar showing configured destination folder
        let footer = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        footer.add_css_class("wet-footer-bar");
        let dest_lbl = gtk::Label::new(Some("saving incoming files to"));
        dest_lbl.add_css_class("wet-muted");
        let footer_dest_btn = gtk::Button::with_label(&short_path(&initial.destination_dir));
        footer_dest_btn.add_css_class("flat");
        footer_dest_btn.set_tooltip_text(Some("open destination folder"));
        footer.append(&dest_lbl);
        footer.append(&footer_dest_btn);

        let root_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root_box.append(&header);
        root_box.append(&scroller);
        root_box.append(&footer);

        let toast_overlay = adw::ToastOverlay::new();
        toast_overlay.set_child(Some(&root_box));
        window.set_content(Some(&toast_overlay));

        let ui = Rc::new(Self {
            window,
            engine,
            updater: updater.clone(),
            rt,
            on_restart,
            selected_device_id: Rc::new(RefCell::new(initial.preferred_device_id.clone())),
            update_pill_btn,
            update_box,
            devices_box,
            trust_box,
            drop_frame,
            drop_title,
            drop_subtitle,
            status_pill,
            transfers_section,
            transfers_list,
            footer_dest_btn,
            toast_overlay,
            is_dragging: Rc::new(RefCell::new(false)),
            notified_update_version: Rc::new(RefCell::new(None)),
            settings_update_refs: Rc::new(RefCell::new(None)),
        });

        ui.wire_interactions(
            &refresh_btn,
            &settings_btn,
            &choose_files_btn,
            &choose_folder_btn,
            &clear_btn,
        );
        ui.render(&initial);
        ui.render_update(&updater.state());
        ui
    }

    fn wire_interactions(
        self: &Rc<Self>,
        refresh_btn: &gtk::Button,
        settings_btn: &gtk::Button,
        choose_files_btn: &gtk::Button,
        choose_folder_btn: &gtk::Button,
        clear_btn: &gtk::Button,
    ) {
        // Close-to-background behavior
        {
            let engine = self.engine.clone();
            let win_ref = self.window.clone();
            self.window.connect_close_request(move |_| {
                if engine.snapshot().settings.close_to_background {
                    win_ref.set_visible(false);
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            });
        }

        // Refresh discovery
        {
            let ui = self.clone();
            refresh_btn.connect_clicked(move |_| {
                ui.engine.probe_now();
                ui.show_toast("scanning local wi-fi…");
            });
        }

        // Settings dialog
        {
            let ui = self.clone();
            settings_btn.connect_clicked(move |_| {
                ui.open_settings();
            });
        }

        // Header update pill button
        {
            let ui = self.clone();
            self.update_pill_btn.connect_clicked(move |_| {
                let st = ui.updater.state();
                if st.phase == UpdatePhase::ReadyToInstall {
                    ui.confirm_and_install_update();
                } else {
                    ui.updater.reopen_banner();
                }
            });
        }

        // Footer open destination folder
        {
            let engine = self.engine.clone();
            self.footer_dest_btn.connect_clicked(move |_| {
                let dir = engine.snapshot().destination_dir;
                autostart::open_folder(&dir);
            });
        }

        // Clear finished transfers
        {
            let engine = self.engine.clone();
            clear_btn.connect_clicked(move |_| {
                engine.clear_finished_transfers();
            });
        }

        // Pick files button
        {
            let ui = self.clone();
            choose_files_btn.connect_clicked(move |_| {
                ui.open_file_picker();
            });
        }

        // Pick folder button
        {
            let ui = self.clone();
            choose_folder_btn.connect_clicked(move |_| {
                ui.open_folder_picker();
            });
        }

        // Clicking anywhere on drop zone opens file picker
        {
            let ui = self.clone();
            let click = gtk::GestureClick::new();
            click.connect_released(move |gesture, _, _, _| {
                if gesture.current_button() == 1 {
                    ui.open_file_picker();
                }
            });
            self.drop_frame.add_controller(click);
        }

        // Native Drag-and-Drop of files, multiple files, and entire folders!
        let drop_target = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        {
            let ui = self.clone();
            drop_target.connect_enter(move |_, _, _| {
                *ui.is_dragging.borrow_mut() = true;
                ui.drop_frame.add_css_class("drag-active");
                ui.update_drop_copy(&ui.engine.snapshot());
                gdk::DragAction::COPY
            });
        }
        {
            let ui = self.clone();
            drop_target.connect_leave(move |_| {
                *ui.is_dragging.borrow_mut() = false;
                ui.drop_frame.remove_css_class("drag-active");
                ui.update_drop_copy(&ui.engine.snapshot());
            });
        }
        {
            let ui = self.clone();
            drop_target.connect_drop(move |_, value, _, _| {
                *ui.is_dragging.borrow_mut() = false;
                ui.drop_frame.remove_css_class("drag-active");
                let Ok(file_list) = value.get::<gdk::FileList>() else {
                    ui.update_drop_copy(&ui.engine.snapshot());
                    return false;
                };
                let paths: Vec<String> = file_list
                    .files()
                    .into_iter()
                    .filter_map(|f| f.path())
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect();
                ui.update_drop_copy(&ui.engine.snapshot());
                if paths.is_empty() {
                    return false;
                }
                ui.initiate_send(paths);
                true
            });
        }
        self.drop_frame.add_controller(drop_target);
    }

    pub fn handle_event(self: &Rc<Self>, event: EngineEvent) {
        let snap = self.engine.snapshot();
        match &event {
            EngineEvent::TrustRequested { prompt } => {
                if snap.settings.notify_transfers {
                    let _ = notify_rust::Notification::new()
                        .summary(&format!("{} wants to connect", prompt.name))
                        .body(&format!("verification code: {}", prompt.code))
                        .appname("wet")
                        .show();
                }
                // Bring window up or mark urgent so user sees the one-time trust prompt
                self.window.present();
            }
            EngineEvent::TransferFinished { transfer } => {
                if snap.settings.notify_transfers {
                    if transfer.status == "done" && transfer.direction == "receive" {
                        let summary = format!(
                            "received {} from {}",
                            plural_files(transfer.files_done),
                            transfer.peer_name
                        );
                        let body = format!(
                            "{} saved to {}",
                            format_bytes(transfer.total_bytes),
                            short_path(&transfer.destination_dir)
                        );
                        let _ = notify_rust::Notification::new()
                            .summary(&summary)
                            .body(&body)
                            .appname("wet")
                            .show();
                    } else if transfer.status == "error" {
                        self.show_toast(&format!("transfer failed: {}", transfer.error));
                    }
                }
            }
            _ => {}
        }
        self.render(&snap);
    }

    fn resolve_target_device(&self, snap: &EngineSnapshot) -> Option<DeviceView> {
        let selected = self.selected_device_id.borrow().clone();
        if let Some(id) = selected {
            if let Some(d) = snap.devices.iter().find(|d| d.id == id && d.online) {
                return Some(d.clone());
            }
        }
        if let Some(pref_id) = &snap.preferred_device_id {
            if let Some(d) = snap.devices.iter().find(|d| &d.id == pref_id && d.online) {
                return Some(d.clone());
            }
        }
        let online: Vec<&DeviceView> = snap.devices.iter().filter(|d| d.online).collect();
        if let Some(trusted) = online.iter().find(|d| d.trusted) {
            return Some((*trusted).clone());
        }
        online.first().cloned().cloned()
    }

    fn initiate_send(&self, paths: Vec<String>) {
        let snap = self.engine.snapshot();
        let Some(target) = self.resolve_target_device(&snap) else {
            self.show_toast("no device online on wi-fi yet");
            self.engine.probe_now();
            return;
        };
        match self.engine.send_paths(&target.id, paths) {
            Ok(_) => {
                if target.trusted {
                    self.show_toast(&format!("sending to {}…", target.name));
                } else {
                    self.show_toast(&format!("approve on {} to start transfer", target.name));
                }
            }
            Err(e) => {
                self.show_toast(&format!("could not send: {e}"));
            }
        }
    }

    fn open_file_picker(self: &Rc<Self>) {
        let dialog = gtk::FileDialog::builder()
            .title("send files")
            .modal(true)
            .build();
        let ui = self.clone();
        dialog.open_multiple(Some(&self.window), gio::Cancellable::NONE, move |res| {
            if let Ok(list) = res {
                let mut paths = Vec::new();
                for i in 0..list.n_items() {
                    if let Some(obj) = list.item(i) {
                        if let Ok(file) = obj.downcast::<gio::File>() {
                            if let Some(p) = file.path() {
                                paths.push(p.to_string_lossy().into_owned());
                            }
                        }
                    }
                }
                if !paths.is_empty() {
                    ui.initiate_send(paths);
                }
            }
        });
    }

    fn open_folder_picker(self: &Rc<Self>) {
        let dialog = gtk::FileDialog::builder()
            .title("send folder")
            .modal(true)
            .build();
        let ui = self.clone();
        dialog.select_folder(Some(&self.window), gio::Cancellable::NONE, move |res| {
            if let Ok(file) = res {
                if let Some(p) = file.path() {
                    ui.initiate_send(vec![p.to_string_lossy().into_owned()]);
                }
            }
        });
    }

    fn show_toast(&self, msg: &str) {
        let toast = adw::Toast::new(msg);
        toast.set_timeout(3);
        self.toast_overlay.add_toast(toast);
    }

    pub fn show_post_update_notice_if_any(self: &Rc<Self>) {
        if self.updater.take_just_updated_from().is_some() {
            let ver = self.updater.state().current_version;
            self.show_toast(&format!("updated wet to v{ver}"));
        } else if let Some(failed_ver) = self.updater.state().not_applied_version {
            self.show_toast(&format!(
                "update v{failed_ver} did not apply · check updates to retry"
            ));
        }
    }

    pub fn reopen_update_banner(self: &Rc<Self>) {
        self.updater.reopen_banner();
    }

    pub fn trigger_manual_update_check(self: &Rc<Self>) {
        let ui = self.clone();
        let upd = self.updater.clone();
        let rt = self.rt.clone();
        glib::MainContext::default().spawn_local(async move {
            let res = rt.spawn(async move { upd.check_now(false).await }).await;
            match res {
                Ok(Ok(st)) => match st.phase {
                    UpdatePhase::UpToDate => {
                        ui.show_toast(&format!("wet v{} is up to date", st.current_version));
                    }
                    UpdatePhase::Available => {
                        if let Some(rel) = st.release {
                            ui.show_toast(&format!("wet v{} is available", rel.version));
                        }
                    }
                    UpdatePhase::ReadyToInstall => {
                        if let Some(rel) = st.release {
                            ui.show_toast(&format!("wet v{} is ready to install", rel.version));
                        }
                    }
                    _ => {}
                },
                Ok(Err(err)) => {
                    ui.show_toast(&format!("update check failed: {err}"));
                }
                Err(_) => {}
            }
        });
    }

    fn start_update_download(self: &Rc<Self>) {
        let upd = self.updater.clone();
        let rt = self.rt.clone();
        rt.spawn(async move {
            let _ = upd.download_update().await;
        });
    }

    fn confirm_and_install_update(self: &Rc<Self>) {
        let st = self.updater.state();
        let version = st
            .release
            .as_ref()
            .map(|r| r.version.clone())
            .unwrap_or_default();
        let active = self.engine.snapshot().active_transfers;
        if active > 0 {
            let body = if version.is_empty() {
                "active transfers will be interrupted. continue installing the update and restarting wet?"
                    .to_string()
            } else {
                format!(
                    "install wet v{version} and restart? {active} active transfer(s) will be interrupted."
                )
            };
            let alert = adw::AlertDialog::builder()
                .heading("install update and restart?")
                .body(&body)
                .build();
            alert.add_response("cancel", "later");
            alert.add_response("install", "install & restart");
            alert.set_response_appearance("install", adw::ResponseAppearance::Suggested);
            alert.set_default_response(Some("install"));
            alert.set_close_response("cancel");
            let ui = self.clone();
            alert.connect_response(None, move |_, resp| {
                if resp == "install" {
                    ui.perform_install_and_restart();
                }
            });
            alert.present(Some(&self.window));
        } else {
            self.perform_install_and_restart();
        }
    }

    fn perform_install_and_restart(self: &Rc<Self>) {
        match self.updater.install_staged(None) {
            Ok(exe_path) => {
                (self.on_restart)(exe_path);
            }
            Err(err) => {
                self.show_toast(&format!("could not install update: {err}"));
            }
        }
    }

    pub fn handle_update_state(self: &Rc<Self>, st: &UpdateState) {
        // Send a single desktop notification when a background check discovers a new version
        // while the window is hidden.
        if matches!(st.phase, UpdatePhase::Available | UpdatePhase::ReadyToInstall) {
            if let Some(rel) = &st.release {
                let should_notify = self.notified_update_version.borrow().as_deref()
                    != Some(rel.version.as_str());
                if should_notify {
                    *self.notified_update_version.borrow_mut() = Some(rel.version.clone());
                    if !self.window.is_visible() && self.engine.snapshot().settings.notify_transfers {
                        let body = if st.phase == UpdatePhase::ReadyToInstall {
                            format!("wet v{} is ready to install", rel.version)
                        } else {
                            format!("wet v{} is available · open wet to update", rel.version)
                        };
                        let _ = notify_rust::Notification::new()
                            .summary("wet update available")
                            .body(&body)
                            .appname("wet")
                            .show();
                    }
                }
            }
        }
        self.render_update(st);
    }

    fn render_update(self: &Rc<Self>, st: &UpdateState) {
        // 1. Header update pill
        if st.should_show_header_badge() {
            let label = match st.phase {
                UpdatePhase::Available => st
                    .release
                    .as_ref()
                    .map(|r| format!("update v{}", r.version))
                    .unwrap_or_else(|| "update".into()),
                UpdatePhase::Downloading => format!("updating {}%", st.download_percent()),
                UpdatePhase::ReadyToInstall => "restart to update".into(),
                UpdatePhase::Installing => "installing…".into(),
                UpdatePhase::Error => "retry update".into(),
                _ => "update".into(),
            };
            self.update_pill_btn.set_label(&label);
            self.update_pill_btn
                .set_sensitive(st.phase != UpdatePhase::Installing);
            self.update_pill_btn.set_visible(true);
        } else {
            self.update_pill_btn.set_visible(false);
        }

        // 2. Inline update card
        clear_box(&self.update_box);
        if st.should_show_banner() {
            self.update_box.append(&self.build_update_card(st));
            self.update_box.set_visible(true);
        } else {
            self.update_box.set_visible(false);
        }

        // 3. Live Settings dialog updates row (if Settings is currently open)
        let mut stale = false;
        if let Some(refs) = self.settings_update_refs.borrow().as_ref() {
            match (refs.row.upgrade(), refs.btn.upgrade()) {
                (Some(row), Some(btn)) => {
                    sync_settings_update_row(&row, &btn, st);
                }
                _ => {
                    stale = true;
                }
            }
        }
        if stale {
            *self.settings_update_refs.borrow_mut() = None;
        }
    }

    fn build_update_card(self: &Rc<Self>, st: &UpdateState) -> gtk::Box {
        let card = gtk::Box::new(gtk::Orientation::Vertical, 10);
        card.add_css_class("wet-update-card");

        let rel = st.release.as_ref();
        let title_text = match st.phase {
            UpdatePhase::Downloading => "downloading update",
            UpdatePhase::ReadyToInstall => "ready to install",
            UpdatePhase::Installing => "installing update…",
            UpdatePhase::Error => "update failed",
            _ => "update available",
        };

        let header_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let title_lbl = gtk::Label::new(Some(title_text));
        title_lbl.add_css_class("wet-update-title");
        title_lbl.set_halign(gtk::Align::Start);
        title_lbl.set_hexpand(true);
        header_row.append(&title_lbl);

        if let Some(r) = rel {
            let size_part = if r.size_bytes > 0 {
                format!(" · {}", format_bytes(r.size_bytes))
            } else {
                String::new()
            };
            let ver_text = format!("v{} → v{}{}", st.current_version, r.version, size_part);
            let ver_lbl = gtk::Label::new(Some(&ver_text));
            ver_lbl.add_css_class("wet-muted");
            ver_lbl.add_css_class("wet-mono");
            header_row.append(&ver_lbl);
        }
        card.append(&header_row);

        if let Some(notes) = rel.and_then(|r| r.release_notes.as_deref()) {
            let notes_lbl = gtk::Label::new(Some(notes));
            notes_lbl.add_css_class("wet-update-notes");
            notes_lbl.set_wrap(true);
            notes_lbl.set_xalign(0.0);
            notes_lbl.set_halign(gtk::Align::Start);
            card.append(&notes_lbl);
        }

        if st.phase == UpdatePhase::Downloading {
            let pb = gtk::ProgressBar::new();
            pb.add_css_class("wet-progress");
            pb.set_fraction(st.download_fraction());
            card.append(&pb);

            let prog_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let left = gtk::Label::new(Some(&format!("downloading… {}%", st.download_percent())));
            left.add_css_class("wet-muted");
            left.set_halign(gtk::Align::Start);
            left.set_hexpand(true);
            let right_text = if st.total_bytes > 0 {
                format!(
                    "{} / {}",
                    format_bytes(st.bytes_downloaded),
                    format_bytes(st.total_bytes)
                )
            } else {
                format_bytes(st.bytes_downloaded)
            };
            let right = gtk::Label::new(Some(&right_text));
            right.add_css_class("wet-muted");
            right.add_css_class("wet-mono");
            prog_row.append(&left);
            prog_row.append(&right);
            card.append(&prog_row);
        } else if st.phase == UpdatePhase::ReadyToInstall {
            let v = rel.map(|r| r.version.as_str()).unwrap_or("");
            let ready_lbl = gtk::Label::new(Some(&format!(
                "wet v{v} is verified and ready. restart to finish updating."
            )));
            ready_lbl.add_css_class("wet-status-ok");
            ready_lbl.set_wrap(true);
            ready_lbl.set_xalign(0.0);
            ready_lbl.set_halign(gtk::Align::Start);
            card.append(&ready_lbl);
        } else if let Some(err) = &st.error {
            let err_lbl = gtk::Label::new(Some(err));
            err_lbl.add_css_class("wet-status-err");
            err_lbl.set_wrap(true);
            err_lbl.set_xalign(0.0);
            err_lbl.set_halign(gtk::Align::Start);
            card.append(&err_lbl);
        }

        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        actions.set_halign(gtk::Align::End);

        if let Some(url) = rel
            .and_then(|r| r.release_url.clone())
            .or_else(|| Some(DEFAULT_RELEASE_HISTORY_URL.to_string()))
        {
            let notes_btn = gtk::Button::with_label("release notes");
            notes_btn.add_css_class("flat");
            notes_btn.add_css_class("wet-muted");
            notes_btn.set_hexpand(true);
            notes_btn.set_halign(gtk::Align::Start);
            notes_btn.connect_clicked(move |_| {
                autostart::open_url(&url);
            });
            actions.append(&notes_btn);
        }

        match st.phase {
            UpdatePhase::Available => {
                let later = gtk::Button::with_label("later");
                later.add_css_class("wet-secondary");
                let upd = self.updater.clone();
                later.connect_clicked(move |_| upd.dismiss_banner());

                let dl = gtk::Button::with_label("download update");
                dl.add_css_class("wet-primary");
                let ui = self.clone();
                dl.connect_clicked(move |_| ui.start_update_download());

                actions.append(&later);
                actions.append(&dl);
            }
            UpdatePhase::Downloading => {
                let cancel = gtk::Button::with_label("cancel");
                cancel.add_css_class("wet-secondary");
                let upd = self.updater.clone();
                cancel.connect_clicked(move |_| upd.cancel_download());

                actions.append(&cancel);
            }
            UpdatePhase::ReadyToInstall => {
                let later = gtk::Button::with_label("later");
                later.add_css_class("wet-secondary");
                let upd = self.updater.clone();
                later.connect_clicked(move |_| upd.dismiss_banner());

                let install = gtk::Button::with_label("install & restart");
                install.add_css_class("wet-primary");
                let ui = self.clone();
                install.connect_clicked(move |_| ui.confirm_and_install_update());

                actions.append(&later);
                actions.append(&install);
            }
            UpdatePhase::Installing => {
                let busy = gtk::Button::with_label("restarting…");
                busy.add_css_class("wet-primary");
                busy.set_sensitive(false);
                actions.append(&busy);
            }
            UpdatePhase::Error => {
                let dismiss = gtk::Button::with_label("dismiss");
                dismiss.add_css_class("wet-secondary");
                let upd = self.updater.clone();
                dismiss.connect_clicked(move |_| upd.dismiss_banner());

                let retry_label = if st.error_context == Some(UpdateErrorContext::Install)
                    && st.staged_bundle_dir.is_some()
                {
                    "retry install"
                } else {
                    "try again"
                };
                let retry = gtk::Button::with_label(retry_label);
                retry.add_css_class("wet-primary");
                let ui = self.clone();
                let retry_install = st.error_context == Some(UpdateErrorContext::Install)
                    && st.staged_bundle_dir.is_some();
                retry.connect_clicked(move |_| {
                    if retry_install {
                        ui.confirm_and_install_update();
                    } else {
                        ui.start_update_download();
                    }
                });

                actions.append(&dismiss);
                actions.append(&retry);
            }
            _ => {}
        }

        card.append(&actions);
        card
    }

    pub fn render(self: &Rc<Self>, snap: &EngineSnapshot) {
        // Keep selection synced to preferred/online device if nothing explicitly selected
        if self.selected_device_id.borrow().is_none() {
            if let Some(target) = self.resolve_target_device(snap) {
                *self.selected_device_id.borrow_mut() = Some(target.id);
            }
        }

        // Status pill
        let online_count = snap.devices.iter().filter(|d| d.online).count();
        if snap.active_transfers > 0 {
            self.status_pill.set_text(&format!("{} active", snap.active_transfers));
        } else if online_count > 0 {
            self.status_pill.set_text(&format!("{online_count} online"));
        } else {
            self.status_pill.set_text(&snap.device_name);
        }

        // Footer destination
        self.footer_dest_btn
            .set_label(&short_path(&snap.destination_dir));

        // Render trust prompts
        clear_box(&self.trust_box);
        self.trust_box.set_visible(!snap.trust_prompts.is_empty());
        for prompt in &snap.trust_prompts {
            self.trust_box.append(&self.build_trust_card(prompt));
        }

        // Render device strip
        clear_box(&self.devices_box);
        if snap.devices.is_empty() {
            let empty = gtk::Label::new(Some(&format!(
                "listening on wi-fi as {} · open wet on your phone to connect",
                snap.device_name
            )));
            empty.add_css_class("wet-muted");
            empty.set_wrap(true);
            empty.set_halign(gtk::Align::Start);
            self.devices_box.append(&empty);
        } else {
            let active_target_id = self.resolve_target_device(snap).map(|d| d.id);
            for dev in &snap.devices {
                let is_selected = active_target_id.as_deref() == Some(dev.id.as_str());
                self.devices_box
                    .append(&self.build_device_chip(dev, is_selected));
            }
        }

        // Update hero drop zone copy
        self.update_drop_copy(snap);

        // Render transfers
        clear_box(&self.transfers_list);
        let visible_transfers: Vec<&TransferView> = snap.transfers.iter().take(6).collect();
        self.transfers_section
            .set_visible(!visible_transfers.is_empty());
        for tx in visible_transfers {
            self.transfers_list.append(&self.build_transfer_row(tx));
        }
    }

    fn update_drop_copy(&self, snap: &EngineSnapshot) {
        let dragging = *self.is_dragging.borrow();
        let target = self.resolve_target_device(snap);
        match (dragging, target) {
            (true, Some(dev)) => {
                self.drop_title
                    .set_text(&format!("release to send to {}", dev.name));
                self.drop_subtitle.set_text("transfer begins immediately");
            }
            (true, None) => {
                self.drop_title.set_text("no connected device yet");
                self.drop_subtitle
                    .set_text("open wet on another device on the same wi-fi");
            }
            (false, Some(dev)) => {
                self.drop_title.set_text("drop files or folders");
                let suffix = if dev.preferred {
                    format!("instant transfer to {} (preferred)", dev.name)
                } else if dev.trusted {
                    format!("sends straight to {}", dev.name)
                } else {
                    format!("connect and send to {}", dev.name)
                };
                self.drop_subtitle.set_text(&suffix);
            }
            (false, None) => {
                self.drop_title.set_text("drop files or folders");
                self.drop_subtitle
                    .set_text("waiting for another wet device on your wi-fi");
            }
        }
    }

    fn build_device_chip(self: &Rc<Self>, dev: &DeviceView, selected: bool) -> gtk::Box {
        let chip = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        chip.add_css_class("wet-device-chip");
        if selected {
            chip.add_css_class("selected");
        }
        if !dev.online {
            chip.add_css_class("offline");
        }

        let dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        dot.set_valign(gtk::Align::Center);
        dot.add_css_class(if dev.online {
            "wet-dot-online"
        } else {
            "wet-dot-offline"
        });
        chip.append(&dot);

        let icon_name = if dev.platform == "android" {
            "phone-symbolic"
        } else {
            "computer-symbolic"
        };
        let icon = gtk::Image::from_icon_name(icon_name);
        icon.set_pixel_size(15);
        chip.append(&icon);

        let name = gtk::Label::new(Some(&dev.name));
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        name.set_max_width_chars(18);
        chip.append(&name);

        if dev.trusted {
            let star_icon = if dev.preferred {
                "starred-symbolic"
            } else {
                "non-starred-symbolic"
            };
            let star_btn = gtk::Button::from_icon_name(star_icon);
            star_btn.add_css_class("flat");
            if dev.preferred {
                star_btn.add_css_class("wet-star-active");
            }
            star_btn.set_tooltip_text(Some(if dev.preferred {
                "preferred device (click to clear)"
            } else {
                "set as preferred device"
            }));
            let engine = self.engine.clone();
            let dev_id = dev.id.clone();
            let was_pref = dev.preferred;
            star_btn.connect_clicked(move |_| {
                let _ = engine.set_preferred_device(if was_pref { None } else { Some(dev_id.clone()) });
            });
            chip.append(&star_btn);
        } else if dev.online {
            let trust_btn = gtk::Button::with_label("trust");
            trust_btn.add_css_class("wet-secondary");
            let engine = self.engine.clone();
            let rt = self.rt.clone();
            let dev_id = dev.id.clone();
            trust_btn.connect_clicked(move |_| {
                let eng = engine.clone();
                let id = dev_id.clone();
                rt.spawn(async move {
                    let _ = eng.request_trust(&id).await;
                });
            });
            chip.append(&trust_btn);
        }

        // Click chip to select target device
        if dev.online {
            let ui = self.clone();
            let dev_id = dev.id.clone();
            let click = gtk::GestureClick::new();
            click.connect_released(move |_, _, _, _| {
                *ui.selected_device_id.borrow_mut() = Some(dev_id.clone());
                ui.render(&ui.engine.snapshot());
            });
            chip.add_controller(click);
        }

        chip
    }

    fn build_trust_card(self: &Rc<Self>, prompt: &TrustPromptView) -> gtk::Box {
        let card = gtk::Box::new(gtk::Orientation::Vertical, 10);
        card.add_css_class("wet-trust-card");

        let title = if prompt.incoming {
            format!("{} wants to connect", prompt.name)
        } else {
            format!("waiting for {} to trust this device", prompt.name)
        };
        let title_lbl = gtk::Label::new(Some(&title));
        title_lbl.set_halign(gtk::Align::Start);
        title_lbl.add_css_class("heading");
        card.append(&title_lbl);

        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let code_lbl = gtk::Label::new(Some(&prompt.code));
        code_lbl.add_css_class("wet-trust-code");
        code_lbl.set_hexpand(true);
        code_lbl.set_halign(gtk::Align::Start);
        row.append(&code_lbl);

        if prompt.incoming {
            let decline = gtk::Button::with_label("decline");
            decline.add_css_class("wet-secondary");
            let eng1 = self.engine.clone();
            let id1 = prompt.request_id.clone();
            decline.connect_clicked(move |_| {
                let _ = eng1.respond_trust(&id1, false);
            });

            let approve = gtk::Button::with_label("trust");
            approve.add_css_class("wet-primary");
            let eng2 = self.engine.clone();
            let id2 = prompt.request_id.clone();
            approve.connect_clicked(move |_| {
                let _ = eng2.respond_trust(&id2, true);
            });

            row.append(&decline);
            row.append(&approve);
        }

        card.append(&row);
        card
    }

    fn build_transfer_row(self: &Rc<Self>, tx: &TransferView) -> gtk::Box {
        let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
        card.add_css_class("wet-card");

        let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let dir_icon = if tx.direction == "send" {
            "go-up-symbolic"
        } else {
            "go-down-symbolic"
        };
        let icon = gtk::Image::from_icon_name(dir_icon);
        icon.set_pixel_size(15);
        top.append(&icon);

        let title_text = match tx.status.as_str() {
            "done" => {
                let verb = if tx.direction == "send" { "sent" } else { "received" };
                let prep = if tx.direction == "send" { "to" } else { "from" };
                format!("{verb} {} {prep} {}", plural_files(tx.total_files.max(tx.files_done)), tx.peer_name)
            }
            "waiting_trust" => format!("waiting for {} to trust…", tx.peer_name),
            "cancelled" => format!("cancelled · {}", tx.peer_name),
            "error" => format!("failed · {}", tx.peer_name),
            _ => {
                let verb = if tx.direction == "send" { "sending to" } else { "receiving from" };
                format!("{verb} {}", tx.peer_name)
            }
        };
        let title_lbl = gtk::Label::new(Some(&title_text));
        title_lbl.set_halign(gtk::Align::Start);
        title_lbl.set_hexpand(true);
        title_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
        top.append(&title_lbl);

        let active = matches!(
            tx.status.as_str(),
            "waiting_trust" | "preparing" | "running" | "verifying"
        );
        if active {
            let cancel_btn = gtk::Button::from_icon_name("process-stop-symbolic");
            cancel_btn.add_css_class("flat");
            cancel_btn.set_tooltip_text(Some("cancel transfer"));
            let eng = self.engine.clone();
            let id = tx.id.clone();
            cancel_btn.connect_clicked(move |_| {
                eng.cancel_transfer(&id);
            });
            top.append(&cancel_btn);
        } else if tx.status == "done" && tx.direction == "receive" && !tx.destination_dir.is_empty() {
            let open_btn = gtk::Button::with_label("open");
            open_btn.add_css_class("wet-secondary");
            let dest = tx.destination_dir.clone();
            open_btn.connect_clicked(move |_| {
                autostart::open_folder(&dest);
            });
            top.append(&open_btn);
        }
        card.append(&top);

        if active {
            let pb = gtk::ProgressBar::new();
            pb.add_css_class("wet-progress");
            let frac = if tx.total_bytes > 0 {
                (tx.bytes_done as f64 / tx.total_bytes as f64).clamp(0.0, 1.0)
            } else {
                0.0
            };
            pb.set_fraction(frac);
            card.append(&pb);

            let meta_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let left = if !tx.current_file.is_empty() {
                format!(
                    "{} ({}/{})",
                    tx.current_file,
                    (tx.files_done + 1).min(tx.total_files.max(1)),
                    tx.total_files.max(1)
                )
            } else {
                tx.status.clone()
            };
            let left_lbl = gtk::Label::new(Some(&left));
            left_lbl.add_css_class("wet-muted");
            left_lbl.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            left_lbl.set_halign(gtk::Align::Start);
            left_lbl.set_hexpand(true);

            let speed = format_speed(tx.speed_bps);
            let eta = format_eta(tx.eta_secs);
            let right_text = match (speed.is_empty(), eta.is_empty()) {
                (false, false) => format!("{speed} · {eta}"),
                (false, true) => speed,
                _ => format!(
                    "{} / {}",
                    format_bytes(tx.bytes_done),
                    format_bytes(tx.total_bytes)
                ),
            };
            let right_lbl = gtk::Label::new(Some(&right_text));
            right_lbl.add_css_class("wet-muted");
            right_lbl.add_css_class("wet-mono");

            meta_row.append(&left_lbl);
            meta_row.append(&right_lbl);
            card.append(&meta_row);
        } else {
            let detail = match tx.status.as_str() {
                "done" => format_transfer_stats(tx),
                "error" => tx.error.clone(),
                _ => "cancelled".into(),
            };
            let detail_lbl = gtk::Label::new(Some(&detail));
            detail_lbl.set_halign(gtk::Align::Start);
            detail_lbl.set_wrap(true);
            detail_lbl.set_xalign(0.0);
            if tx.status == "error" {
                detail_lbl.add_css_class("wet-status-err");
            } else if tx.status == "done" {
                detail_lbl.add_css_class("wet-status-ok");
                detail_lbl.add_css_class("wet-mono");
            } else {
                detail_lbl.add_css_class("wet-muted");
            }
            card.append(&detail_lbl);
        }

        card
    }

    fn open_settings(self: &Rc<Self>) {
        let snap = self.engine.snapshot();
        let dialog = adw::PreferencesDialog::builder()
            .title("settings")
            .build();
        let page = adw::PreferencesPage::new();

        // General group
        let general = adw::PreferencesGroup::builder().title("general").build();

        let name_row = adw::EntryRow::builder()
            .title("device name")
            .text(&snap.device_name)
            .show_apply_button(true)
            .build();
        {
            let engine = self.engine.clone();
            name_row.connect_apply(move |row| {
                let _ = engine.update_settings(SettingsPatch {
                    device_name: Some(row.text().to_string()),
                    ..Default::default()
                });
            });
        }
        general.add(&name_row);

        let dest_row = adw::ActionRow::builder()
            .title("incoming folder")
            .subtitle(&short_path(&snap.destination_dir))
            .build();
        let dest_btn = gtk::Button::with_label("change");
        dest_btn.set_valign(gtk::Align::Center);
        {
            let win = self.window.clone();
            let engine = self.engine.clone();
            let row_weak = dest_row.downgrade();
            dest_btn.connect_clicked(move |_| {
                let fd = gtk::FileDialog::builder()
                    .title("choose incoming folder")
                    .modal(true)
                    .build();
                let eng = engine.clone();
                let rw = row_weak.clone();
                fd.select_folder(Some(&win), gio::Cancellable::NONE, move |res| {
                    if let Ok(file) = res {
                        if let Some(p) = file.path() {
                            let s = p.to_string_lossy().into_owned();
                            let _ = eng.update_settings(SettingsPatch {
                                destination_dir: Some(s.clone()),
                                ..Default::default()
                            });
                            if let Some(r) = rw.upgrade() {
                                r.set_subtitle(&short_path(&s));
                            }
                        }
                    }
                });
            });
        }
        dest_row.add_suffix(&dest_btn);
        general.add(&dest_row);

        let theme_model = gtk::StringList::new(&["system", "light", "dark"]);
        let theme_row = adw::ComboRow::builder()
            .title("appearance")
            .model(&theme_model)
            .selected(match snap.settings.theme.as_str() {
                "light" => 1,
                "dark" => 2,
                _ => 0,
            })
            .build();
        {
            let engine = self.engine.clone();
            theme_row.connect_selected_notify(move |row| {
                let choice = match row.selected() {
                    1 => "light",
                    2 => "dark",
                    _ => "system",
                };
                apply_theme_preference(&adw::StyleManager::default(), choice);
                let _ = engine.update_settings(SettingsPatch {
                    theme: Some(choice.into()),
                    ..Default::default()
                });
            });
        }
        general.add(&theme_row);
        page.add(&general);

        // Background group
        let bg_group = adw::PreferencesGroup::builder().title("background").build();

        let bg_row = adw::SwitchRow::builder()
            .title("keep running in background")
            .subtitle("remain discoverable and receive files when the window is closed")
            .active(snap.settings.close_to_background)
            .build();
        {
            let engine = self.engine.clone();
            bg_row.connect_active_notify(move |row| {
                let _ = engine.update_settings(SettingsPatch {
                    close_to_background: Some(row.is_active()),
                    ..Default::default()
                });
            });
        }
        bg_group.add(&bg_row);

        let login_row = adw::SwitchRow::builder()
            .title("start wet at login")
            .subtitle("launch quietly in the background when you sign in")
            .active(snap.settings.launch_at_login)
            .build();
        {
            let engine = self.engine.clone();
            login_row.connect_active_notify(move |row| {
                let enabled = row.is_active();
                autostart::set_launch_at_login(enabled);
                let _ = engine.update_settings(SettingsPatch {
                    launch_at_login: Some(enabled),
                    ..Default::default()
                });
            });
        }
        bg_group.add(&login_row);

        let notify_row = adw::SwitchRow::builder()
            .title("transfer notifications")
            .active(snap.settings.notify_transfers)
            .build();
        {
            let engine = self.engine.clone();
            notify_row.connect_active_notify(move |row| {
                let _ = engine.update_settings(SettingsPatch {
                    notify_transfers: Some(row.is_active()),
                    ..Default::default()
                });
            });
        }
        bg_group.add(&notify_row);
        page.add(&bg_group);

        // Updates group
        let upd_state = self.updater.state();
        let updates_group = adw::PreferencesGroup::builder().title("updates").build();

        let update_row = adw::ActionRow::builder()
            .title(&format!("wet v{}", upd_state.current_version))
            .build();
        let update_action_btn = gtk::Button::with_label("check now");
        update_action_btn.set_valign(gtk::Align::Center);
        sync_settings_update_row(&update_row, &update_action_btn, &upd_state);
        {
            let ui = self.clone();
            let dlg_weak = dialog.downgrade();
            update_action_btn.connect_clicked(move |_| {
                let st = ui.updater.state();
                match st.phase {
                    UpdatePhase::Available => ui.start_update_download(),
                    UpdatePhase::ReadyToInstall => {
                        if let Some(d) = dlg_weak.upgrade() {
                            d.close();
                        }
                        ui.confirm_and_install_update();
                    }
                    UpdatePhase::Downloading => ui.updater.cancel_download(),
                    UpdatePhase::Error
                        if st.error_context == Some(UpdateErrorContext::Install)
                            && st.staged_bundle_dir.is_some() =>
                    {
                        if let Some(d) = dlg_weak.upgrade() {
                            d.close();
                        }
                        ui.confirm_and_install_update();
                    }
                    UpdatePhase::Error
                        if st.error_context == Some(UpdateErrorContext::Download)
                            && st.release.is_some() =>
                    {
                        ui.start_update_download();
                    }
                    _ => ui.trigger_manual_update_check(),
                }
            });
        }
        update_row.add_suffix(&update_action_btn);
        updates_group.add(&update_row);

        *self.settings_update_refs.borrow_mut() = Some(SettingsUpdateRefs {
            row: update_row.downgrade(),
            btn: update_action_btn.downgrade(),
        });

        let auto_update_row = adw::SwitchRow::builder()
            .title("check for updates automatically")
            .subtitle("quietly check wet.ntsn.run on startup and in the background")
            .active(snap.settings.auto_check_updates)
            .build();
        {
            let engine = self.engine.clone();
            auto_update_row.connect_active_notify(move |row| {
                let _ = engine.update_settings(SettingsPatch {
                    auto_check_updates: Some(row.is_active()),
                    ..Default::default()
                });
            });
        }
        updates_group.add(&auto_update_row);

        let notes_row = adw::ActionRow::builder()
            .title("release notes")
            .subtitle("view changelog on github")
            .activatable(true)
            .build();
        let open_notes_btn = gtk::Button::from_icon_name("adw-external-link-symbolic");
        open_notes_btn.add_css_class("flat");
        open_notes_btn.set_valign(gtk::Align::Center);
        let release_url = upd_state
            .release
            .as_ref()
            .and_then(|r| r.release_url.clone())
            .unwrap_or_else(|| DEFAULT_RELEASE_HISTORY_URL.to_string());
        {
            let url = release_url.clone();
            open_notes_btn.connect_clicked(move |_| autostart::open_url(&url));
        }
        {
            let url = release_url;
            notes_row.connect_activated(move |_| autostart::open_url(&url));
        }
        notes_row.add_suffix(&open_notes_btn);
        updates_group.add(&notes_row);
        page.add(&updates_group);

        // Trusted devices group
        let trusted: Vec<DeviceView> = snap.devices.into_iter().filter(|d| d.trusted).collect();
        if !trusted.is_empty() {
            let peers_group = adw::PreferencesGroup::builder()
                .title("trusted devices")
                .build();
            for dev in trusted {
                let row = adw::ActionRow::builder()
                    .title(&dev.name)
                    .subtitle(if dev.preferred {
                        "preferred · automatic transfers enabled"
                    } else {
                        "automatic transfers enabled"
                    })
                    .build();
                let forget = gtk::Button::with_label("forget");
                forget.add_css_class("destructive-action");
                forget.set_valign(gtk::Align::Center);
                let eng = self.engine.clone();
                let id = dev.id.clone();
                let dlg_weak = dialog.downgrade();
                forget.connect_clicked(move |_| {
                    let _ = eng.forget_device(&id);
                    if let Some(d) = dlg_weak.upgrade() {
                        d.close();
                    }
                });
                row.add_suffix(&forget);
                peers_group.add(&row);
            }
            page.add(&peers_group);
        }

        dialog.add(&page);
        dialog.present(Some(&self.window));
    }
}

fn sync_settings_update_row(row: &adw::ActionRow, btn: &gtk::Button, st: &UpdateState) {
    let subtitle = match st.phase {
        UpdatePhase::Checking => "checking for updates…".into(),
        UpdatePhase::UpToDate => "up to date".into(),
        UpdatePhase::Available => {
            if let Some(rel) = &st.release {
                format!("v{} available · {}", rel.version, format_bytes(rel.size_bytes))
            } else {
                "update available".into()
            }
        }
        UpdatePhase::Downloading => format!(
            "downloading… {}% ({} / {})",
            st.download_percent(),
            format_bytes(st.bytes_downloaded),
            format_bytes(st.total_bytes)
        ),
        UpdatePhase::ReadyToInstall => {
            if let Some(rel) = &st.release {
                format!("v{} verified and ready to install", rel.version)
            } else {
                "verified and ready to install".into()
            }
        }
        UpdatePhase::Installing => "installing update and restarting…".into(),
        UpdatePhase::Error => st
            .error
            .clone()
            .unwrap_or_else(|| "could not check for updates".into()),
        UpdatePhase::Idle => {
            if let Some(v) = &st.not_applied_version {
                format!("update v{v} did not apply")
            } else {
                "check wet.ntsn.run for new releases".into()
            }
        }
    };
    row.set_subtitle(&subtitle);

    let (label, sensitive) = match st.phase {
        UpdatePhase::Checking => ("checking…", false),
        UpdatePhase::Available => ("download", true),
        UpdatePhase::Downloading => ("cancel", true),
        UpdatePhase::ReadyToInstall => ("install & restart", true),
        UpdatePhase::Installing => ("restarting…", false),
        UpdatePhase::Error => ("retry", true),
        _ => ("check now", true),
    };
    btn.set_label(label);
    btn.set_sensitive(sensitive);
}

fn clear_box(b: &gtk::Box) {
    while let Some(child) = b.first_child() {
        b.remove(&child);
    }
}

fn plural_files(n: u64) -> String {
    if n == 1 {
        "1 file".into()
    } else {
        format!("{n} files")
    }
}

fn apply_theme_preference(sm: &adw::StyleManager, pref: &str) {
    match pref {
        "light" => sm.set_color_scheme(adw::ColorScheme::ForceLight),
        "dark" => sm.set_color_scheme(adw::ColorScheme::ForceDark),
        _ => sm.set_color_scheme(adw::ColorScheme::Default),
    }
}

fn sync_window_theme_class(window: &adw::ApplicationWindow, dark: bool) {
    if dark {
        window.remove_css_class("wet-light");
        window.add_css_class("wet-dark");
    } else {
        window.remove_css_class("wet-dark");
        window.add_css_class("wet-light");
    }
}
