//! Centrale netwerkconfiguratie.
//!
//! Wifi-gegevens, server-host, poort en TLS worden tijdens het compileren
//! uit `.env` (of de shell) gelezen door `build.rs`, zodat ze niet in de
//! broncode staan. Zie `.env.example`.

/// SSID van het wifi-netwerk.
pub const WIFI_SSID: &str = env!("WIFI_SSID");

/// Wachtwoord van het wifi-netwerk.
pub const WIFI_PASSWORD: &str = env!("WIFI_PASSWORD");

/// Hostnaam van de backend (zonder https:// en zonder pad),
/// bv. "api.mijnproject.be". Wordt gebruikt voor DNS, TLS (SNI +
/// certificaatcontrole) en de HTTP `Host`-header.
pub const SERVER_HOST: &str = env!("SERVER_HOST");

/// Dezelfde hostnaam, null-terminated voor mbedTLS.
pub const SERVER_HOST_C: &str = concat!(env!("SERVER_HOST"), "\0");

/// `true` = wss:// (TLS met certificaatcontrole via `ca.pem`),
/// `false` = plain ws://. Instelbaar met `WS_TLS` (standaard `true`).
pub const USE_TLS: bool = matches!(env!("WS_TLS").as_bytes(), b"true");

/// TCP-poort van de backend. Instelbaar met `SERVER_PORT`
/// (standaard 443 met TLS, 3000 zonder).
pub const SERVER_PORT: u16 = parse_u16(env!("SERVER_PORT"));

/// Standaardpoort van het schema: dan hoort de poort niet in de `Host`-header.
pub const DEFAULT_PORT: u16 = if USE_TLS { 443 } else { 80 };

/// server token dat gebruikt wordt om de backend mee te verifieren
pub const SERVER_TOKEN: &str = env!("SERVER_TOKEN");

/// device token dat met elke verzoek wordt mee gestuurd
pub const DEVICE_TOKEN: &str = env!("DEVICE_TOKEN");

/// `build.rs` heeft de waarde al gecontroleerd; dit zet ze enkel om.
const fn parse_u16(s: &str) -> u16 {
    let bytes = s.as_bytes();
    let mut value: u32 = 0;
    let mut i = 0;
    while i < bytes.len() {
        let digit = bytes[i].wrapping_sub(b'0');
        assert!(digit < 10, "SERVER_PORT is geen getal");
        value = value * 10 + digit as u32;
        assert!(value <= u16::MAX as u32, "SERVER_PORT is te groot");
        i += 1;
    }
    assert!(!bytes.is_empty(), "SERVER_PORT is leeg");
    value as u16
}

/// Pad van het WebSocket-endpoint op de backend.
pub const WS_PATH: &str = "/ws";
