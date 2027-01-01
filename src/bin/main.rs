#![no_std]
#![no_main]
#![deny(
    clippy::mem_forget,
    reason = "mem::forget is generally not safe to do with esp_hal types, especially those \
    holding buffers for the duration of a data transfer."
)]
#![deny(clippy::large_stack_frames)]

mod validation;
mod sensor;
mod state;
mod types;
mod network;

use defmt::{info, error, Debug2Format};
use embassy_executor::Spawner;
use embassy_time::{Duration, Timer};
use embedded_dht_rs::SensorReading;
use esp_hal::clock::CpuClock;
use esp_hal::gpio::{Input, InputConfig, Level, Output, OutputConfig, Pull};
use embassy_futures::select::{select, Either};
use embassy_time::{Ticker};
use embassy_net::{Config as NetConfig, StackResources};
use esp_hal::rng::{Trng, TrngSource, Rng};
use esp_radio::wifi::{ControllerConfig, CountryInfo};
use static_cell::StaticCell;

use esp_hal::i2c::{master::{Config, I2c}};
use esp_hal::timer::timg::TimerGroup;
use esp_println as _;

use crate::network::network::{network_task, wifi_task};
use crate::network::ws::ws_task;
use crate::sensor::oled;
use crate::sensor::ventilator;
use crate::sensor::temperature_sensor::CHANNEL;
use crate::validation::climate;

extern crate alloc;

const BLINK_PERIOD_MS: u64 = 500;

#[panic_handler]
fn panic(panic_info: &core::panic::PanicInfo) -> ! {
    error!("{}", panic_info);
    loop {}
}

esp_bootloader_esp_idf::esp_app_desc!();

#[allow(
    clippy::large_stack_frames,
    reason = "it's not unusual to allocate larger buffers etc. in main"
)]
#[esp_rtos::main]
async fn main(spawner: Spawner) -> ! {
    let config = esp_hal::Config::default().with_cpu_clock(CpuClock::max());
    let peripherals = esp_hal::init(config);

    esp_alloc::heap_allocator!(#[esp_hal::ram(reclaimed)] size: 98768);

    let timg0 = TimerGroup::new(peripherals.TIMG0);
    let sw_interrupt =
        esp_hal::interrupt::software::SoftwareInterruptControl::new(peripherals.SW_INTERRUPT);
    esp_rtos::start(timg0.timer0, sw_interrupt.software_interrupt0);

    info!("Embassy initialized!");

    let (ledc, fan_timer) = ventilator::init_timer_fan(peripherals.LEDC);
    let mut fan = ventilator::init_fan(&ledc, &fan_timer, peripherals.GPIO32);
    let dht11_pin = sensor::temperature_sensor::init_pin(peripherals.GPIO18);
    let mut red_led = Output::new(peripherals.GPIO19, Level::Low, OutputConfig::default());
    let button = Input::new(peripherals.GPIO15, InputConfig::default().with_pull(Pull::Up));

    // Drempelwaarden uit flash laden (vóór wifi en sensoren starten).
    let mut flash = esp_storage::FlashStorage::new(peripherals.FLASH);
    state::thresholds::load(&mut flash);
    match state::thresholds::save_task(flash) {
        Ok(token) => spawner.spawn(token),
        Err(_) => error!("Failed to spawn the settings task"),
    }

    let (controller, interfaces) =
        esp_radio::wifi::new(peripherals.WIFI, ControllerConfig::default().with_country_info(CountryInfo::from(*b"BE")))
            .expect("Failed to initialize Wi-Fi controller");

    let rng = Rng::new();
    let seed = ((rng.random() as u64) << 32) | rng.random() as u64;

    static RESOURCES: StaticCell<StackResources<5>> = StaticCell::new();
    static TLS_RNG: StaticCell<Trng> = StaticCell::new();

    // Houd de entropybron gedurende de volledige levensduur van de TRNG actief.
    let _trng_source = TrngSource::new(peripherals.RNG, peripherals.ADC1);

    let trng = Trng::try_new()
        .expect("Could not initialize TRNG");

    let tls_rng: &'static mut Trng = TLS_RNG.init(trng);

    let (stack, runner) = embassy_net::new(
        interfaces.station,
        NetConfig::dhcpv4(Default::default()),
        RESOURCES.init(StackResources::new()),
        seed,
    );

    match wifi_task(controller) {
        Ok(token) => {
            spawner.spawn(token);
        }
        Err(_) => error!("Failed to spawn the Wi-Fi task")
    }

    match network_task(runner) {
        Ok(token) => {
            spawner.spawn(token);
        }
        Err(_) => error!("Failed to spawn the runner")
    }

    match ws_task(stack, tls_rng) {
        Ok(token) => {
            spawner.spawn(token);
            info!("WebSocket task started.");
        }
        Err(_) => error!("Failed to spawn WebSocket task."),
    }

    let i2c = I2c::new(peripherals.I2C0, Config::default())
    .expect("Error while setting up the I2C initial config.")
    .with_scl(peripherals.GPIO22)
    .with_sda(peripherals.GPIO21);

    let mut oled = oled::Oled::new(i2c);
    let mut attempts = 0;
    loop {
        match oled.init() {
            Ok(()) => break,
            Err(e) if attempts < 3 => {
                attempts += 1;
                info!("OLED init poging {} mislukt: {}", attempts, Debug2Format(&e));
            Timer::after(Duration::from_millis(100)).await;
            }
            Err(e) => {
                error!("OLED init definitief mislukt: {}", Debug2Format(&e));
                break; 
            }
        }
    }
    spawner.spawn(sensor::temperature_sensor::dht11_task(dht11_pin).unwrap());
        
    Timer::after(Duration::from_secs(1)).await;
    let mut ticker = Ticker::every(Duration::from_millis(BLINK_PERIOD_MS));
    let mut last: Option<SensorReading<u8>> = None;
    let mut blink_on = true;
    let mut was_low = false;

    loop {
        let is_low = button.is_low();
        if is_low && !was_low {
            state::state::press_button(true);
        }
        was_low = is_low;
        Timer::after(Duration::from_millis(20)).await; // debounce + polling
        match select(CHANNEL.receive(), ticker.next()).await {
            Either::First(reading) => {
                climate::update_led(&mut red_led, reading.temperature);
                climate::update_fan(&mut fan, reading.humidity);
                // In de buffer; de WebSocket-task verstuurt zodra er verbinding is.
                network::outbox::push(reading.temperature, reading.humidity);
                last = Some(reading);
            }
            Either::Second(_) => blink_on = !blink_on,
        }

        if let Some(reading) = &last {
            let alarm = climate::check_alarms(reading);
            climate::render(&mut oled, reading, alarm, blink_on);
        }
    }
}