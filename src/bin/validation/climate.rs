use defmt::{info, Debug2Format};
use embedded_dht_rs::SensorReading;
use esp_hal::gpio::{Output};
use esp_hal::ledc::channel::ChannelIFace;
use esp_hal::ledc::{channel::Channel, LowSpeed};

use crate::network::alarm_outbox::{self, AlarmCause, AlarmKind};
use crate::sensor::oled::Oled;

use crate::state::state::{self};
use crate::state::thresholds;
use crate::types::types::AlarmState;
use crate::types::types::BlinkingType;

// De drempelwaarden staan in `state::thresholds`: aanpasbaar vanaf de
// backend en bewaard in flash.

/// Bepaalt de alarmtoestand. Enkel bij een overgang (aan, uitgezet met de
/// knop, vanzelf weer normaal) gaat er een event naar de backend.
pub fn check_alarms(reading: &SensorReading<u8>) -> BlinkingType {
    let limits = thresholds::current();
    let temp_high = reading.temperature > limits.temp_led;
    let hum_high = reading.humidity > limits.humidity_low;
    let (temperature, humidity) = (reading.temperature, reading.humidity);

    let cause = match (temp_high, hum_high) {
        (true, true) => AlarmCause::Both,
        (true, false) => AlarmCause::Temperature,
        (false, true) => AlarmCause::Humidity,
        (false, false) => {
            // Alles weer normaal: alarm resetten en oude knopindruk wissen
            if state::get_alarm_state() != AlarmState::Off {
                alarm_outbox::push(AlarmKind::Cleared, state::get_alarm_cause(), temperature, humidity);
            }
            state::set_alarm_state(AlarmState::Off);
            state::press_button(false);
            state::set_last_alarm_cause(None);
            return BlinkingType::None;
        }
    };

    // Een dismiss geldt zolang die waarde te hoog blijft.
    let dismissed = match (state::get_last_alarm_cause(), cause) {
        (Some(AlarmCause::Both), value) => Some(value),
        (Some(existing_value), AlarmCause::Both) => Some(existing_value),
        (Some(exising_value), value) if exising_value == value => Some(exising_value),
        _ => None,
    };
    state::set_last_alarm_cause(dismissed);

    // Wat te hoog is, zonder wat gedismist is.
    let blinking = match (dismissed, cause) {
        (None, cause) => Some(cause),
        (Some(AlarmCause::Humidity), AlarmCause::Both) => Some(AlarmCause::Temperature),
        (Some(AlarmCause::Temperature), AlarmCause::Both) => Some(AlarmCause::Humidity),
        (Some(AlarmCause::Both), AlarmCause::Both) => None,
        (Some(AlarmCause::Both), AlarmCause::Humidity) => Some(AlarmCause::Humidity),
        (Some(AlarmCause::Both), AlarmCause::Temperature) => Some(AlarmCause::Temperature),
        _ => None,
    };

    match state::get_alarm_state() {
        AlarmState::Dismissed => {
            // Komt er iets nieuws bij, dan gaat het alarm opnieuw aan.
            if let Some(new) = blinking {
                state::press_button(false);
                state::set_alarm_state(AlarmState::Active);
                state::set_alarm_cause(AlarmCause::Both);
                alarm_outbox::push(AlarmKind::Active, new, temperature, humidity);
            }
        }
        // Enkel iets dat al gedismist was, is nog te hoog.
        AlarmState::Active if blinking.is_none() => {
            state::set_alarm_state(AlarmState::Dismissed);
        }
        AlarmState::Active if state::is_pressed() => {
            state::press_button(false);
            state::set_alarm_state(AlarmState::Dismissed);
            state::set_last_alarm_cause(Some(cause));
            alarm_outbox::push(AlarmKind::Dismissed, cause, temperature, humidity);
            return BlinkingType::None;
        }
        AlarmState::Active => {
            if cause != state::get_alarm_cause() {
                state::set_alarm_cause(AlarmCause::Both);
            }
        }
        AlarmState::Off => {
            // Nieuw alarm: een oude knopindruk mag het niet meteen dismissen
            state::press_button(false);
            state::set_alarm_state(AlarmState::Active);
            state::set_alarm_cause(cause);
            alarm_outbox::push(AlarmKind::Active, cause, temperature, humidity);
        }
    }

    match blinking {
        None => BlinkingType::None,
        Some(AlarmCause::Both) => BlinkingType::All,
        Some(AlarmCause::Temperature) => BlinkingType::Temp,
        Some(AlarmCause::Humidity) => BlinkingType::Humidity,
    }
}

pub fn update_led(led: &mut Output<'_>, temperature: u8) {
    if temperature > thresholds::current().temp_led {
        led.set_high();
    } else {
        led.set_low();
    }
}

pub fn update_fan(fan: &mut Channel<'_, LowSpeed>, humidity: u8) {
    let limits = thresholds::current();
    let duty = if humidity >= limits.humidity_high {
        100
    } else if humidity > limits.humidity_low {
        50
    } else {
        0
    };
    fan.set_duty(duty).unwrap();
}

/// Tekent het hele scherm in één keer. Alarmerende regels worden alleen
/// getoond tijdens de "aan"-fase van `blink_on`.
pub fn render(oled: &mut Oled<'_>, reading: &SensorReading<u8>, alarm: BlinkingType, blink_on: bool) {
    let temp_visible = !matches!(alarm, BlinkingType::Temp | BlinkingType::All) || blink_on;
    let hum_visible = !matches!(alarm, BlinkingType::Humidity | BlinkingType::All) || blink_on;

    oled.clear();
    oled.draw_text(0, 0, 1.5, format_args!("Condition"));
    oled.draw_text_if(temp_visible, 0, 20, 1.5, format_args!("Temp: {} °C", reading.temperature));
    oled.draw_text_if(hum_visible, 0, 40, 1.5, format_args!("Hum: {} %", reading.humidity));

    if let Err(e) = oled.flush() {
        info!("OLED flush mislukt: {}", Debug2Format(&e));
    }
}