use core::ffi::CStr;

use mbedtls_rs::{Certificate, X509};

pub fn load_ca() -> Certificate<'static> {
    let pem = CStr::from_bytes_with_nul(
        concat!(
            include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/ca.pem")),
            "\0"
        )
        .as_bytes(),
    )
    .expect("Invalid CA PEM");

    Certificate::new(X509::PEM(pem)).expect("Could not parse CA certificate")
}