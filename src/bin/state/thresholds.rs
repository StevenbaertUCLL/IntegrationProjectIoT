//! Drempelwaarden voor LED en ventilator, aanpasbaar vanaf de backend
//! en bewaard in flash zodat ze een reset overleven.

use core::sync::atomic::{AtomicU8, Ordering};

use defmt::{info, warn, Format};
use embassy_sync::{
    blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel, signal::Signal,
};
use embassy_time::Timer;
use esp_storage::FlashStorage;

use crate::state::flash_store;

#[derive(Clone, Copy, PartialEq, Eq, Format)]
pub struct Thresholds {
    /// Boven deze temperatuur (°C) gaat de rode LED aan.
    pub temp_led: u8,
    /// Boven deze vochtigheid (%) draait de ventilator op 50 %.
    pub humidity_low: u8,
    /// Vanaf deze vochtigheid (%) draait de ventilator op 100 %.
    pub humidity_high: u8,
}

impl Thresholds {
    /// Waarden die gebruikt worden zolang er niets in flash staat.
    pub const DEFAULT: Self = Self {
        temp_led: 25,
        humidity_low: 55,
        humidity_high: 70,
    };

    /// Controleer of de waarden zinvol zijn (bereik van de DHT11:
    /// 0–50 °C en 20–90 %).
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.temp_led > 50 {
            Err("temp_led_threshold moet tussen 0 en 50 liggen")
        } else if self.humidity_high > 100 {
            Err("humidity_high moet tussen 0 en 100 liggen")
        } else if self.humidity_low >= self.humidity_high {
            Err("humidity_low moet kleiner zijn dan humidity_high")
        } else {
            Ok(())
        }
    }

    fn to_bytes(self) -> [u8; 4] {
        [self.temp_led, self.humidity_low, self.humidity_high, 0]
    }

    fn from_bytes(bytes: [u8; 4]) -> Self {
        Self {
            temp_led: bytes[0],
            humidity_low: bytes[1],
            humidity_high: bytes[2],
        }
    }
}

// Losse atomics: lezen kan overal zonder lock (ook in de main-loop).
static TEMP_LED: AtomicU8 = AtomicU8::new(Thresholds::DEFAULT.temp_led);
static HUMIDITY_LOW: AtomicU8 = AtomicU8::new(Thresholds::DEFAULT.humidity_low);
static HUMIDITY_HIGH: AtomicU8 = AtomicU8::new(Thresholds::DEFAULT.humidity_high);

/// Gezet wanneer er een geldige config ontvangen is die naar flash moet.
static SAVE_REQUEST: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// Resultaat van een config-wijziging, te melden aan de backend.
#[derive(Clone, Copy, PartialEq, Eq, Format)]
pub enum UpdateResult {
    /// Toegepast en teruggelezen uit flash: overleeft een reset.
    Saved,
    /// Wel actief, maar opslaan mislukte: verloren na een reset.
    NotSaved,
    /// Geweigerd; de oude waarden blijven gelden.
    Rejected(&'static str),
}

/// Resultaten die nog naar de backend moeten. Statisch, zodat een resultaat
/// blijft wachten als de verbinding wegvalt tijdens het opslaan.
pub static RESULTS: Channel<CriticalSectionRawMutex, UpdateResult, 4> = Channel::new();

/// Zet een resultaat klaar voor de backend. Blokkeert nooit.
pub fn report(result: UpdateResult) {
    if RESULTS.try_send(result).is_err() {
        warn!("Te veel wachtende config-resultaten, niet gemeld: {}", result);
    }
}

/// De huidige drempelwaarden.
pub fn current() -> Thresholds {
    Thresholds {
        temp_led: TEMP_LED.load(Ordering::Relaxed),
        humidity_low: HUMIDITY_LOW.load(Ordering::Relaxed),
        humidity_high: HUMIDITY_HIGH.load(Ordering::Relaxed),
    }
}

fn set_current(t: Thresholds) {
    TEMP_LED.store(t.temp_led, Ordering::Relaxed);
    HUMIDITY_LOW.store(t.humidity_low, Ordering::Relaxed);
    HUMIDITY_HIGH.store(t.humidity_high, Ordering::Relaxed);
}

/// Nieuwe waarden toepassen (meteen actief) en laten opslaan in flash.
/// Bij `Ok` meldt `save_task` het resultaat zodra het opslaan klaar is.
pub fn update(new: Thresholds) -> Result<(), &'static str> {
    new.validate()?;

    if new != current() {
        set_current(new);
        info!("Drempels gewijzigd: {}", new);
    }
    // Ook bij ongewijzigde waarden, zodat de backend altijd antwoord krijgt.
    SAVE_REQUEST.signal(());
    Ok(())
}

/// Bij het opstarten: zoek de NVS-partitie en laad de bewaarde waarden.
pub fn load(flash: &mut FlashStorage<'_>) {
    flash_store::init(flash);

    match flash_store::read(flash).map(Thresholds::from_bytes) {
        Some(stored) if stored.validate().is_ok() => {
            set_current(stored);
            info!("Drempels geladen uit flash: {}", stored);
        }
        Some(_) => warn!("Ongeldige drempels in flash, standaardwaarden gebruikt"),
        None => info!("Geen drempels in flash, standaardwaarden gebruikt"),
    }
}

/// Schrijft gewijzigde drempels naar flash en meldt het resultaat.
#[embassy_executor::task]
pub async fn save_task(mut flash: FlashStorage<'static>) {
    loop {
        SAVE_REQUEST.wait().await;

        // Even wachten: meerdere wijzigingen kort na elkaar geven zo maar
        // één schrijfactie (spaart de flash, ~100 000 wiscycli per sector)
        // en één bevestiging, met de laatste waarden.
        Timer::after_secs(1).await;
        let to_save = current();

        let bytes = to_save.to_bytes();

        // Alleen schrijven als het nog niet zo in flash staat, en daarna
        // teruglezen om zeker te zijn dat het echt bewaard is.
        let saved = flash_store::read(&mut flash) == Some(bytes)
            || (flash_store::write(&mut flash, bytes).is_ok()
                && flash_store::read(&mut flash) == Some(bytes));

        if saved {
            info!("Drempels opgeslagen in flash: {}", to_save);
            report(UpdateResult::Saved);
        } else {
            warn!("Drempels actief, maar niet opgeslagen in flash: {}", to_save);
            report(UpdateResult::NotSaved);
        }
    }
}
