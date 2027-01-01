use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};


use crate::network::alarm_outbox::AlarmCause;
use crate::types::types::AlarmState;

pub static STOP_BLINKING: AtomicBool = AtomicBool::new(false);
pub static ALARM_STATE: AtomicU8 = AtomicU8::new(AlarmState::Off.to_u8());
/// Oorzaak van het lopende alarm, meegestuurd als het alarm eindigt.
pub static ALARM_CAUSE: AtomicU8 = AtomicU8::new(AlarmCause::Both.to_u8());
pub static LAST_ALARM_CAUSE: AtomicU8 = AtomicU8::new(3);

pub fn get_alarm_cause() -> AlarmCause {
    AlarmCause::from_u8(ALARM_CAUSE.load(Ordering::Relaxed))
}

pub fn set_alarm_cause(cause: AlarmCause) {
    ALARM_CAUSE.store(cause.to_u8(), Ordering::Relaxed);
}

pub fn press_button(state: bool) {
    STOP_BLINKING.store(state, Ordering::Relaxed);
}

pub fn is_pressed() -> bool {
    return STOP_BLINKING.load(Ordering::Relaxed);
}

pub fn get_alarm_state() -> AlarmState {
    return AlarmState::from_u8(ALARM_STATE.load(Ordering::Relaxed));
}

pub fn set_alarm_state(value: AlarmState) {
    ALARM_STATE.store(AlarmState::to_u8(value), Ordering::Relaxed);
}

pub fn get_last_alarm_cause() -> Option<AlarmCause> {
    match LAST_ALARM_CAUSE.load(Ordering::Relaxed) {
        3 => None,
        value => Some(AlarmCause::from_u8(value)),
    }
}

pub fn set_last_alarm_cause(value: Option<AlarmCause>) {
    LAST_ALARM_CAUSE.store(value.map_or(3, |c| c.to_u8()), Ordering::Relaxed);
}