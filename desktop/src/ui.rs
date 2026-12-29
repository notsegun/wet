use adw::prelude::*;
use gtk4 as gtk;
use gtk4::{gdk, gio, glib};
use libadwaita as adw;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use wet_core::{DeviceView, Engine, EngineEvent, EngineSnapshot, SettingsPatch, TransferView, TrustPromptView};

use crate::autostart;
use crate::format::{format_bytes, format_eta, format_speed, short_path};

pub struct WetWindow {
    pub window: adw::ApplicationWindow,
    engine: Arc<Engine>,
    rt: tokio::runtime::Handle,
    selected_device_id: Rc<RefCell<Option<String>>>,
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
}

impl WetWindow {
    pub fn new(
        app: &adw::Application,
        engine: Arc<Engine>,
        rt: tokio::runtime::Handle,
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
            rt,
            selected_device_id: Rc::new(RefCell::new(initial.preferred_device_id.clone())),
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
        });

        ui.wire_interactions(
            &refresh_btn,
            &settings_btn,
            &choose_files_btn,
            &choose_folder_btn,
            &clear_btn,
        );
        ui.render(&initial);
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
                "done" => {
                    if tx.skipped_files > 0 {
                        format!(
                            "{} · {} unchanged skipped",
                            format_bytes(tx.total_bytes),
                            tx.skipped_files
                        )
                    } else {
                        format_bytes(tx.total_bytes)
                    }
                }
                "error" => tx.error.clone(),
                _ => "cancelled".into(),
            };
            let detail_lbl = gtk::Label::new(Some(&detail));
            detail_lbl.set_halign(gtk::Align::Start);
            detail_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
            if tx.status == "error" {
                detail_lbl.add_css_class("wet-status-err");
            } else if tx.status == "done" {
                detail_lbl.add_css_class("wet-status-ok");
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
