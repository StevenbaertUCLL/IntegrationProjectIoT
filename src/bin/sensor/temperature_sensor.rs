use defmt::{error};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_time::{Delay, Timer};
use embedded_dht_rs::dht11::Dht11;
use embedded_dht_rs::SensorReading;
use esp_hal::gpio::{DriveMode, Flex, InputConfig, OutputConfig, Pull};
use esp_hal::peripherals::GPIO18;

/// Kanaal waarover de DHT11-task metingen naar de main-loop stuurt.
pub static CHANNEL: Channel<CriticalSectionRawMutex, SensorReading<u8>, 2> = Channel::new();

pub fn init_pin(gpio: GPIO18<'static>) -> Flex<'static> {
    let input = InputConfig::default().with_pull(Pull::None);
    let output = OutputConfig::default()
        .with_drive_mode(DriveMode::OpenDrain)
        .with_pull(Pull::Up);

    let mut pin = Flex::new(gpio);
    pin.apply_input_config(&input);
    pin.apply_output_config(&output);
    pin.set_output_enable(true);
    pin.set_input_enable(true);
    pin.set_high();
    pin
}

#[embassy_executor::task]
pub async fn dht11_task(pin: Flex<'static>) {
    let mut sensor = Dht11::new(pin, Delay);

    loop {
        Timer::after_millis(2000).await;
        match sensor.read() {
            Ok(reading) => {
                // info!(
                //     "Temp: {}°C, Vochtigheid: {}%",
                //     reading.temperature, reading.humidity
                // );
                CHANNEL.send(reading).await;
            }
            Err(_e) => {
                error!("Sensor read error")
            }
        }
    }
}