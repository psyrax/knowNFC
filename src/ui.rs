//! The Pulso window: read a card, browse saved backups, inspect what was captured.

use gtk::{gdk, gio, glib, pango, prelude::*};
use gtk4 as gtk;
use know_nfc::{
    backup::{self, BackupEntry},
    device, emv,
    model::Capture,
    movilidad,
    ndef::{decode_capture_ndef, DisplayContent},
    stations::Stations,
    suica, tripmap, view, xixei,
};
use std::{cell::{Cell, RefCell}, fmt::Write as _, path::{Path, PathBuf}, rc::Rc};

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
    /// Station names for transit cards; empty when the table has not been installed.
    stations: Stations,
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
        brand.set_markup("◈ KNOW<span foreground='#ff2f92'>NFC</span>");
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
            stations: Stations::default_path().and_then(|path| Stations::load(&path).ok()).unwrap_or_default(),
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
            self.set_status(if cfg!(target_os = "macos") {
                "Sin lector: en macOS esta versión todavía no detecta lectores. Puedes abrir respaldos de la lista o con «Abrir archivo…»."
            } else {
                "Conecta un lector por USB. Si el XIXEI X7 aparece como disco, aprieta su botón; para la BomberCat, ejecuta scripts/diagnostico-usb.sh."
            }, false);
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
            // Dates and identifiers alone do not tell cards apart; the name of the card does.
            let title = backup::load_capture(&entry.path).map_or_else(|_| "Respaldo ilegible".to_owned(), |capture| view::card_title(&capture));
            let title = label(&title, &["row-title"]);
            title.set_ellipsize(pango::EllipsizeMode::End);
            row.append(&title);
            row.append(&label(&date(entry.saved_at), &["muted", "small"]));
            let uid = label(&entry.uid.as_deref().map_or_else(|| "Sin UID".into(), view::spaced_hex), &["mono", "muted", "small"]);
            uid.set_ellipsize(pango::EllipsizeMode::End);
            row.append(&uid);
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
        let transit = suica::report(capture);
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
        // An eight-byte identifier does not fit on one line at full size.
        let uid = wrapping_label(&uid, if uid.chars().count() > 20 { &["uid", "long"] } else { &["uid"] });
        uid.set_width_chars(11);
        uid.set_max_width_chars(24);
        uid.set_vexpand(true);
        uid.set_valign(gtk::Align::Center);
        body.append(&uid);
        let title = label(&view::card_title(capture), &["plate-title"]);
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
        if let Some(transit) = &transit {
            self.append_transit(&body, transit);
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
        } else if report.is_none() && payment.is_none() && transit.is_none() && records.is_empty() {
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
            // With something readable above, the bytes are reference material: start them folded.
            let interpreted = report.is_some() || payment.is_some() || transit.is_some() || !records.is_empty();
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
                block.set_margin_top(6);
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
                let fold = gtk::Expander::new(None);
                fold.set_label_widget(Some(&head));
                fold.set_child(Some(&block));
                fold.set_expanded(!interpreted);
                body.append(&fold);
            }
            let total: usize = groups.iter().map(|group| group.bytes).sum();
            let aside = if interpreted { format!("{total} bytes · abre una parte para ver sus bytes") } else { format!("{total} bytes") };
            self.memory.append(&section("Memoria leída", &aside, &body));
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

    /// Balance, history and map of a Japanese transit card.
    fn append_transit(&self, body: &gtk::Box, report: &suica::Report) {
        for warning in &report.warnings {
            body.append(&wrapping_label(warning, &["notice"]));
        }
        let rows = view::transit_rows(report, &self.stations);
        let trips = tripmap::build(report, &self.stations);
        let summary = gtk::Box::new(gtk::Orientation::Horizontal, 40);
        let figure = |title: &str, value: &str, unit: &str, class: &str| {
            let item = gtk::Box::new(gtk::Orientation::Vertical, 0);
            item.append(&label(title, &["muted", "small"]));
            item.append(&value_label(value, &[class]));
            item.append(&label(unit, &["muted", "small"]));
            item
        };
        if let Some(balance) = report.balance {
            summary.append(&figure("Saldo en la tarjeta", &suica::yen(i32::from(balance)), "yenes", "balance"));
        }
        let dates: Vec<_> = report.history.iter().filter_map(|entry| entry.date).collect();
        if let (Some(first), Some(last)) = (dates.iter().min(), dates.iter().max()) {
            let span = if first == last { first.text() } else { format!("{} → {}", first.text(), last.text()) };
            summary.append(&figure("Periodo guardado", &span, &format!("{} operaciones, las últimas que caben en la tarjeta", rows.len()), "figure"));
        }
        let spent: i32 = trips.days.iter().map(|day| day.spent).sum();
        if !trips.legs.is_empty() {
            summary.append(&figure("Viajes ubicados", &trips.legs.len().to_string(), &format!("{} en {} días", suica::yen(spent), trips.days.len()), "figure"));
        }
        body.append(&summary);

        if trips.is_drawable() {
            body.append(&trip_map(trips));
        } else if self.stations.is_empty() {
            let hint = wrapping_label(
                "Para ver nombres de estación y el mapa hace falta la tabla de estaciones: ejecuta scripts/estaciones.py con la base de Metrodroid y vuelve a abrir este respaldo.",
                &["notice"]);
            hint.set_max_width_chars(90);
            body.append(&hint);
        }

        let table = gtk::Grid::new();
        table.set_column_spacing(28);
        table.set_row_spacing(8);
        table.set_halign(gtk::Align::Start);
        let right = |column: usize| column >= 4;
        for (column, title) in ["Fecha", "Hora", "Operación", "Dónde", "Importe", "Saldo posterior"].into_iter().enumerate() {
            let header = label(title, &["th"]);
            header.set_xalign(if right(column) { 1.0 } else { 0.0 });
            table.attach(&header, column as i32, 0, 1, 1);
        }
        for (index, row) in rows.iter().enumerate() {
            let tone = if row.debit { "debit" } else { "credit" };
            let place = gtk::Box::new(gtk::Orientation::Vertical, 1);
            let name = value_label(&row.place, &[]);
            name.set_wrap(true);
            name.set_max_width_chars(52);
            place.append(&name);
            if !row.line.is_empty() {
                place.append(&label(&row.line, &["muted", "small"]));
            }
            let cells: [(gtk::Widget, bool); 6] = [
                (value_label(&row.date, &["mono"]).upcast(), false),
                (value_label(&row.time, &["mono", "muted"]).upcast(), false),
                (value_label(&row.what, &[]).upcast(), false),
                (place.upcast(), false),
                (value_label(&row.amount, &["mono", tone]).upcast(), true),
                (value_label(&row.balance, &["mono"]).upcast(), true),
            ];
            for (column, (cell, right)) in cells.into_iter().enumerate() {
                if let Some(text) = cell.downcast_ref::<gtk::Label>() {
                    text.set_xalign(if right { 1.0 } else { 0.0 });
                    text.set_yalign(0.0);
                }
                cell.set_valign(gtk::Align::Start);
                table.attach(&cell, column as i32, index as i32 + 1, 1, 1);
            }
        }
        body.append(&table);
        let caveat = wrapping_label(
            "La tarjeta guarda solo sus últimas operaciones. La hora existe para las compras y para los últimos pasos por torniquete; el importe de la operación más antigua no se puede calcular. Los nombres en inglés son romanizaciones automáticas: el japonés es el de referencia.",
            &["muted", "small"]);
        caveat.set_max_width_chars(100);
        body.append(&caveat);
    }
}

/// The trips drawn as a schematic: stations where they are, a line per trip, one day at a time
/// or all together. There is no street map underneath, so nothing is fetched from the network.
fn trip_map(map: tripmap::TripMap) -> gtk::Box {
    const MONTHS: [&str; 12] = ["ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sep", "oct", "nov", "dic"];
    let chosen: Rc<Cell<Option<usize>>> = Rc::new(Cell::new(None));
    let area = gtk::DrawingArea::new();
    area.set_content_height(460);
    area.set_hexpand(true);
    area.add_css_class("map");

    let days = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let all = gtk::ToggleButton::with_label("Todos los días");
    all.add_css_class("day");
    all.set_active(true);
    all.connect_toggled(glib::clone!(#[strong] chosen, #[weak] area, move |button| {
        if button.is_active() {
            chosen.set(None);
            area.queue_draw();
        }
    }));
    days.append(&all);
    for (index, day) in map.days.iter().enumerate() {
        let month = MONTHS[usize::from(day.date.month.clamp(1, 12)) - 1];
        let button = gtk::ToggleButton::with_label(&format!("{} {month}", day.date.day));
        button.add_css_class("day");
        button.set_group(Some(&all));
        button.set_tooltip_text(Some(&format!("{} · {} {} · {}", day.date.text(), day.trips, if day.trips == 1 { "viaje" } else { "viajes" }, suica::yen(day.spent))));
        button.connect_toggled(glib::clone!(#[strong] chosen, #[weak] area, move |button| {
            if button.is_active() {
                chosen.set(Some(index));
                area.queue_draw();
            }
        }));
        days.append(&button);
    }
    let unplaced = map.unplaced;
    area.set_draw_func(move |area, context, width, height| draw_trips(area, context, f64::from(width), f64::from(height), &map, chosen.get()));

    let frame = gtk::Box::new(gtk::Orientation::Vertical, 10);
    frame.append(&gtk::ScrolledWindow::builder().vscrollbar_policy(gtk::PolicyType::Never).child(&days).build());
    frame.append(&area);
    let mut note = "Mapa esquemático: cada estación está en su posición real y cada viaje es una línea recta entre dos estaciones, no el trazo de las vías.".to_owned();
    if unplaced > 0 {
        let _ = write!(note, " {unplaced} {} sin dibujar por falta de coordenadas.", if unplaced == 1 { "viaje quedó" } else { "viajes quedaron" });
    }
    let note = wrapping_label(&note, &["muted", "small"]);
    note.set_max_width_chars(100);
    frame.append(&note);
    frame
}

fn draw_trips(area: &gtk::DrawingArea, context: &gtk::cairo::Context, width: f64, height: f64, map: &tripmap::TripMap, chosen: Option<usize>) {
    // The palette of pulso.css; cairo does not read the stylesheet.
    const PANEL: (f64, f64, f64) = (0.067, 0.078, 0.165);
    const GRID: (f64, f64, f64) = (0.165, 0.184, 0.322);
    const INK: (f64, f64, f64) = (0.933, 0.945, 0.984);
    const DIM: (f64, f64, f64) = (0.490, 0.518, 0.678);
    const NEON: (f64, f64, f64) = (1.0, 0.184, 0.573);
    const CYAN: (f64, f64, f64) = (0.310, 0.890, 0.863);
    let paint = |(red, green, blue): (f64, f64, f64), alpha: f64| context.set_source_rgba(red, green, blue, alpha);
    paint(PANEL, 1.0);
    let _ = context.paint();
    context.set_line_width(1.0);
    paint(GRID, 0.55);
    let step = 40.0;
    let mut x = 0.5;
    while x < width {
        context.move_to(x, 0.0);
        context.line_to(x, height);
        x += step;
    }
    let mut y = 0.5;
    while y < height {
        context.move_to(0.0, y);
        context.line_to(width, y);
        y += step;
    }
    let _ = context.stroke();

    let active = |leg: &tripmap::Leg| chosen.is_none_or(|day| leg.day == day);
    let touched = |index: usize| map.legs.iter().any(|leg| active(leg) && (leg.from == index || leg.to == index));
    // Frame the stations of the chosen day, keeping the shape and leaving room for labels.
    let (margin_x, margin_y) = (130.0, 40.0);
    let framed = map.stops.iter().enumerate().filter(|(index, _)| touched(*index)).map(|(_, stop)| (stop.x, stop.y));
    let (west, east, north, south) = framed.fold((f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY),
        |(west, east, north, south), (x, y)| (west.min(x), east.max(x), north.min(y), south.max(y)));
    // Two stations a street apart should not fill the whole drawing.
    let (span_x, span_y) = ((east - west).max(0.04), (south - north).max(0.04));
    let scale = ((width - 2.0 * margin_x) / span_x).min((height - 2.0 * margin_y) / span_y).max(1.0);
    let (middle_x, middle_y) = ((west + east) / 2.0, (north + south) / 2.0);
    let at = |index: usize| (width / 2.0 + (map.stops[index].x - middle_x) * scale, height / 2.0 + (map.stops[index].y - middle_y) * scale);

    for pass in [false, true] {
        for (number, leg) in map.legs.iter().enumerate().filter(|(_, leg)| active(leg) == pass) {
            let ((x0, y0), (x1, y1)) = (at(leg.from), at(leg.to));
            // A slight bow keeps the way out and the way back from hiding each other.
            let (dx, dy) = (x1 - x0, y1 - y0);
            let bow = 0.12 + 0.03 * (number % 3) as f64;
            let (cx, cy) = ((x0 + x1) / 2.0 - dy * bow, (y0 + y1) / 2.0 + dx * bow);
            context.move_to(x0, y0);
            context.curve_to((x0 + 2.0 * cx) / 3.0, (y0 + 2.0 * cy) / 3.0, (x1 + 2.0 * cx) / 3.0, (y1 + 2.0 * cy) / 3.0, x1, y1);
            if pass {
                context.set_line_width(2.2);
                paint(NEON, 0.95);
            } else {
                context.set_line_width(1.0);
                paint(DIM, 0.35);
            }
            let _ = context.stroke();
        }
    }

    let layout = area.create_pango_layout(None);
    let mut font = pango::FontDescription::from_string("Share Tech Mono, Hack, Menlo, monospace 9");
    font.set_weight(pango::Weight::Normal);
    layout.set_font_description(Some(&font));
    let mut taken: Vec<(f64, f64, f64, f64)> = Vec::new();
    for (index, stop) in map.stops.iter().enumerate() {
        let (x, y) = at(index);
        let lit = touched(index);
        let half = if lit { 4.0 } else { 2.5 };
        context.rectangle(x - half, y - half, half * 2.0, half * 2.0);
        paint(if lit { CYAN } else { DIM }, if lit { 1.0 } else { 0.6 });
        let _ = context.fill();
        if !lit {
            continue;
        }
        layout.set_text(&stop.label);
        let (text_width, text_height) = layout.pixel_size();
        let (text_width, text_height) = (f64::from(text_width), f64::from(text_height));
        // Try the four sides of the marker and keep the first that is free and inside the drawing.
        let spots = [(x + 9.0, y - text_height / 2.0), (x - 9.0 - text_width, y - text_height / 2.0), (x - text_width / 2.0, y - 9.0 - text_height), (x - text_width / 2.0, y + 9.0)];
        let free = |&(left, top): &(f64, f64)| {
            left >= 2.0 && top >= 2.0 && left + text_width <= width - 2.0 && top + text_height <= height - 2.0
                && !taken.iter().any(|&(l, t, w, h)| left < l + w && l < left + text_width && top < t + h && t < top + text_height)
        };
        let Some(&(text_x, text_y)) = spots.iter().find(|spot| free(spot)) else { continue };
        taken.push((text_x, text_y, text_width, text_height));
        context.rectangle(text_x - 3.0, text_y - 1.0, text_width + 6.0, text_height + 2.0);
        paint(PANEL, 0.85);
        let _ = context.fill();
        paint(INK, 1.0);
        context.move_to(text_x, text_y);
        pangocairo::functions::show_layout(context, &layout);
    }
}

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

/// Every sector of a keyed card: read ones as open, the rest as closed so none reads as empty.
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
