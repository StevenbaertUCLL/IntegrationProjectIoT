fn main() {
    load_dotenv();
    linker_be_nice();
    println!("cargo:rustc-link-arg=-Tdefmt.x");
    // make sure linkall.x is the last linker script (otherwise might cause problems with flip-link)
    println!("cargo:rustc-link-arg=-Tlinkall.x");
}

/// Leest `.env` en geeft de waarden door aan de compiler, zodat
/// `env!("WIFI_SSID")` enz. in de firmware werken. Variabelen die al in
/// de shell gezet zijn, krijgen voorrang op `.env`.
fn load_dotenv() {
    const KEYS: [&str; 7] = ["WIFI_SSID", "WIFI_PASSWORD", "SERVER_HOST", "WS_TLS", "SERVER_PORT", "DEVICE_TOKEN", "SERVER_TOKEN"];

    println!("cargo:rerun-if-changed=.env");
    for key in KEYS {
        println!("cargo:rerun-if-env-changed={key}");
    }

    // Waarden uit .env; variabelen uit de shell krijgen voorrang.
    let mut from_file = std::collections::HashMap::new();
    if let Ok(iter) = dotenvy::from_filename_iter(".env") {
        for item in iter {
            let (key, value) = item.expect("Ongeldige regel in .env");
            if KEYS.contains(&key.as_str()) {
                from_file.insert(key, value);
            }
        }
    }
    let get = |key: &str| std::env::var(key).ok().or_else(|| from_file.get(key).cloned());

    for key in ["WIFI_SSID", "WIFI_PASSWORD", "SERVER_HOST", "SERVER_TOKEN", "DEVICE_TOKEN"] {
        if std::env::var_os(key).is_none()
            && let Some(value) = from_file.get(key)
        {
            println!("cargo:rustc-env={key}={value}");
        }
    }

    // WS_TLS en SERVER_PORT zijn optioneel: altijd een (gecontroleerde)
    // waarde doorgeven, zodat `env!()` in de firmware altijd werkt.
    let tls = match get("WS_TLS").as_deref().map(str::trim) {
        None | Some("true") => true,
        Some("false") => false,
        Some(other) => panic!("WS_TLS moet true of false zijn, niet '{other}'"),
    };
    let port = match get("SERVER_PORT") {
        Some(port) => port
            .trim()
            .parse::<u16>()
            .unwrap_or_else(|_| panic!("SERVER_PORT is geen geldige poort: '{port}'")),
        None if tls => 443,
        None => 3000,
    };
    println!("cargo:rustc-env=WS_TLS={tls}");
    println!("cargo:rustc-env=SERVER_PORT={port}");
}

fn linker_be_nice() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() > 1 {
        let kind = &args[1];
        let what = &args[2];

        match kind.as_str() {
            "undefined-symbol" => match what.as_str() {
                what if what.starts_with("_defmt_") => {
                    eprintln!();
                    eprintln!(
                        "💡 `defmt` not found - make sure `defmt.x` is added as a linker script and you have included `use defmt_rtt as _;`"
                    );
                    eprintln!();
                }
                "_stack_start" => {
                    eprintln!();
                    eprintln!("💡 Is the linker script `linkall.x` missing?");
                    eprintln!();
                }
                what if what.starts_with("esp_rtos_") => {
                    eprintln!();
                    eprintln!(
                        "💡 `esp-radio` has no scheduler enabled. Make sure you have initialized `esp-rtos` or provided an external scheduler."
                    );
                    eprintln!();
                }
                "embedded_test_linker_file_not_added_to_rustflags" => {
                    eprintln!();
                    eprintln!(
                        "💡 `embedded-test` not found - make sure `embedded-test.x` is added as a linker script for tests"
                    );
                    eprintln!();
                }
                "free"
                | "malloc"
                | "calloc"
                | "get_free_internal_heap_size"
                | "malloc_internal"
                | "realloc_internal"
                | "calloc_internal"
                | "free_internal" => {
                    eprintln!();
                    eprintln!(
                        "💡 Did you forget the `esp-alloc` dependency or didn't enable the `compat` feature on it?"
                    );
                    eprintln!();
                }
                _ => (),
            },
            _ => {
                std::process::exit(1);
            }
        }

        std::process::exit(0);
    }

    println!(
        "cargo:rustc-link-arg=-Wl,--error-handling-script={}",
        std::env::current_exe().unwrap().display()
    );
}
