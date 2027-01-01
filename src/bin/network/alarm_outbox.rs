//! Buffer voor alarm-events die naar de backend moeten.
//!
//! Werkt zoals `outbox` voor metingen: elk event krijgt een eigen oplopend
//! volgnummer (`seq`, los van dat van de metingen) en blijft bewaard tot de
//! backend het bevestigd heeft met `{"type":"alarm_ack","seq":N}`. Na een
//! nieuwe verbinding wordt alles zonder ack opnieuw verstuurd.
//!
//! Er wordt enkel een event toegevoegd bij een overgang van het alarm
//! (aan, uitgezet met de knop, vanzelf weer normaal), dus een kleine buffer
//! volstaat. Is ze toch vol, dan valt het OUDSTE event weg.

use core::cell::RefCell;
use core::sync::atomic::{AtomicU32, Ordering};

use defmt::{info, warn, Format};
use embassy_sync::blocking_mutex::{raw::CriticalSectionRawMutex, Mutex};
use embassy_sync::signal::Signal;
use embassy_time::Instant;
use heapless::Deque;

/// Aantal alarm-events dat bewaard kan worden. Elk event neemt 12 bytes RAM in.
pub const CAPACITY: usize = 32;

/// Wat er met het alarm gebeurde.
#[derive(Clone, Copy, PartialEq, Eq, Format)]
pub enum AlarmKind {
    /// Een waarde ging boven de drempel: het alarm gaat aan.
    Active,
    /// Iemand drukte op de knop om het alarm uit te zetten.
    Dismissed,
    /// De waarden zakten vanzelf weer onder de drempel.
    Cleared,
}

impl AlarmKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Dismissed => "dismissed",
            Self::Cleared => "cleared",
        }
    }
}

/// Welke waarde(n) het alarm veroorzaakten.
#[derive(Clone, Copy, PartialEq, Eq, Format)]
#[repr(u8)]
pub enum AlarmCause {
    Temperature = 0,
    Humidity = 1,
    Both = 2,
}

impl AlarmCause {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Temperature => "temperature",
            Self::Humidity => "humidity",
            Self::Both => "both",
        }
    }

    pub const fn to_u8(self) -> u8 {
        self as u8
    }

    pub const fn from_u8(value: u8) -> Self {
        match value {
            0 => Self::Temperature,
            1 => Self::Humidity,
            _ => Self::Both,
        }
    }
}

#[derive(Clone, Copy)]
pub struct AlarmEvent {
    /// Oplopend volgnummer, uniek per opstart (zie `boot_id`).
    pub seq: u32,
    /// Moment van het event, in seconden sinds het opstarten.
    pub taken_at_s: u32,
    pub kind: AlarmKind,
    pub cause: AlarmCause,
    pub temperature: u8,
    pub humidity: u8,
}

impl AlarmEvent {
    /// Hoe lang geleden dit event plaatsvond, in seconden.
    pub fn age_s(&self) -> u32 {
        uptime_s().saturating_sub(self.taken_at_s)
    }
}

static BUFFER: Mutex<CriticalSectionRawMutex, RefCell<Deque<AlarmEvent, CAPACITY>>> =
    Mutex::new(RefCell::new(Deque::new()));

/// Wordt gezet telkens er een nieuw event bijkomt.
static NEW_DATA: Signal<CriticalSectionRawMutex, ()> = Signal::new();

static NEXT_SEQ: AtomicU32 = AtomicU32::new(1);

fn uptime_s() -> u32 {
    Instant::now().as_secs() as u32
}

/// Voeg een nieuw alarm-event toe. Blokkeert nooit.
pub fn push(kind: AlarmKind, cause: AlarmCause, temperature: u8, humidity: u8) {
    let event = AlarmEvent {
        seq: NEXT_SEQ.fetch_add(1, Ordering::Relaxed),
        taken_at_s: uptime_s(),
        kind,
        cause,
        temperature,
        humidity,
    };
    info!("Alarm {} ({}): {} C, {} % test", kind, cause, temperature, humidity);

    BUFFER.lock(|buf| {
        let mut buf = buf.borrow_mut();
        if buf.is_full() {
            buf.pop_front();
            warn!("Alarm-outbox vol: oudste event verwijderd");
        }
        // Kan niet meer falen: er is net plaats gemaakt.
        let _ = buf.push_back(event);
    });

    NEW_DATA.signal(());
}

/// Het oudste event met een `seq` groter dan `last_sent`.
pub fn next_after(last_sent: Option<u32>) -> Option<AlarmEvent> {
    BUFFER.lock(|buf| {
        buf.borrow()
            .iter()
            .find(|e| last_sent.is_none_or(|last| e.seq > last))
            .copied()
    })
}

/// Verwijder alle events tot en met `seq` (de backend heeft ze ontvangen).
pub fn ack(seq: u32) {
    BUFFER.lock(|buf| {
        let mut buf = buf.borrow_mut();
        while buf.front().is_some_and(|e| e.seq <= seq) {
            buf.pop_front();
        }
    });
}

/// Wacht tot er een nieuw event bijkomt.
pub async fn wait_for_data() {
    NEW_DATA.wait().await;
}
