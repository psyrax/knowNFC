//! The Pulso window: read a card, browse saved backups, inspect what was captured.

use gtk::{gdk, gio, glib, pango, prelude::*};
use gtk4 as gtk;
use know_nfc::{
    backup::{self, BackupEntry},
    device, emv,
    model::Capture,
    movilidad,
    ndef::{decode_capture_ndef, DisplayContent},
    view, xixei,
};
use std::{cell::RefCell, fmt::Write as _, path::{Path, PathBuf}, rc::Rc};

struct State {
    ports: Vec<String>,
    folder: PathBuf,
    entries: Vec<BackupEntry>,
    busy: bool,
    /// Data blocks of the capture on screen that can be copied to another card.
    writable: Vec<(u8, [u8; 16])>,
}

struct Ui {
    window: gtk::ApplicationWindow,
    read_action: gio::SimpleAction,
    write_action: gio::SimpleAction,
    reader: gtk::Label,
    ports: gtk::DropDown,
    backups: gtk::ListBox,
    folder: gtk::Label,
    plate: gtk::Box,
    details: gtk::Grid,
    notices: gtk::Box,
    content: gtk::Box,
    memory: gtk::Box,
    status: gtk::Label,
    state: RefCell<State>,
}

/// What the card plate shows when there is no capture on screen.
enum Plate<'a> {
    Invite,
    Reading,
    Message(&'a str, &'a str),
}

struct ReadOutcome {
    capture: Capture,
    saved: Option<Result<PathBuf, String>>,
    interruption: Option<String>,
}

pub fn run(initial: Option<PathBuf>) -> i32 {
    // Each launch owns its window, so opening a backup works while another is on screen.
    let app = gtk::Application::builder().application_id("org.knownfc.Pulso")
        .flags(gio::ApplicationFlags::NON_UNIQUE).build();
    app.connect_activate(move |app| {
        if let Some(window) = app.active_window() {
            window.present();
            return;
        }
        let ui = Ui::build(app);
        if let Some(path) = &initial {
            ui.open_backup(path.clone());
        }
        ui.window.present();
    });
    app.run_with_args::<&str>(&[]).into()
}

fn label(text: &str, classes: &[&str]) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.set_css_classes(classes);
    label
}

/// A one-line label for values worth copying.
fn value_label(text: &str, classes: &[&str]) -> gtk::Label {
    let label = label(text, classes);
    label.set_selectable(true);
    label
}

/// A selectable label that wraps. The width floor keeps GTK from reserving
/// the height the text would need if squeezed to one word per line.
fn wrapping_label(text: &str, classes: &[&str]) -> gtk::Label {
    let label = value_label(text, classes);
    label.set_wrap(true);
    label.set_width_chars(28);
    label
}

fn clear(container: &gtk::Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

fn section(title: &str, aside: &str, body: &gtk::Box) -> gtk::Box {
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    head.add_css_class("section-head");
    let title = label(title, &["section-title"]);
    title.set_hexpand(true);
    head.append(&title);
    if !aside.is_empty() {
        head.append(&label(aside, &["muted", "small"]));
    }
    let section = gtk::Box::new(gtk::Orientation::Vertical, 12);
    section.append(&head);
    section.append(body);
    section
}

/// Local date and time in Spanish, whatever the session locale.
fn date(seconds: u64) -> String {
    const MONTHS: [&str; 12] = ["ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sep", "oct", "nov", "dic"];
    let Some(date) = i64::try_from(seconds).ok().and_then(|seconds| glib::DateTime::from_unix_local(seconds).ok()) else {
        return seconds.to_string();
    };
    let month = MONTHS[(date.month().clamp(1, 12) - 1) as usize];
    format!("{} {month} {}, {:02}:{:02}", date.day_of_month(), date.year(), date.hour(), date.minute())
}

/// A path as the user would type it, with the home directory shortened.
fn short_path(path: &Path) -> String {
    match glib::home_dir().to_str().and_then(|home| path.to_str()?.strip_prefix(home)) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("~{rest}"),
        _ => path.to_string_lossy().into_owned(),
    }
}

fn read_and_save(port: &Path, folder: &Path) -> Result<ReadOutcome, String> {
    let reading = device::read_card(port).map_err(|error| error.to_string())?;
    let saved = (!view::is_empty(&reading.capture))
        .then(|| backup::save_capture(&reading.capture, folder).map_err(|error| error.to_string()));
    Ok(ReadOutcome { capture: reading.capture, saved, interruption: reading.interruption })
}

impl Ui {
    fn build(app: &gtk::Application) -> Rc<Self> {
        let provider = gtk::CssProvider::new();
        provider.load_from_string(include_str!("pulso.css"));
        if let Some(display) = gdk::Display::default() {
            gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        }

        let window = gtk::ApplicationWindow::builder()
            .application(app).title("knowNFC · Pulso").default_width(1180).default_height(780).build();

        // Top bar: brand, reader state, port choice, the one primary action.
        let top = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        top.add_css_class("topbar");
        let brand = label("", &["brand"]);
        brand.set_markup("◈ KNOW<span foreground='#f6e900'>NFC</span>");
        brand.set_hexpand(true);
        let reader = label("", &["reader"]);
        let ports = gtk::DropDown::from_strings(&[]);
        ports.set_tooltip_text(Some("Lector que se usa para leer"));
        let read = gtk::Button::with_label("Leer y respaldar");
        read.add_css_class("primary");
        read.set_action_name(Some("win.read"));
        read.set_tooltip_text(Some("Ctrl+R"));
        top.append(&brand);
        top.append(&reader);
        top.append(&ports);
        top.append(&read);

        // Sidebar: saved backups and where they live.
        let backups = gtk::ListBox::new();
        backups.set_selection_mode(gtk::SelectionMode::Single);
        backups.set_activate_on_single_click(true);
        let none = label("Aún no hay respaldos en esta carpeta. Lee una tarjeta para crear el primero.", &["muted", "small", "placeholder"]);
        none.set_wrap(true);
        backups.set_placeholder(Some(&none));
        let folder = label("", &["muted", "small"]);
        folder.set_ellipsize(pango::EllipsizeMode::Start);
        let choose = gtk::Button::with_label("Cambiar carpeta…");
        choose.set_action_name(Some("win.folder"));
        let open = gtk::Button::with_label("Abrir archivo…");
        open.set_action_name(Some("win.open"));
        open.set_tooltip_text(Some("Ctrl+O"));
        let foot = gtk::Box::new(gtk::Orientation::Vertical, 8);
        foot.add_css_class("sidebar-foot");
        foot.append(&folder);
        foot.append(&choose);
        foot.append(&open);
        let sidebar = gtk::Box::new(gtk::Orientation::Vertical, 0);
        sidebar.add_css_class("sidebar");
        sidebar.set_size_request(250, -1);
        sidebar.append(&label("Respaldos", &["sidebar-title"]));
        sidebar.append(&gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&backups).build());
        sidebar.append(&foot);

        // Main: the card, then what it says, then its bytes.
        let plate = gtk::Box::new(gtk::Orientation::Vertical, 0);
        plate.set_size_request(400, 236);
        plate.set_valign(gtk::Align::Start);
        plate.set_vexpand(false);
        plate.set_hexpand(false);
        let details = gtk::Grid::new();
        details.set_column_spacing(20);
        details.set_row_spacing(7);
        details.set_hexpand(true);
        details.set_valign(gtk::Align::Start);
        let hero = gtk::Box::new(gtk::Orientation::Horizontal, 28);
        hero.append(&plate);
        hero.append(&details);
        let notices = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 22);
        let memory = gtk::Box::new(gtk::Orientation::Vertical, 22);
        let page = gtk::Box::new(gtk::Orientation::Vertical, 26);
        page.set_margin_top(26);
        page.set_margin_bottom(32);
        page.set_margin_start(28);
        page.set_margin_end(28);
        page.append(&hero);
        page.append(&notices);
        page.append(&content);
        page.append(&memory);
        let status = wrapping_label("", &["statusbar"]);
        let main = gtk::Box::new(gtk::Orientation::Vertical, 0);
        main.set_hexpand(true);
        main.append(&gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&page).build());
        main.append(&status);

        let body = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        body.append(&sidebar);
        body.append(&main);
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&top);
        root.append(&body);
        window.set_child(Some(&root));

        let read_action = gio::SimpleAction::new("read", None);
        let write_action = gio::SimpleAction::new("write", None);
        let ui = Rc::new(Self {
            window, read_action, write_action, reader, ports, backups, folder, plate, details, notices, content, memory, status,
            state: RefCell::new(State {
                ports: Vec::new(),
                folder: backup::default_directory().unwrap_or_else(|| "backups".into()),
                entries: Vec::new(),
                busy: false,
                writable: Vec::new(),
            }),
        });

        ui.read_action.connect_activate(glib::clone!(#[strong] ui, move |_, _| ui.start_read()));
        ui.window.add_action(&ui.read_action);
        ui.write_action.connect_activate(glib::clone!(#[strong] ui, move |_, _| ui.start_write()));
        ui.window.add_action(&ui.write_action);
        let action = gio::SimpleAction::new("open", None);
        action.connect_activate(glib::clone!(#[strong] ui, move |_, _| ui.choose_file()));
        ui.window.add_action(&action);
        let action = gio::SimpleAction::new("folder", None);
        action.connect_activate(glib::clone!(#[strong] ui, move |_, _| ui.choose_folder()));
        ui.window.add_action(&action);
        app.set_accels_for_action("win.read", &["<Ctrl>r"]);
        app.set_accels_for_action("win.open", &["<Ctrl>o"]);

        ui.backups.connect_row_activated(glib::clone!(#[strong] ui, move |_, row| {
            let path = usize::try_from(row.index()).ok()
                .and_then(|index| ui.state.borrow().entries.get(index).map(|entry| entry.path.clone()));
            if let Some(path) = path {
                ui.open_backup(path);
            }
        }));

        ui.set_plate(Plate::Invite);
        ui.refresh_ports(true);
        ui.refresh_backups(None);
        // Notice the reader being plugged in or removed without a manual rescan.
        glib::timeout_add_seconds_local(2, glib::clone!(#[strong] ui, move || {
            ui.refresh_ports(false);
            glib::ControlFlow::Continue
        }));
        ui
    }

    fn set_status(&self, text: &str, error: bool) {
        self.status.set_text(text);
        if error {
            self.status.add_css_class("error");
        } else {
            self.status.remove_css_class("error");
        }
    }

    fn update_read_action(&self) {
        let state = self.state.borrow();
        self.read_action.set_enabled(!state.busy && !state.ports.is_empty());
        let writer = state.ports.iter().any(|port| xixei::is_device(Path::new(port)));
        self.write_action.set_enabled(!state.busy && writer && !state.writable.is_empty());
        self.backups.set_sensitive(!state.busy);
    }

    fn refresh_ports(&self, force: bool) {
        let found = device::ports();
        if !force && found == self.state.borrow().ports {
            return;
        }
        let chosen = self.selected_port();
        let names: Vec<String> = found.iter().map(|port| device::reader_name(port)).collect();
        self.ports.set_model(Some(&gtk::StringList::new(&names.iter().map(String::as_str).collect::<Vec<_>>())));
        if let Some(index) = chosen.and_then(|port| found.iter().position(|candidate| *candidate == port)) {
            self.ports.set_selected(index as u32);
        }
        // Keep a reader that was plugged in later from stealing the choice.
        self.ports.set_visible(!found.is_empty());
        self.reader.set_css_classes(&["reader", if found.is_empty() { "off" } else { "on" }]);
        self.reader.set_text(if found.is_empty() { "● Sin lector" } else { "● Lector" });
        if found.is_empty() {
            self.set_status("Conecta un lector por USB. Si el XIXEI X7 aparece como disco, aprieta su botón; para la BomberCat, ejecuta scripts/diagnostico-usb.sh.", false);
        } else if self.state.borrow().ports.is_empty() && !force {
            self.set_status("Lector conectado.", false);
        }
        self.state.borrow_mut().ports = found;
        self.update_read_action();
    }

    fn selected_port(&self) -> Option<String> {
        self.state.borrow().ports.get(self.ports.selected() as usize).cloned()
    }

    /// Reload the list, selecting the entry for `current` if it is in the folder.
    fn refresh_backups(&self, current: Option<&Path>) {
        let folder = self.state.borrow().folder.clone();
        let entries = backup::list_backups(&folder);
        self.folder.set_text(&short_path(&folder));
        self.folder.set_tooltip_text(Some(&folder.to_string_lossy()));
        self.backups.remove_all();
        for entry in &entries {
            let row = gtk::Box::new(gtk::Orientation::Vertical, 2);
            row.append(&label(&date(entry.saved_at), &[]));
            row.append(&label(&entry.uid.as_deref().map_or_else(|| "Sin UID".into(), view::spaced_hex), &["mono", "muted", "small"]));
            self.backups.append(&row);
        }
        let selected = current.and_then(|path| entries.iter().position(|entry| entry.path == path))
            .and_then(|index| self.backups.row_at_index(index as i32));
        self.backups.select_row(selected.as_ref());
        self.state.borrow_mut().entries = entries;
    }

    fn set_busy(&self, busy: bool) {
        self.state.borrow_mut().busy = busy;
        self.update_read_action();
    }

    fn start_read(self: &Rc<Self>) {
        let Some(port) = self.selected_port() else { return };
        let folder = self.state.borrow().folder.clone();
        self.set_busy(true);
        self.show_plate_only(Plate::Reading);
        self.backups.unselect_all();
        self.set_status(&format!("Leyendo con {}…", device::reader_name(&port)), false);
        let ui = self.clone();
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || read_and_save(Path::new(&port), &folder)).await;
            ui.set_busy(false);
            match result.unwrap_or_else(|_| Err("Se interrumpió la operación.".into())) {
                Ok(outcome) => ui.finish_read(outcome),
                Err(error) => ui.show_failure("No se pudo leer", &error),
            }
        });
    }

    fn finish_read(&self, outcome: ReadOutcome) {
        let saved_at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok().map(|elapsed| elapsed.as_secs());
        self.show_capture(&outcome.capture, saved_at);
        let kind = if outcome.capture.complete { "completo" } else { "parcial" };
        let (mut text, error) = match &outcome.saved {
            Some(Ok(path)) => (format!("Respaldo {kind} guardado en {}", short_path(path)), false),
            Some(Err(error)) => (format!("No se pudo guardar el respaldo: {error}"), true),
            None => ("Sin datos de tarjeta que guardar.".to_owned(), false),
        };
        if let Some(interruption) = &outcome.interruption {
            let _ = write!(text, " La lectura se interrumpió: {interruption}");
        }
        self.set_status(&text, error || outcome.interruption.is_some());
        self.refresh_backups(outcome.saved.as_ref().and_then(|saved| saved.as_deref().ok()));
    }

    fn open_backup(self: &Rc<Self>, path: PathBuf) {
        if self.state.borrow().busy {
            return;
        }
        self.set_busy(true);
        let ui = self.clone();
        glib::spawn_future_local(async move {
            let source = path.clone();
            let result = gio::spawn_blocking(move || backup::load_capture(&source).map_err(|error| error.to_string())).await;
            ui.set_busy(false);
            match result.unwrap_or_else(|_| Err("Se interrumpió la operación.".into())) {
                Ok(capture) => {
                    ui.show_capture(&capture, backup::entry_from_path(&path).map(|entry| entry.saved_at));
                    ui.set_status(&format!("Respaldo {} abierto desde {}", if capture.complete { "completo" } else { "parcial" }, short_path(&path)), false);
                    let index = ui.state.borrow().entries.iter().position(|entry| entry.path == path);
                    ui.backups.select_row(index.and_then(|index| ui.backups.row_at_index(index as i32)).as_ref());
                }
                Err(error) => {
                    ui.backups.unselect_all();
                    ui.show_failure("No se pudo abrir el respaldo", &error);
                }
            }
        });
    }

    fn choose_file(self: &Rc<Self>) {
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("Respaldos JSON"));
        filter.add_suffix("json");
        let dialog = gtk::FileDialog::builder().title("Abrir respaldo").modal(true)
            .default_filter(&filter).initial_folder(&gio::File::for_path(&self.state.borrow().folder)).build();
        let ui = self.clone();
        dialog.open(Some(&self.window), gio::Cancellable::NONE, move |file| {
            if let Some(path) = file.ok().and_then(|file| file.path()) {
                ui.open_backup(path);
            }
        });
    }

    fn choose_folder(self: &Rc<Self>) {
        let dialog = gtk::FileDialog::builder().title("Carpeta de respaldos").modal(true)
            .initial_folder(&gio::File::for_path(&self.state.borrow().folder)).build();
        let ui = self.clone();
        dialog.select_folder(Some(&self.window), gio::Cancellable::NONE, move |file| {
            if let Some(path) = file.ok().and_then(|file| file.path()) {
                ui.state.borrow_mut().folder = path;
                ui.refresh_backups(None);
                ui.set_status("Las próximas lecturas se guardan en la carpeta elegida.", false);
            }
        });
    }

    /// Copy the data blocks on screen to the card on the XIXEI X7, once the user agrees.
    fn start_write(self: &Rc<Self>) {
        let blocks = self.state.borrow().writable.clone();
        let Some(reader) = self.state.borrow().ports.iter().find(|port| xixei::is_device(Path::new(port))).cloned() else { return };
        self.set_busy(true);
        self.set_status("Buscando la tarjeta de destino en el XIXEI X7…", false);
        let ui = self.clone();
        glib::spawn_future_local(async move {
            let path = PathBuf::from(&reader);
            let found = gio::spawn_blocking(move || xixei::identify(&path).map_err(|error| error.to_string())).await;
            let target = match found.unwrap_or_else(|_| Err("Se interrumpió la operación.".into())) {
                Ok(Some(target)) => target,
                Ok(None) => {
                    ui.set_busy(false);
                    return ui.set_status("Coloca la tarjeta de destino sobre el XIXEI X7 y vuelve a intentarlo.", true);
                }
                Err(error) => {
                    ui.set_busy(false);
                    return ui.set_status(&format!("No se pudo escribir: {error}"), true);
                }
            };
            let uid: String = target.uid.iter().map(|byte| format!("{byte:02X}")).collect();
            let dialog = gtk::AlertDialog::builder()
                .modal(true)
                .message(format!("¿Reemplazar {} bloques de la tarjeta {}?", blocks.len(), view::spaced_hex(&uid)))
                .detail("Los bloques de datos de la tarjeta que está sobre el XIXEI X7 se reemplazan con los de este respaldo. No se tocan el bloque 0 ni las claves. No se puede deshacer.")
                .buttons(["Cancelar", "Escribir en la tarjeta"])
                .cancel_button(0)
                .default_button(0)
                .build();
            if dialog.choose_future(Some(&ui.window)).await != Ok(1) {
                ui.set_busy(false);
                return ui.set_status("No se escribió nada.", false);
            }
            ui.set_status("Escribiendo en la tarjeta. No la muevas…", false);
            let path = PathBuf::from(&reader);
            let result = gio::spawn_blocking(move || xixei::write_classic(&path, &blocks, &target.uid).map_err(|error| error.to_string())).await;
            ui.set_busy(false);
            match result.unwrap_or_else(|_| Err("Se interrumpió la operación.".into())) {
                Ok(report) => ui.set_status(&view::write_summary(&report), !report.refused.is_empty()),
                Err(error) => ui.set_status(&format!("No se pudo escribir: {error}"), true),
            }
        });
    }

    fn show_failure(&self, title: &str, detail: &str) {
        self.show_plate_only(Plate::Message(title, detail));
        self.set_status(&format!("{title}."), true);
    }

    fn show_plate_only(&self, plate: Plate) {
        self.set_plate(plate);
        while let Some(child) = self.details.first_child() {
            self.details.remove(&child);
        }
        self.state.borrow_mut().writable.clear();
        self.update_read_action();
        clear(&self.notices);
        self.notices.set_visible(false);
        clear(&self.content);
        clear(&self.memory);
    }

    fn set_plate(&self, plate: Plate) {
        clear(&self.plate);
        let (class, title, text) = match plate {
            Plate::Invite => ("empty", "Sin tarjeta en pantalla", "Coloca una tarjeta sobre la antena de la BomberCat y pulsa «Leer y respaldar», o elige un respaldo de la lista."),
            Plate::Reading => ("reading", "Esperando la tarjeta", "Mantenla quieta sobre la antena hasta que termine la lectura."),
            Plate::Message(title, text) => ("empty", title, text),
        };
        self.plate.set_css_classes(&["plate", class]);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 8);
        body.add_css_class("plate-body");
        body.set_valign(gtk::Align::Center);
        body.set_vexpand(true);
        body.append(&label(title, &["plate-title"]));
        let text = wrapping_label(text, &["muted"]);
        text.set_width_chars(40);
        text.set_max_width_chars(40);
        body.append(&text);
        self.plate.append(&body);
    }

    fn show_capture(&self, capture: &Capture, saved_at: Option<u64>) {
        self.show_plate_only(Plate::Invite);
        let meta = |key: &str| capture.meta.iter().find(|entry| entry.key == key).map(|entry| entry.value.as_str());
        let report = movilidad::report(capture);
        let classic = view::mifare_classic(capture);
        let payment = emv::report(capture);
        self.state.borrow_mut().writable = xixei::classic_data_blocks(capture);
        self.update_read_action();

        // A keyed card never offers NDEF to a public read; its own section says why.
        let issues: Vec<_> = capture.issues.iter()
            .filter(|issue| !(classic.is_some() && (issue.kind == "NDEF" || issue.kind.starts_with("MFC_SECTOR_"))))
            .collect();
        self.notices.set_visible(!issues.is_empty());
        for issue in issues {
            let notice = wrapping_label(&view::issue_text(issue), &["notice"]);
            self.notices.append(&notice);
        }
        if view::is_empty(capture) {
            self.set_plate(Plate::Message("No hay datos de tarjeta", "El lector respondió sin identificar ninguna tarjeta."));
            return;
        }

        // The card itself.
        clear(&self.plate);
        self.plate.set_css_classes(&["plate", "card"]);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 6);
        body.add_css_class("plate-body");
        body.set_vexpand(true);
        let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let chip = label(&meta("technology").map_or_else(|| "NFC".into(), |value| value.replace('_', "-")), &["chip"]);
        chip.set_hexpand(true);
        chip.set_halign(gtk::Align::Start);
        top.append(&chip);
        top.append(&if capture.complete {
            label("Lectura completa", &["badge", "complete"])
        } else {
            label("Lectura parcial", &["badge", "partial"])
        });
        body.append(&top);
        // A payment card is known by its number; its UID is often random on every read.
        let uid = payment.as_ref().and_then(|payment| payment.number.clone())
            .unwrap_or_else(|| meta("uid").map_or_else(|| "UID no disponible".into(), view::spaced_hex));
        let uid = wrapping_label(&uid, &["uid"]);
        uid.set_width_chars(11);
        uid.set_max_width_chars(20);
        uid.set_vexpand(true);
        uid.set_valign(gtk::Align::Center);
        body.append(&uid);
        let title = report.as_ref().map(|report| report.title.to_owned())
            .or_else(|| classic.as_ref().map(|classic| classic.name.to_owned()))
            .or_else(|| payment.as_ref().map(|payment| payment.label.clone().unwrap_or_else(|| payment.network.to_owned())))
            .or_else(|| meta("protocol").map(|value| view::meta_value("protocol", value)))
            .unwrap_or_else(|| "Tarjeta sin identificar".into());
        let title = label(&title, &["plate-title"]);
        title.set_wrap(true);
        body.append(&title);
        if let Some(saved_at) = saved_at {
            body.append(&label(&format!("Respaldada el {}", date(saved_at)), &["muted", "small"]));
        }
        self.plate.append(&body);
        let stripe = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        stripe.add_css_class("stripe");
        self.plate.append(&stripe);

        // Everything the reader reported about it.
        let mut row = 0;
        for entry in &capture.meta {
            if entry.key == "application" && entry.value == "CDMX_MOVILIDAD_INTEGRADA" {
                continue;
            }
            let readable = view::meta_value(&entry.key, &entry.value);
            let plain = readable != entry.value;
            let name = label(&view::meta_label(&entry.key), &["muted"]);
            name.set_yalign(0.0);
            self.details.attach(&name, 0, row, 1, 1);
            let spaced = if entry.key.starts_with("reader") { entry.value.clone() } else { view::spaced_hex(&entry.value) };
            let value = wrapping_label(&if plain { readable } else { spaced }, if plain { &[] } else { &["mono"] });
            // Equal floor and ceiling: the measured height is the height it gets.
            value.set_width_chars(value.text().chars().count().min(32) as i32);
            value.set_max_width_chars(32);
            value.set_hexpand(true);
            self.details.attach(&value, 1, row, 1, 1);
            row += 1;
        }

        // What it says.
        let records = decode_capture_ndef(capture);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 14);
        if let Some(report) = &report {
            self.append_movements(&body, report);
        }
        if let Some(payment) = &payment {
            body.append(&payment_card(payment));
            body.append(&payment_log(payment));
        }
        for record in &records {
            let (kind, text) = match &record.content {
                DisplayContent::Text { language, text } => (format!("Texto en «{language}»"), text.clone()),
                DisplayContent::Uri(uri) => ("Enlace".to_owned(), uri.clone()),
                DisplayContent::Mime { media_type, payload } => (format!("Datos {media_type}"), hex(payload)),
                DisplayContent::Raw => ("Registro sin interpretar".to_owned(), hex(&record.raw)),
            };
            let texts = gtk::Box::new(gtk::Orientation::Vertical, 3);
            texts.set_hexpand(true);
            texts.append(&label(&kind, &["muted", "small"]));
            let mono = !matches!(record.content, DisplayContent::Text { .. });
            let value = wrapping_label(&text, if mono { &["record-value", "mono"] } else { &["record-value"] });
            value.set_wrap_mode(pango::WrapMode::WordChar);
            texts.append(&value);
            let copy = gtk::Button::with_label("Copiar");
            copy.add_css_class("quiet");
            copy.set_valign(gtk::Align::Center);
            copy.connect_clicked(move |button| {
                button.clipboard().set_text(&text);
                button.set_label("Copiado");
            });
            let item = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            item.add_css_class("record");
            item.append(&texts);
            item.append(&copy);
            body.append(&item);
        }
        if let Some(classic) = &classic {
            let opened = classic.read.iter().filter(|read| **read).count();
            let total = classic.sectors.len();
            let (title, why) = if opened == 0 {
                ("Datos protegidos con claves".to_owned(), format!(
                    "Una {} guarda sus datos en sectores que solo se abren con sus claves. Esta lectura respalda lo que la tarjeta entrega sin clave: UID, ATQA y SAK.",
                    classic.name))
            } else if opened < total {
                (format!("Se abrieron {opened} de {total} sectores"),
                    "Los sectores abiertos usan claves de fábrica o públicas. El resto usa claves propias de la tarjeta y quedó sin leer.".to_owned())
            } else if classic.blank {
                ("Tarjeta en blanco".to_owned(), format!(
                    "Los {total} sectores se abrieron con claves de fábrica y ningún bloque de datos tiene contenido."))
            } else {
                (format!("Se leyeron los {total} sectores"),
                    "Todos se abrieron con claves de fábrica o públicas. Los bloques están abajo, sector por sector.".to_owned())
            };
            let texts = gtk::Box::new(gtk::Orientation::Vertical, 4);
            texts.append(&label(&title, &["record-value"]));
            let why = wrapping_label(&why, &["muted"]);
            why.set_max_width_chars(90);
            texts.append(&why);
            texts.set_hexpand(true);
            let item = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            item.set_css_classes(&["record", if opened == total { "open" } else { "locked" }]);
            item.append(&texts);
            if opened > 0 {
                let write = gtk::Button::with_label("Escribir en otra tarjeta…");
                write.set_action_name(Some("win.write"));
                write.set_valign(gtk::Align::Center);
                write.set_tooltip_text(Some("Copia los bloques de datos a la tarjeta que esté sobre el XIXEI X7"));
                item.append(&write);
            }
            body.append(&item);
        } else if report.is_none() && payment.is_none() && records.is_empty() {
            body.append(&label("Esta tarjeta no entregó un mensaje NDEF ni otro contenido que se pueda interpretar.", &["muted"]));
        }
        let aside = match records.len() {
            0 => String::new(),
            1 => "1 registro NDEF".to_owned(),
            count => format!("{count} registros NDEF"),
        };
        self.content.append(&section("Contenido", &aside, &body));

        if let Some(classic) = classic.filter(|classic| !classic.sectors.is_empty()) {
            self.memory.append(&section("Sectores", &format!("{} bytes en {} sectores", classic.bytes(), classic.sectors.len()), &sector_map(&classic)));
        }

        // Its bytes.
        let groups = view::memory_groups(&capture.regions);
        if !groups.is_empty() {
            let body = gtk::Box::new(gtk::Orientation::Vertical, 18);
            let width = groups.iter().flat_map(|group| &group.rows).map(|row| row.address.len()).max().unwrap_or(1);
            let mut previous_about = String::new();
            for group in &groups {
                let head = gtk::Box::new(gtk::Orientation::Horizontal, 10);
                head.append(&label(&group.label, &["group-title"]));
                head.append(&label(&format!("{} bytes", group.bytes), &["muted", "small"]));
                if !group.note.is_empty() {
                    head.append(&value_label(&group.note, &["mono", "muted", "small"]));
                }
                let hex_width = group.rows.iter().map(|row| row.hex.len()).max().unwrap_or(0);
                let mut dump = String::new();
                for row in &group.rows {
                    let _ = writeln!(dump, "<span alpha='55%'>{:>width$}</span>  {:<hex_width$}  <span alpha='55%'>{}</span>",
                        row.address, row.hex, glib::markup_escape_text(&row.text));
                }
                let dump_label = value_label("", &["dump"]);
                dump_label.set_markup(dump.trim_end());
                let block = gtk::Box::new(gtk::Orientation::Vertical, 6);
                block.append(&head);
                // Sixteen sectors in a row are introduced once.
                if !group.about.is_empty() && previous_about != group.about {
                    let about = wrapping_label(&group.about, &["muted"]);
                    about.set_max_width_chars(90);
                    block.append(&about);
                }
                previous_about = group.about.clone();
                block.append(&dump_label);
                if !group.notes.is_empty() {
                    block.append(&explanation(&group.notes));
                }
                body.append(&block);
            }
            let total: usize = groups.iter().map(|group| group.bytes).sum();
            self.memory.append(&section("Memoria leída", &format!("{total} bytes"), &body));
        }
    }

    fn append_movements(&self, body: &gtk::Box, report: &movilidad::Report) {
        let Some(latest) = report.movements.first() else {
            body.append(&label("Se leyeron los archivos públicos de la tarjeta; ninguno contiene movimientos del monedero.", &["muted"]));
            return;
        };
        let balance = gtk::Box::new(gtk::Orientation::Vertical, 0);
        balance.append(&label("Saldo tras el último movimiento", &["muted", "small"]));
        balance.append(&value_label(&movilidad::pesos(latest.balance), &["balance"]));
        balance.append(&label("pesos", &["muted", "small"]));
        balance.set_valign(gtk::Align::Start);

        let table = gtk::Grid::new();
        table.set_column_spacing(32);
        table.set_row_spacing(8);
        table.set_hexpand(true);
        // Columns holding words rather than figures are left-aligned.
        let is_text = |column: usize| (1..=3).contains(&column);
        for (column, title) in ["Operación", "Fecha", "Hora", "Movimiento", "Importe", "Saldo posterior"].into_iter().enumerate() {
            let header = label(title, &["th"]);
            header.set_xalign(if is_text(column) { 0.0 } else { 1.0 });
            table.attach(&header, column as i32, 0, 1, 1);
        }
        for (index, movement) in report.movements.iter().enumerate() {
            let row = index as i32 + 1;
            let tone = if movement.amount < 0 { "debit" } else { "credit" };
            let cells = [
                (movement.number.to_string(), vec!["mono", "muted"]),
                (movement.date_text(), vec!["mono"]),
                (movement.time_text(), vec!["mono", "muted"]),
                (movement.name.to_owned(), vec![]),
                (movilidad::signed_pesos(movement.amount), vec!["mono", tone]),
                (movilidad::pesos(movement.balance), vec!["mono"]),
            ];
            for (column, (text, classes)) in cells.into_iter().enumerate() {
                let cell = value_label(&text, &classes);
                cell.set_xalign(if is_text(column) { 0.0 } else { 1.0 });
                table.attach(&cell, column as i32, row, 1, 1);
            }
        }
        let wallet = gtk::Box::new(gtk::Orientation::Horizontal, 56);
        wallet.append(&balance);
        let right = gtk::Box::new(gtk::Orientation::Vertical, 12);
        table.set_halign(gtk::Align::Start);
        right.append(&table);
        let caveat = label("Importes en pesos, tomando la unidad de la tarjeta como centavos. La hora es la del validador: la tarjeta no indica zona horaria ni estación.", &["muted", "small"]);
        caveat.set_wrap(true);
        caveat.set_width_chars(28);
        right.append(&caveat);
        wallet.append(&right);
        body.append(&wallet);
    }
}

/// Every sector of a keyed card: read ones as open, the rest as closed so none reads as empty.
/// What a payment card says about itself, and what was left out on purpose.
fn payment_card(payment: &emv::Report) -> gtk::Box {
    let grid = gtk::Grid::new();
    grid.set_column_spacing(24);
    grid.set_row_spacing(6);
    let rows = [
        ("Red", Some(payment.network.to_owned())),
        ("Producto", payment.label.clone()),
        ("Número", payment.number.clone()),
        ("Vence", payment.expires.clone()),
        ("Titular", payment.holder.clone()),
        ("País emisor", payment.country.clone()),
        ("Intentos de NIP restantes", payment.pin_tries.map(|tries| tries.to_string())),
        ("Transacciones iniciadas", payment.transactions.map(|count| count.to_string())),
    ];
    for (row, (name, value)) in rows.into_iter().filter_map(|(name, value)| Some((name, value?))).enumerate() {
        grid.attach(&label(name, &["muted"]), 0, row as i32, 1, 1);
        grid.attach(&value_label(&value, &["record-value"]), 1, row as i32, 1, 1);
    }
    let note = wrapping_label(
        "Es lo que la tarjeta entrega a cualquier terminal antes de un pago. El número se guarda recortado: solo quedan sus primeros seis y últimos cuatro dígitos. No se inició ninguna transacción.",
        &["muted"]);
    note.set_max_width_chars(90);
    let item = gtk::Box::new(gtk::Orientation::Vertical, 12);
    item.set_css_classes(&["record", "open"]);
    item.append(&grid);
    item.append(&note);
    item
}

/// The transactions the card itself remembers, newest first.
fn payment_log(payment: &emv::Report) -> gtk::Box {
    let body = gtk::Box::new(gtk::Orientation::Vertical, 10);
    body.append(&label("Historial guardado en la tarjeta", &["group-title"]));
    if payment.log.is_empty() {
        let none = wrapping_label(
            "Esta tarjeta no guarda un historial de transacciones en el chip. La mayoría no lo hace: los movimientos solo están en el banco.",
            &["muted"]);
        none.set_max_width_chars(90);
        body.append(&none);
        return body;
    }
    let columns: [(&str, fn(&emv::Transaction) -> Option<String>); 8] = [
        ("Fecha", |entry| entry.date.clone()),
        ("Hora", |entry| entry.time.clone()),
        ("Tipo", |entry| entry.kind.clone()),
        ("Importe", |entry| entry.amount.clone()),
        ("Respuesta del chip", |entry| entry.outcome.map(str::to_owned)),
        ("País", |entry| entry.country.clone()),
        ("Comercio", |entry| entry.merchant.clone()),
        ("Contador", |entry| entry.counter.map(|counter| counter.to_string())),
    ];
    let table = gtk::Grid::new();
    table.set_column_spacing(32);
    table.set_row_spacing(8);
    table.set_halign(gtk::Align::Start);
    // Only the fields this card records get a column.
    let used = columns.into_iter().filter(|(_, field)| payment.log.iter().any(|entry| field(entry).is_some()));
    for (column, (title, field)) in used.enumerate() {
        let right = title == "Importe";
        let header = label(title, &["th"]);
        header.set_xalign(if right { 1.0 } else { 0.0 });
        table.attach(&header, column as i32, 0, 1, 1);
        for (row, entry) in payment.log.iter().enumerate() {
            let cell = value_label(&field(entry).unwrap_or_else(|| "—".into()), if right { &["mono"] } else { &[] });
            cell.set_xalign(if right { 1.0 } else { 0.0 });
            table.attach(&cell, column as i32, row as i32 + 1, 1, 1);
        }
    }
    body.append(&table);
    let caveat = wrapping_label(
        "Son las últimas transacciones que la tarjeta anotó; el banco puede tener más. La respuesta del chip no es la del banco: muchas terminales cierran el chip sin aprobación aunque el banco haya aceptado el pago.",
        &["muted", "small"]);
    caveat.set_max_width_chars(90);
    body.append(&caveat);
    body
}

/// Field by field: where it is, what it is called, what its value says.
fn explanation(notes: &[know_nfc::explain::Note]) -> gtk::Grid {
    let grid = gtk::Grid::new();
    grid.add_css_class("explain");
    grid.set_column_spacing(20);
    grid.set_row_spacing(6);
    for (row, note) in notes.iter().enumerate() {
        let place = value_label(&note.place, &["mono", "muted", "small"]);
        place.set_yalign(0.0);
        place.set_margin_start(i32::from(note.depth) * 14);
        let name = value_label(&note.name, &["small", "field"]);
        name.set_yalign(0.0);
        let meaning = wrapping_label(&note.meaning, &["small"]);
        meaning.set_wrap_mode(pango::WrapMode::WordChar);
        meaning.set_max_width_chars(72);
        meaning.set_hexpand(true);
        grid.attach(&place, 0, row as i32, 1, 1);
        grid.attach(&name, 1, row as i32, 1, 1);
        grid.attach(&meaning, 2, row as i32, 1, 1);
    }
    grid
}

fn sector_map(classic: &view::MifareClassic) -> gtk::Box {
    let map = gtk::Grid::new();
    map.set_column_spacing(6);
    map.set_row_spacing(6);
    map.set_halign(gtk::Align::Start);
    let mut first_block = 0u16;
    for (index, &blocks) in classic.sectors.iter().enumerate() {
        let read = classic.read.get(index).copied().unwrap_or(false);
        let cell = gtk::Label::new(Some(&format!("{index:02}")));
        cell.set_css_classes(&["sector", "mono", if read { "open" } else { "closed" }]);
        cell.set_size_request(64, 44);
        let last_block = first_block + u16::from(blocks) - 1;
        cell.set_tooltip_text(Some(&format!("Sector {index}: bloques {first_block} a {last_block}, {}", if read { "leído" } else { "sin leer" })));
        map.attach(&cell, (index % 8) as i32, (index / 8) as i32, 1, 1);
        first_block = last_block + 1;
    }
    let legend = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    for (class, text) in [("open", "Sector leído."), ("closed", "Sector cerrado con clave. No se leyó, así que no se sabe si contiene datos.")] {
        if classic.read.iter().any(|read| *read == (class == "open")) {
            let swatch = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            swatch.set_css_classes(&["sector", class]);
            swatch.set_size_request(18, 14);
            swatch.set_valign(gtk::Align::Center);
            legend.append(&swatch);
            let text = label(text, &["muted", "small"]);
            text.set_margin_end(14);
            legend.append(&text);
        }
    }
    let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
    body.append(&map);
    body.append(&legend);
    body
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02X}")).collect::<Vec<_>>().join(" ")
}
