//! Loopback-only target for the PHP callback corpus and live Worker tests.
#[path = "../tests/support/mod.rs"]
#[allow(dead_code)]
mod support;

use atoms_callbacks::NonceDriver;
use std::{
    env,
    net::{Ipv4Addr, SocketAddrV4},
};

#[tokio::main]
async fn main() {
    let root = env::var("ATOMS_SHARED_SECRET").expect("ATOMS_SHARED_SECRET");
    let port = env::var("ATOMS_CALLBACK_PORT")
        .expect("ATOMS_CALLBACK_PORT")
        .parse()
        .unwrap();
    let previous =
        env::var("ATOMS_SHARED_SECRET_PREVIOUS").unwrap_or_else(|_| support::PREVIOUS.into());
    support::application(&root, &previous, NonceDriver::TestMemory, |_| {})
        .serve(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port))
        .await
        .unwrap();
}
