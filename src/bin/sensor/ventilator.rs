use esp_hal::{
    gpio::{DriveMode},
    ledc::{
        channel::{self, Channel, ChannelIFace},
        timer::{self, Timer, TimerIFace},
        Ledc, LowSpeed, LSGlobalClkSource,
    },
    peripherals::{LEDC, GPIO32},
    time::Rate,
};

pub fn init_timer_fan<'p>(ledc: LEDC<'p>) -> (Ledc<'p>, Timer<'p, LowSpeed>) {
    let mut ledc = Ledc::new(ledc);
    ledc.set_global_slow_clock(LSGlobalClkSource::APBClk);

    let mut timer = ledc.timer::<LowSpeed>(timer::Number::Timer0);

    timer
        .configure(timer::config::Config {
            duty: timer::config::Duty::Duty5Bit,
            clock_source: timer::LSClockSource::APBClk,
            frequency: Rate::from_hz(100),
        })
        .expect("Error while setting the timer config for ledc.");

    (ledc, timer)
}

pub fn init_fan<'a>(
    ledc: &Ledc<'static>,
    timer: &'a Timer<'static, LowSpeed>,
    gpio: GPIO32<'static>,
) -> Channel<'a, LowSpeed> {
    let mut fan = ledc.channel(channel::Number::Channel0, gpio);

    fan.configure(channel::config::Config {
        timer,
        duty_pct: 0,
        drive_mode: DriveMode::PushPull,
    })
    .expect("Error while setting the configuration of the fan.");
    fan
}