//! Klein, vast record in de NVS-partitie van de flash.
//!
//! Alle flash-toegang zit in dit bestand. Stap je later over naar
//! `esp_hal::flash` (esp-hal 1.3+), dan moet enkel dit bestand aangepast
//! worden.
//!
//! Let op: het record staat aan het begin van de `nvs`-partitie en
//! overschrijft dus het NVS-formaat van ESP-IDF. Dat is geen probleem
//! zolang niets anders in dit project NVS gebruikt.

use core::sync::atomic::{AtomicU32, Ordering};

use defmt::{info, warn, Debug2Format};
use embedded_storage::{ReadStorage, Storage};
use esp_bootloader_esp_idf::partitions::{
    self, DataPartitionSubType, PartitionType, PARTITION_TABLE_MAX_LEN,
};
use esp_storage::FlashStorage;

/// Grootte van het record in bytes.
pub const RECORD_LEN: usize = 12;

/// Magische bytes + versie: herkent een geldig record. Verander de
/// laatste byte als het formaat ooit wijzigt.
const MAGIC: [u8; 4] = *b"THR1";

/// Offset van de NVS-partitie; 0 = (nog) niet gevonden.
static NVS_OFFSET: AtomicU32 = AtomicU32::new(0);

/// Zoek de NVS-partitie in de partitietabel. Eén keer oproepen bij het
/// opstarten, vóór `read`/`write`.
#[allow(clippy::large_stack_frames, reason = "eenmalige buffer voor de partitietabel")]
pub fn init(flash: &mut FlashStorage<'_>) {
    let mut table_buf = [0u8; PARTITION_TABLE_MAX_LEN];

    let table = match partitions::read_partition_table(flash, &mut table_buf) {
        Ok(table) => table,
        Err(e) => {
            warn!("Flash: partitietabel lezen mislukt: {:?}", Debug2Format(&e));
            return;
        }
    };

    match table.find_partition(PartitionType::Data(DataPartitionSubType::Nvs)) {
        Ok(Some(nvs)) => {
            info!("Flash: NVS-partitie op {:#x} ({} bytes)", nvs.offset(), nvs.len());
            NVS_OFFSET.store(nvs.offset(), Ordering::Relaxed);
        }
        _ => warn!("Flash: geen NVS-partitie gevonden, instellingen worden niet bewaard"),
    }
}

/// Lees de 4 data-bytes van het record. `None` als er geen geldig
/// record is (eerste keer opstarten, gewiste flash, corrupte data).
pub fn read(flash: &mut FlashStorage<'_>) -> Option<[u8; 4]> {
    let offset = nvs_offset()?;
    let mut record = [0u8; RECORD_LEN];

    if let Err(e) = flash.read(offset, &mut record) {
        warn!("Flash: lezen mislukt: {:?}", Debug2Format(&e));
        return None;
    }

    if record[..4] != MAGIC {
        return None;
    }
    let stored_checksum = u32::from_le_bytes([record[8], record[9], record[10], record[11]]);
    if stored_checksum != checksum(&record[..8]) {
        warn!("Flash: record beschadigd (checksum klopt niet)");
        return None;
    }

    Some([record[4], record[5], record[6], record[7]])
}

/// Schrijf de 4 data-bytes. Blokkeert enkele tientallen ms (sector wissen).
pub fn write(flash: &mut FlashStorage<'_>, data: [u8; 4]) -> Result<(), ()> {
    let offset = nvs_offset().ok_or(())?;

    let mut record = [0u8; RECORD_LEN];
    record[..4].copy_from_slice(&MAGIC);
    record[4..8].copy_from_slice(&data);
    let sum = checksum(&record[..8]);
    record[8..].copy_from_slice(&sum.to_le_bytes());

    // `Storage::write` wist de sector zelf indien nodig (read-modify-write).
    flash.write(offset, &record).map_err(|e| {
        warn!("Flash: schrijven mislukt: {:?}", Debug2Format(&e));
    })
}

fn nvs_offset() -> Option<u32> {
    match NVS_OFFSET.load(Ordering::Relaxed) {
        0 => None,
        offset => Some(offset),
    }
}

/// FNV-1a, 32 bit: eenvoudig en ruim voldoende om corrupte data te herkennen.
fn checksum(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5u32, |hash, &b| {
        (hash ^ b as u32).wrapping_mul(0x0100_0193)
    })
}
