use base64::{
    engine::general_purpose::STANDARD,
    Engine as _,
};
use defmt::{info};

use sha1::{Digest, Sha1};

use esp_hal::rng::Rng;

use embedded_io_async::{
    Read,
    Write,
};

const WS_GUID: &[u8] =
    b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

use core::fmt::Write as _;

use crate::network::config::{DEFAULT_PORT, DEVICE_TOKEN, SERVER_HOST, SERVER_PORT, SERVER_TOKEN, WS_PATH};

pub async fn websocket_handshake<S>(
    stream: &mut S,
    rng: &Rng,
) -> Result<(), ()>
where
    S: Read + Write,
{
    // 1. Genereer een willekeurige WebSocket nonce.
    let mut nonce = [0u8; 16];

    for chunk in nonce.chunks_exact_mut(4) {
        chunk.copy_from_slice(
            &rng.random().to_be_bytes()
        );
    }

    // 2. Base64 encode de nonce.
    let mut key = [0u8; 24];

    STANDARD
        .encode_slice(nonce, &mut key)
        .map_err(|_| ())?;

    // 3. Bouw het HTTP Upgrade-request.
    stream.write_all(b"GET ").await.map_err(|_| ())?;
    stream.write_all(WS_PATH.as_bytes()).await.map_err(|_| ())?;
    stream
        .write_all(b" HTTP/1.1\r\nHost: ")
        .await
        .map_err(|_| ())?;

    stream
        .write_all(SERVER_HOST.as_bytes())
        .await
        .map_err(|_| ())?;

    // Niet-standaardpoort hoort in de Host-header (bv. 192.168.1.10:3000).
    if SERVER_PORT != DEFAULT_PORT {
        let mut port: heapless::String<6> = heapless::String::new();
        let _ = write!(port, ":{}", SERVER_PORT);
        stream.write_all(port.as_bytes()).await.map_err(|_| ())?;
    }

    stream
        .write_all(
            b"\r\n\
            Upgrade: websocket\r\n\
            Connection: Upgrade\r\n\
            Sec-WebSocket-Key: "
        )
        .await
        .map_err(|_| ())?;

    stream
        .write_all(&key)
        .await
        .map_err(|_| ())?;

    stream
        .write_all(
            b"\r\n\
            Sec-WebSocket-Version: 13\r\nDevice-Token: "
        )
        .await
        .map_err(|_| ())?;
    stream.write_all(DEVICE_TOKEN.as_bytes()).await.map_err(|_| ())?;
    stream.write_all(b"\r\n\r\n").await.map_err(|_| ())?;

    stream.flush().await.map_err(|_| ())?;

    // 4. Bereken de verwachte Sec-WebSocket-Accept.
    let mut input = [0u8; 60];

    input[..24].copy_from_slice(&key);
    input[24..].copy_from_slice(WS_GUID);

    let digest = Sha1::digest(input);

    let mut expected_accept = [0u8; 28];

    STANDARD
        .encode_slice(digest, &mut expected_accept)
        .map_err(|_| ())?;

    let expected_accept =
        core::str::from_utf8(&expected_accept)
            .map_err(|_| ())?;

    // 5. Lees de HTTP-response tot het einde van de headers.
    let mut response = [0u8; 512];
    let mut length = 0usize;

    loop {
        if length == response.len() {
            return Err(());
        }

        let n = stream
            .read(&mut response[length..length + 1])
            .await
            .map_err(|_| ())?;

        if n == 0 {
            return Err(());
        }

        length += n;

        if length >= 4
            && &response[length - 4..length] == b"\r\n\r\n"
        {
            break;
        }
    }

    // 6. Controleer de HTTP-response.
    let response_text =
        core::str::from_utf8(&response[..length])
            .map_err(|_| ())?;

    if !response_text.starts_with("HTTP/1.1 101 ") {
        let status = response_text.lines().next().unwrap_or("");
        defmt::warn!("WS: server weigerde upgrade: {}", status);
        return Err(());
    }

    let mut upgrade_ok = false;
    let mut connection_ok = false;
    let mut accept_ok = false;
    let mut server_ok = false;
    let mut server_message: &str = "";

    for line in response_text.split("\r\n") {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };

        let value = value.trim();

        if name.eq_ignore_ascii_case("upgrade")
            && value.eq_ignore_ascii_case("websocket")
        {
            upgrade_ok = true;
        }

        if name.eq_ignore_ascii_case("connection")
            && value
                .split(',')
                .any(|v| v.trim().eq_ignore_ascii_case("upgrade"))
        {
            connection_ok = true;
        }

        if name.eq_ignore_ascii_case("sec-websocket-accept")
            && value == expected_accept
        {
            accept_ok = true;
        }

        if name.eq_ignore_ascii_case("server-token") && value == SERVER_TOKEN {
            server_ok = true;
            server_message = "problem with token";
        }
    }

    if !(upgrade_ok && connection_ok && accept_ok && server_ok) {
        info!("{}", server_message);
        return Err(());
    }

    Ok(())
}