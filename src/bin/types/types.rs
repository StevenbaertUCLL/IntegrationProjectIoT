use defmt::Format;

pub enum BlinkingType {
    None,
    Temp,
    Humidity,
    All
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Format)]
pub enum AlarmState {
    Off = 0,
    Active = 1,
    Dismissed = 2,
}

impl AlarmState {
    pub const fn to_u8(self) -> u8 {
        self as u8
    }

    pub const fn from_u8(value: u8) -> Self {
        match value {
            0 => Self::Off,
            1 => Self::Active,
            _ => Self::Dismissed
        }
    }
}