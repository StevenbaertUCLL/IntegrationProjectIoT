use core::ffi::CStr;
use core::fmt::{Debug, Write as _};

use defmt::{info, warn, Debug2Format};

use embassy_futures::select::{select, select4, Either, Either4};

use embassy_net::{
    Stack,
    dns::DnsQueryType,
    tcp::{self, TcpReader, TcpSocket, TcpWriter},
};

use embassy_sync::{
    blocking_mutex::raw::NoopRawMutex,
    signal::Signal,
};

use embassy_time::{
    Duration,
    Timer,
    with_timeout,
};

use embedded_io_async::{
    ErrorType,
    Read,
    Write,
};

use esp_hal::rng::{
    Rng,
    Trng,
};

use edge_ws::{
    FrameType,
    io as ws_io,
};

use mbedtls_rs::{
    AuthMode,
    ClientSessionConfig,
    Session,
    SessionConfig,
    Split,
    Tls,
    TlsVersion,
};

use crate::network::ca::load_ca;
use crate::network::config::{SERVER_HOST, SERVER_HOST_C, SERVER_PORT, USE_TLS};
use crate::network::alarm_outbox::{self, AlarmEvent};
use crate::network::outbox::{self, Measurement, ACK_REQUIRED};
use crate::network::websocket::websocket_handshake;
use crate::state::thresholds::{self, Thresholds, UpdateResult};

/// Hostnaam als C-string voor mbedTLS (SNI + certificaatcontrole).
const SERVER_NAME: &CStr = match CStr::from_bytes_with_nul(SERVER_HOST_C.as_bytes()) {
    Ok(name) => name,
    Err(_) => panic!("SERVER_HOST mag geen null-bytes bevatten"),
};

const DEVICE_ID: &str = "esp32-001";

/// Payload van een ping-frame (max. 125 bytes volgens de RFC), die de
/// ontvangstkant doorgeeft aan de verzendkant om als pong terug te sturen.
type PingPayload = heapless::Vec<u8, 125>;

/// TCP-socket die mbedTLS in een lees- en schrijfhelft kan splitsen,
/// zodat we tegelijk kunnen versturen en ontvangen.
struct SplitTcp<'a>(TcpSocket<'a>);

impl ErrorType for SplitTcp<'_> {
    type Error = tcp::Error;
}

impl Read for SplitTcp<'_> {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, Self::Error> {
        self.0.read(buf).await
    }
}

impl Write for SplitTcp<'_> {
    async fn write(&mut self, buf: &[u8]) -> Result<usize, Self::Error> {
        self.0.write(buf).await
    }

    async fn flush(&mut self) -> Result<(), Self::Error> {
        self.0.flush().await
    }
}

impl Split for SplitTcp<'_> {
    type Read<'b> = TcpReader<'b> where Self: 'b;
    type Write<'b> = TcpWriter<'b> where Self: 'b;

    fn split(&mut self) -> (TcpReader<'_>, TcpWriter<'_>) {
        self.0.split()
    }
}

/// Wacht `retry_secs` en verdubbel de wachttijd (max. 60 s).
async fn backoff(retry_secs: &mut u64) {
    info!("WS: opnieuw proberen over {} s ({} metingen in buffer)", *retry_secs, outbox::len());
    Timer::after_secs(*retry_secs).await;
    *retry_secs = (*retry_secs * 2).min(60);
}

#[embassy_executor::task]
pub async fn ws_task(
    stack: Stack<'static>,
    rng: &'static mut Trng,
) {
    let mut rx_buf = [0u8; 4096];
    let mut tx_buf = [0u8; 4096];

    // TLS wordt slechts één keer geïnitialiseerd, en enkel als het aan staat
    // (zo gebruikt mbedTLS geen heap in plain-modus).
    let tls = if USE_TLS {
        Some(Tls::new(rng).expect("Failed to initialize TLS"))
    } else {
        warn!("WS: TLS staat uit (WS_TLS=false), verbinding is NIET versleuteld");
        None
    };

    // Afzonderlijke RNG voor WebSocket nonce en masking.
    let frame_rng = Rng::new();

    // Willekeurig getal per opstart. `seq` begint na elke reboot opnieuw
    // bij 1; samen met `boot_id` kan de backend metingen uniek herkennen.
    let boot_id = frame_rng.random();

    info!("WS: wachten op netwerk (DHCP)...");
    stack.wait_config_up().await;
    if let Some(cfg) = stack.config_v4() {
        info!("WS: netwerk actief, IP = {}", cfg.address);
    }

    let mut retry_secs = 2u64;

    loop {
        // DNS
        let ip = match stack.dns_query(SERVER_HOST, DnsQueryType::A).await {
            Ok(res) => res.first().copied(),
            Err(e) => {
                warn!("WS: DNS-fout voor {}: {:?}", SERVER_HOST, e);
                None
            }
        };

        let Some(ip) = ip else {
            backoff(&mut retry_secs).await;
            continue;
        };

        info!("WS: {} -> {}", SERVER_HOST, ip);

        // TCP
        let mut socket = TcpSocket::new(
            stack,
            &mut rx_buf,
            &mut tx_buf,
        );

        socket.set_timeout(Some(Duration::from_secs(30)));
        // Detecteer dode verbindingen ook als er niets verstuurd wordt.
        socket.set_keep_alive(Some(Duration::from_secs(10)));
        info!("WS: connect: {} met {}:", ip, SERVER_PORT );
        if let Err(e) = socket.connect((ip, SERVER_PORT)).await {
            warn!("WS: TCP-connect mislukt: {:?}", e);
            backoff(&mut retry_secs).await;
            continue;
        }

        info!("WS: TCP verbonden met {}:{}", ip, SERVER_PORT);

        let ws_connected = match &tls {
            Some(tls) => run_tls(tls, socket, &frame_rng, boot_id).await,
            None => run_plain(socket, &frame_rng, boot_id).await,
        };

        // Na een geslaagde verbinding opnieuw beginnen met korte wachttijd.
        if ws_connected {
            retry_secs = 2;
        }

        // Automatisch opnieuw verbinden. Niet-bevestigde metingen blijven
        // in de outbox en worden na het herverbinden opnieuw verstuurd.
        backoff(&mut retry_secs).await;
    }
}

/// Eén verbinding over TLS (wss://). Geeft `true` terug als de
/// WebSocket-handshake gelukt is.
async fn run_tls(tls: &Tls<'_>, socket: TcpSocket<'_>, rng: &Rng, boot_id: u32) -> bool {
    info!("WS: TLS-handshake starten...");

    let cfg = ClientSessionConfig {
        ca_chain: Some(load_ca()),
        server_name: Some(SERVER_NAME),
        auth_mode: AuthMode::Required,
        skip_hostname_verification: false,
        min_version: TlsVersion::Tls1_2,
        ..ClientSessionConfig::new()
    };
    let session_config = SessionConfig::Client(cfg);

    let mut tls_session = match Session::new(tls.reference(), SplitTcp(socket), &session_config) {
        Ok(session) => session,
        Err(e) => {
            warn!("WS: TLS-sessie aanmaken mislukt: {:?}", Debug2Format(&e));
            return false;
        }
    };

    if let Err(e) = tls_session.connect().await {
        warn!("WS: TLS-handshake mislukt: {:?}", Debug2Format(&e));
        return false;
    }

    // Extra controle
    let verify = tls_session.tls_verification_details();
    if verify != 0 {
        warn!("WS: certificaatcontrole mislukt (flags = {:#x})", verify);
        return false;
    }

    info!("WS: TLS OK, WebSocket-handshake starten...");

    if !open_ws(&mut tls_session, rng).await {
        return false;
    }

    if send_hello(&mut tls_session, rng, boot_id).await.is_ok() {
        // Splits de verbinding: ontvangen en versturen lopen tegelijk.
        match tls_session.split().await {
            Ok((mut reader, mut writer)) => run_ws(&mut reader, &mut writer, rng, boot_id).await,
            Err(e) => warn!("WS: splitsen mislukt: {:?}", Debug2Format(&e)),
        }
    }

    let _ = tls_session.close().await;
    true
}

/// Eén verbinding zonder TLS (ws://). Geeft `true` terug als de
/// WebSocket-handshake gelukt is.
async fn run_plain(mut socket: TcpSocket<'_>, rng: &Rng, boot_id: u32) -> bool {
    if !open_ws(&mut socket, rng).await {
        return false;
    }

    if send_hello(&mut socket, rng, boot_id).await.is_ok() {
        let (mut reader, mut writer) = socket.split();
        run_ws(&mut reader, &mut writer, rng, boot_id).await;
    }

    socket.close();
    // Even de kans geven om de FIN te versturen, zonder te blijven hangen.
    let _ = with_timeout(Duration::from_secs(2), socket.flush()).await;
    true
}

/// WebSocket-handshake (HTTP Upgrade) over een al geopende verbinding.
async fn open_ws<S>(stream: &mut S, rng: &Rng) -> bool
where
    S: Read + Write,
{
    if websocket_handshake(stream, rng).await.is_err() {
        warn!("WS: WebSocket-handshake mislukt");
        return false;
    }

    let scheme = if USE_TLS { "wss" } else { "ws" };
    info!(
        "WS: verbonden met {}://{}:{} ({} metingen in buffer)",
        scheme,
        SERVER_HOST,
        SERVER_PORT,
        outbox::len()
    );
    true
}

/// Eerste bericht naar de backend, met de huidige drempelwaarden.
async fn send_hello<S>(stream: &mut S, rng: &Rng, boot_id: u32) -> Result<(), ()>
where
    S: Write,
    S::Error: Debug,
{
    let hello = config_json("hello", boot_id, None);
    ws_io::send(&mut *stream, FrameType::Text(false), Some(rng.random()), hello.as_bytes())
        .await
        .map_err(|e| warn!("WS: hello versturen mislukt: {:?}", Debug2Format(&e)))
}

/// Ontvangt en verstuurt tegelijk tot de verbinding wegvalt of de server
/// sluit.
async fn run_ws<R, W>(reader: &mut R, writer: &mut W, rng: &Rng, boot_id: u32)
where
    R: Read,
    R::Error: Debug,
    W: Write,
    W::Error: Debug,
{
    let pong_request: Signal<NoopRawMutex, PingPayload> = Signal::new();

    let end = select(
        recv_loop(reader, &pong_request),
        send_loop(writer, rng, &pong_request, boot_id),
    )
    .await;

    // De server wil sluiten: stuur de statuscode terug (RFC 6455).
    if let Either::First(RecvEnd::Closed(code, len)) = end {
        let _ = ws_io::send(&mut *writer, FrameType::Close, Some(rng.random()), &code[..len]).await;
    }
}

/// Waarom de ontvangstlus stopte.
enum RecvEnd {
    /// De server stuurde een Close-frame (met statuscode van `len` bytes).
    Closed([u8; 2], usize),
    /// Fout of verbroken verbinding.
    Error,
}

/// Ontvangt frames van de backend: verwerkt ack's en config-berichten,
/// beantwoordt pings (via `pong_request`) en stopt bij Close of een fout.
async fn recv_loop<R>(
    reader: &mut R,
    pong_request: &Signal<NoopRawMutex, PingPayload>,
) -> RecvEnd
where
    R: Read,
    R::Error: Debug,
{
    let mut frame_buf = [0u8; 1024];

    loop {
        let (frame_type, len) = match ws_io::recv(&mut *reader, &mut frame_buf).await {
            Ok(result) => result,
            Err(e) => {
                warn!("WS: ontvangen mislukt: {:?}", Debug2Format(&e));
                return RecvEnd::Error;
            }
        };

        let payload = &frame_buf[..len];

        match frame_type {
            FrameType::Text(false) => match core::str::from_utf8(payload) {
                Ok(text) => handle_text(text),
                Err(_) => warn!("WS: ongeldige UTF-8 in tekstframe"),
            },

            FrameType::Binary(false) => {
                info!("WS: binair bericht ontvangen ({} bytes)", len);
            }

            FrameType::Ping => {
                if let Ok(data) = PingPayload::from_slice(payload) {
                    pong_request.signal(data);
                }
            }

            FrameType::Pong => {}

            FrameType::Close => {
                info!("WS: server sloot de verbinding");
                let mut code = [0u8; 2];
                let code_len = len.min(2);
                code[..code_len].copy_from_slice(&payload[..code_len]);
                return RecvEnd::Closed(code, code_len);
            }

            _ => {
                warn!("WS: gefragmenteerd frame, verbinding sluiten");
                return RecvEnd::Error;
            }
        }
    }
}

/// Verstuurt metingen uit de outbox (oudste eerst), pongs en
/// config-bevestigingen. Keert enkel terug bij een schrijffout.
async fn send_loop<W>(
    writer: &mut W,
    rng: &Rng,
    pong_request: &Signal<NoopRawMutex, PingPayload>,
    boot_id: u32,
) where
    W: Write,
    W::Error: Debug,
{
    // Laatste `seq` die op DEZE verbinding verstuurd is. Bij een nieuwe
    // verbinding begint dit opnieuw, zodat alles wat nog niet bevestigd
    // is opnieuw verstuurd wordt.
    let mut last_sent: Option<u32> = None;
    // Idem voor alarm-events (eigen volgnummers).
    let mut last_alarm_sent: Option<u32> = None;

    loop {
        // Pong en config-antwoord hebben voorrang, ook als er een grote
        // achterstand aan metingen is.
        if let Some(data) = pong_request.try_take() {
            if send_frame(writer, rng, FrameType::Pong, &data).await.is_err() {
                return;
            }
        }
        if let Ok(result) = thresholds::RESULTS.try_receive() {
            let json = config_json("config", boot_id, Some(result));
            if send_frame(writer, rng, FrameType::Text(false), json.as_bytes()).await.is_err() {
                return;
            }
        }

        // Alarmen gaan vóór metingen: ze zijn zeldzaam maar belangrijk.
        if let Some(event) = alarm_outbox::next_after(last_alarm_sent) {
            let json = alarm_json(&event, boot_id);
            if send_frame(writer, rng, FrameType::Text(false), json.as_bytes()).await.is_err() {
                return;
            }
            last_alarm_sent = Some(event.seq);
            if !ACK_REQUIRED {
                alarm_outbox::ack(event.seq);
            }
            continue;
        }

        if let Some(measurement) = outbox::next_after(last_sent) {
            let json = measurement_json(&measurement, boot_id);

            if send_frame(writer, rng, FrameType::Text(false), json.as_bytes())
                .await
                .is_err()
            {
                return;
            }

            last_sent = Some(measurement.seq);

            if !ACK_REQUIRED {
                outbox::ack(measurement.seq);
            }
            continue;
        }

        // Niets meer te versturen: wacht op een nieuwe meting, een ping,
        // het resultaat van een config-wijziging of een alarm-event.
        match select4(
            outbox::wait_for_data(),
            pong_request.wait(),
            thresholds::RESULTS.receive(),
            alarm_outbox::wait_for_data(),
        )
        .await
        {
            Either4::First(()) | Either4::Fourth(()) => {}
            Either4::Second(data) => {
                if send_frame(writer, rng, FrameType::Pong, &data).await.is_err() {
                    return;
                }
            }
            Either4::Third(result) => {
                let json = config_json("config", boot_id, Some(result));
                if send_frame(writer, rng, FrameType::Text(false), json.as_bytes()).await.is_err() {
                    return;
                }
            }
        }
    }
}

async fn send_frame<W>(writer: &mut W, rng: &Rng, frame_type: FrameType, data: &[u8]) -> Result<(), ()>
where
    W: Write,
    W::Error: Debug,
{
    ws_io::send(&mut *writer, frame_type, Some(rng.random()), data)
        .await
        .map_err(|e| warn!("WS: versturen mislukt: {:?}", Debug2Format(&e)))
}

fn measurement_json(measurement: &Measurement, boot_id: u32) -> heapless::String<160> {
    let mut json = heapless::String::new();
    // 160 bytes is ruim voldoende voor de langst mogelijke waarden.
    let _ = write!(
        json,
        r#"{{"type":"measurement","device_id":"{}","boot_id":{},"seq":{},"temperature":{},"humidity":{},"age_s":{}}}"#,
        DEVICE_ID,
        boot_id,
        measurement.seq,
        measurement.temperature,
        measurement.humidity,
        measurement.age_s(),
    );
    json
}

fn alarm_json(event: &AlarmEvent, boot_id: u32) -> heapless::String<192> {
    let mut json = heapless::String::new();
    // 192 bytes is ruim voldoende voor de langst mogelijke waarden.
    let _ = write!(
        json,
        r#"{{"type":"alarm","device_id":"{}","boot_id":{},"seq":{},"state":"{}","cause":"{}","temperature":{},"humidity":{},"age_s":{}}}"#,
        DEVICE_ID,
        boot_id,
        event.seq,
        event.kind.as_str(),
        event.cause.as_str(),
        event.temperature,
        event.humidity,
        event.age_s(),
    );
    json
}

/// Bericht van de backend. Onbekende velden worden genegeerd.
///
/// - `{"type":"ack","seq":42}`
/// - `{"type":"alarm_ack","seq":3}`
/// - `{"type":"config","temp_led_threshold":27,"humidity_low":50,"humidity_high":75}`
///   (elk veld is optioneel; ontbrekende velden behouden hun huidige waarde)
#[derive(serde::Deserialize)]
struct Incoming<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    seq: Option<u32>,
    // i32 i.p.v. u8: zo kunnen we ook -1 of 300 netjes weigeren met een
    // duidelijke foutmelding, in plaats van een JSON-parsefout.
    temp_led_threshold: Option<i32>,
    humidity_low: Option<i32>,
    humidity_high: Option<i32>,
}

fn handle_text(text: &str) {
    let Ok((msg, _)) = serde_json_core::from_str::<Incoming>(text) else {
        info!("WS: ontvangen (geen herkend bericht): {}", text);
        return;
    };

    match msg.kind {
        "ack" => match msg.seq {
            Some(seq) => outbox::ack(seq),
            None => warn!("WS: ack zonder seq"),
        },

        "alarm_ack" => match msg.seq {
            Some(seq) => alarm_outbox::ack(seq),
            None => warn!("WS: alarm_ack zonder seq"),
        },

        "config" => {
            // Bij succes volgt de bevestiging pas na het opslaan in flash
            // (zie `thresholds::save_task`).
            if let Err(reason) = apply_config(&msg) {
                warn!("WS: config geweigerd: {}", reason);
                thresholds::report(UpdateResult::Rejected(reason));
            }
        }

        other => info!("WS: onbekend berichttype '{}'", other),
    }
}

fn apply_config(msg: &Incoming) -> Result<(), &'static str> {
    fn field(value: Option<i32>, current: u8) -> Result<u8, &'static str> {
        match value {
            None => Ok(current),
            Some(v) => u8::try_from(v).map_err(|_| "waarde buiten bereik"),
        }
    }

    let current = thresholds::current();
    let new = Thresholds {
        temp_led: field(msg.temp_led_threshold, current.temp_led)?,
        humidity_low: field(msg.humidity_low, current.humidity_low)?,
        humidity_high: field(msg.humidity_high, current.humidity_high)?,
    };
    thresholds::update(new)
}

/// JSON met de huidige drempelwaarden. `result` = `Some(..)` voegt
/// `accepted`, `saved` en bij een probleem `error` toe, als antwoord op een
/// config-bericht.
fn config_json(kind: &str, boot_id: u32, result: Option<UpdateResult>) -> heapless::String<256> {
    let t = thresholds::current();
    let mut json = heapless::String::new();

    let _ = write!(
        json,
        r#"{{"type":"{}","device_id":"{}","boot_id":{},"temp_led_threshold":{},"humidity_low":{},"humidity_high":{}"#,
        kind, DEVICE_ID, boot_id, t.temp_led, t.humidity_low, t.humidity_high,
    );
    match result {
        Some(UpdateResult::Saved) => {
            let _ = json.push_str(r#","accepted":true,"saved":true"#);
        }
        Some(UpdateResult::NotSaved) => {
            let _ = json.push_str(
                r#","accepted":true,"saved":false,"error":"opslaan in flash mislukt""#,
            );
        }
        Some(UpdateResult::Rejected(reason)) => {
            let _ = write!(json, r#","accepted":false,"saved":false,"error":"{}""#, reason);
        }
        None => {}
    }
    let _ = json.push('}');
    json
}
