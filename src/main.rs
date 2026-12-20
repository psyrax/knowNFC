mod ui;

fn main() {
    let mut args = std::env::args_os().skip(1);
    let status = match args.next() {
        None => ui::run(None),
        Some(file) if std::path::Path::new(&file).extension().is_some_and(|ext| ext == "json") && args.next().is_none() => {
            ui::run(Some(file.into()))
        }
        Some(flag) if flag == "--debug" || flag == "--leer" => {
            let port = match args.next() {
                Some(port) if args.next().is_none() => std::path::PathBuf::from(port),
                Some(_) => std::process::exit(usage()),
                None => match know_nfc::device::ports().as_slice() {
                    [only] => only.into(),
                    [] => {
                        eprintln!("Sin puerto USB. Ejecuta scripts/diagnostico-usb.sh.");
                        std::process::exit(1);
                    }
                    ports => {
                        eprintln!("Indica el puerto de la BomberCat entre {}", ports.join(", "));
                        std::process::exit(2);
                    }
                },
            };
            read(&port, flag == "--leer")
        }
        Some(flag) if flag == "--traza" => {
            let port = args.next().map(std::path::PathBuf::from)
                .or_else(|| know_nfc::device::ports().into_iter().find(|port| !know_nfc::xixei::is_device(std::path::Path::new(port))).map(Into::into));
            match port.map(|port| know_nfc::device::trace(&port)) {
                Some(Ok(lines)) => {
                    lines.iter().for_each(|line| println!("{line}"));
                    0
                }
                Some(Err(error)) => {
                    eprintln!("{error}");
                    1
                }
                None => {
                    eprintln!("No encuentro la BomberCat.");
                    1
                }
            }
        }
        Some(flag) if flag == "--escribir" => match (args.next(), args.next(), args.next()) {
            (Some(backup), reader, None) => write(std::path::Path::new(&backup), reader.map(Into::into)),
            _ => usage(),
        },
        _ => usage(),
    };
    std::process::exit(status);
}

fn usage() -> i32 {
    eprintln!("Uso: know-nfc [respaldo.json]\n     know-nfc --leer | --debug [lector]\n     know-nfc --escribir respaldo.json [lector]\n     know-nfc --traza [puerto]");
    2
}

fn read(port: &std::path::Path, backup: bool) -> i32 {
    eprintln!("Leyendo por {}", port.display());
    let reading = loop {
        match know_nfc::device::read_card(port) {
            Ok(reading) if backup && reading.capture.issues.len() == 1
                && reading.capture.issues[0].code == "NO_TAG" && reading.interruption.is_none()
                && reading.capture.meta.is_empty() && reading.capture.regions.is_empty() => continue,
            Ok(reading) => break reading,
            Err(error) => {
                eprintln!("{error}");
                return 1;
            }
        }
    };
    let capture = reading.capture;
    if let Some(error) = reading.interruption {
        eprintln!("Lectura interrumpida: {error}");
    }
    if let Some(report) = know_nfc::movilidad::summary(&capture) {
        println!("{report}");
    }
    if let Some(card) = know_nfc::emv::report(&capture) {
        println!("Tarjeta de pago · {}", card.label.as_deref().unwrap_or(card.network));
        for (name, value) in [("Número", card.number), ("Vence", card.expires), ("País emisor", card.country)] {
            if let Some(value) = value {
                println!("{name:<12} {value}");
            }
        }
        for entry in &card.log {
            let field = |value: &Option<String>| value.clone().unwrap_or_else(|| "—".into());
            println!("{}  {}  {:>16}  {}", field(&entry.date), field(&entry.time), field(&entry.amount), entry.outcome.unwrap_or(""));
        }
    }
    if !backup {
        for frame in &capture.raw_events {
            println!("{}", frame.trim_end_matches('\r'));
        }
    } else if !capture.meta.is_empty() || !capture.regions.is_empty() {
        let Some(folder) = know_nfc::backup::default_directory() else {
            eprintln!("Indica una carpeta con XDG_DATA_HOME para guardar el respaldo.");
            return 1;
        };
        match know_nfc::backup::save_capture(&capture, &folder) {
            Ok(path) => println!("Respaldo guardado en {}", path.display()),
            Err(err) => { eprintln!("Error al guardar el respaldo: {err}"); return 1; }
        }
    }
    println!(
        "Captura {}: {} regiones, {} bytes, {} incidencias",
        if capture.complete { "completa" } else { "parcial" },
        capture.regions.len(),
        capture.regions.iter().map(|region| region.bytes.len()).sum::<usize>(),
        capture.issues.len()
    );
    i32::from(capture.meta.is_empty() && capture.regions.is_empty())
}

/// Copy the data blocks of a MIFARE Classic backup to the card on the XIXEI X7, after asking.
fn write(backup: &std::path::Path, reader: Option<std::path::PathBuf>) -> i32 {
    use know_nfc::{view, xixei};
    let capture = match know_nfc::backup::load_capture(backup) {
        Ok(capture) => capture,
        Err(error) => {
            eprintln!("{error}");
            return 1;
        }
    };
    let blocks = xixei::classic_data_blocks(&capture);
    if blocks.is_empty() {
        eprintln!("Este respaldo no tiene bloques de datos de una MIFARE Classic que escribir.");
        return 1;
    }
    let Some(reader) = reader.or_else(|| xixei::devices().first().map(Into::into)) else {
        eprintln!("No encuentro el XIXEI X7. Conéctalo y, si aparece como disco, aprieta su botón.");
        return 1;
    };
    let target = match xixei::identify(&reader) {
        Ok(Some(target)) => target,
        Ok(None) => {
            eprintln!("No hay una tarjeta sobre el lector.");
            return 1;
        }
        Err(error) => {
            eprintln!("{error}");
            return 1;
        }
    };
    let uid: String = target.uid.iter().map(|byte| format!("{byte:02X}")).collect();
    eprintln!("Se van a reemplazar {} bloques de datos de la tarjeta {} con los de este respaldo.", blocks.len(), view::spaced_hex(&uid));
    eprintln!("No se tocan el bloque 0 ni las claves. No se puede deshacer. Escribe SI para continuar:");
    let mut answer = String::new();
    if std::io::stdin().read_line(&mut answer).is_err() || answer.trim() != "SI" {
        eprintln!("Cancelado; no se escribió nada.");
        return 1;
    }
    match xixei::write_classic(&reader, &blocks, &target.uid) {
        Ok(report) => {
            println!("{}", view::write_summary(&report));
            i32::from(!report.refused.is_empty())
        }
        Err(error) => {
            eprintln!("{error}");
            1
        }
    }
}
