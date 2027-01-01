use defmt::{info, warn};
use embassy_time::Timer;
use esp_radio::wifi::{sta::StationConfig, Config, WifiController};

use crate::network::config::{WIFI_PASSWORD, WIFI_SSID};

#[embassy_executor::task]
pub async fn network_task(
    mut runner: embassy_net::Runner<'static, esp_radio::wifi::Interface<'static>>,
) {
    runner.run().await;
}

/// Verbindt met het wifi-netwerk en verbindt automatisch opnieuw
/// wanneer de verbinding wegvalt.
#[embassy_executor::task]
pub async fn wifi_task(mut controller: WifiController<'static>) {
    let config = Config::Station(
        StationConfig::default()
            .with_ssid(WIFI_SSID)
            .with_password(WIFI_PASSWORD.into()),
    );

    // Zet de station-config en start de wifi-driver.
    while let Err(e) = controller.set_config(&config) {
        warn!("Wifi: set_config mislukt: {:?}, opnieuw over 5 s", e);
        Timer::after_secs(5).await;
    }

    loop {
        info!("Wifi: verbinden met '{}'...", WIFI_SSID);

        match controller.connect_async().await {
            Ok(_) => {
                info!("Wifi: verbonden.");
                // Wacht tot de verbinding wegvalt.
                if let Ok(info) = controller.wait_for_disconnect_async().await {
                    warn!("Wifi: verbinding verbroken: {:?}", info.reason);
                }
            }
            Err(e) => {
                warn!("Wifi: verbinden mislukt: {:?}", e);
            }
        }

        Timer::after_secs(5).await;
    }
}
