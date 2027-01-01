//! Buffer voor meetwaarden die naar de backend moeten.
//!
//! Elke meting krijgt een oplopend volgnummer (`seq`) en wordt hier
//! bewaard tot de backend ze bevestigd heeft. Valt de verbinding weg,
//! dan blijven de metingen in de buffer staan en worden ze na het
//! herverbinden opnieuw verstuurd.
//!
//! Is de buffer vol, dan wordt de OUDSTE meting weggegooid: de recentste
//! data is het waardevolst.

use core::cell::RefCell;
use core::sync::atomic::{AtomicU32, Ordering};

use defmt::warn;
use embassy_sync::blocking_mutex::{raw::CriticalSectionRawMutex, Mutex};
use embassy_sync::signal::Signal;
use embassy_time::Instant;
use heapless::Deque;

/// Aantal metingen dat bewaard kan worden. Met een meting om de 2 s is
/// dat ongeveer 1 uur zonder verbinding. Elke meting neemt 12 bytes RAM in.
pub const CAPACITY: usize = 1800;

/// Wacht de ESP32 op een bevestiging (`{"type":"ack","seq":N}`) van de
/// backend voor een meting uit de buffer verwijderd wordt?
///
/// - `true`: er gaat geen data verloren, ook niet als de verbinding
///   wegvalt terwijl berichten onderweg zijn. De backend moet dan wel
///   ack's terugsturen en dubbele `seq`-waarden negeren.
/// - `false`: een meting wordt verwijderd zodra ze naar de socket
///   geschreven is. Wat nog in de TCP-buffer zat op het moment dat de
///   verbinding wegvalt, gaat verloren.
pub const ACK_REQUIRED: bool = true;

#[derive(Clone, Copy)]
pub struct Measurement {
    /// Oplopend volgnummer, uniek per opstart (zie `boot_id`).
    pub seq: u32,
    /// Moment van meten, in seconden sinds het opstarten.
    pub taken_at_s: u32,
    pub temperature: u8,
    pub humidity: u8,
}

impl Measurement {
    /// Hoe lang geleden deze meting genomen werd, in seconden.
    pub fn age_s(&self) -> u32 {
        uptime_s().saturating_sub(self.taken_at_s)
    }
}

static BUFFER: Mutex<CriticalSectionRawMutex, RefCell<Deque<Measurement, CAPACITY>>> =
    Mutex::new(RefCell::new(Deque::new()));

/// Wordt gezet telkens er een nieuwe meting bijkomt.
static NEW_DATA: Signal<CriticalSectionRawMutex, ()> = Signal::new();

static NEXT_SEQ: AtomicU32 = AtomicU32::new(1);
static DROPPED: AtomicU32 = AtomicU32::new(0);

fn uptime_s() -> u32 {
    Instant::now().as_secs() as u32
}

/// Voeg een nieuwe meting toe. Blokkeert nooit.
pub fn push(temperature: u8, humidity: u8) {
    let measurement = Measurement {
        seq: NEXT_SEQ.fetch_add(1, Ordering::Relaxed),
        taken_at_s: uptime_s(),
        temperature,
        humidity,
    };

    BUFFER.lock(|buf| {
        let mut buf = buf.borrow_mut();
        if buf.is_full() {
            buf.pop_front();
            let dropped = DROPPED.fetch_add(1, Ordering::Relaxed) + 1;
            warn!("Outbox vol: oudste meting verwijderd (totaal {})", dropped);
        }
        // Kan niet meer falen: er is net plaats gemaakt.
        let _ = buf.push_back(measurement);
    });

    NEW_DATA.signal(());
}

/// De eerste meting die nog niet verstuurd is op de huidige verbinding:
/// de oudste meting met een `seq` groter dan `last_sent`.
pub fn next_after(last_sent: Option<u32>) -> Option<Measurement> {
    BUFFER.lock(|buf| {
        buf.borrow()
            .iter()
            .find(|m| last_sent.is_none_or(|last| m.seq > last))
            .copied()
    })
}

/// Verwijder alle metingen tot en met `seq` (de backend heeft ze ontvangen).
pub fn ack(seq: u32) {
    BUFFER.lock(|buf| {
        let mut buf = buf.borrow_mut();
        while buf.front().is_some_and(|m| m.seq <= seq) {
            buf.pop_front();
        }
    });
}

/// Aantal metingen in de buffer.
pub fn len() -> usize {
    BUFFER.lock(|buf| buf.borrow().len())
}

/// Wacht tot er een nieuwe meting bijkomt.
pub async fn wait_for_data() {
    NEW_DATA.wait().await;
}
