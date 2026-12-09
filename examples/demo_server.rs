//! Two local mock "versions" of a small JSON API for the README demo.
//!
//! ```console
//! cargo run --example demo_server
//! ```
//!
//! Serves `examples/demo/v1` on http://127.0.0.1:8701 and `examples/demo/v2`
//! on http://127.0.0.1:8702 until interrupted. Version 2 changes the users
//! payload and answers the orders endpoint 40 ms more slowly. Only loopback
//! addresses are used.

#[path = "../tests/support/mod.rs"]
mod support;

use std::path::Path;
use std::time::Duration;

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let ports: Vec<u16> = std::env::args()
        .skip(1)
        .map(|p| p.parse().expect("ports must be numbers"))
        .collect();
    let (p1, p2) = match ports.as_slice() {
        [] => (8701, 8702),
        [a, b] => (*a, *b),
        _ => {
            eprintln!("usage: demo_server [V1_PORT V2_PORT]");
            std::process::exit(2);
        }
    };
    let mut servers = Vec::new();
    for (version, port, delay) in [
        ("v1", p1, Duration::ZERO),
        ("v2", p2, support::DEMO_V2_ORDERS_DELAY),
    ] {
        let handler = support::demo_handler(support::demo_dir(root, version), delay);
        match support::Server::bind(&format!("127.0.0.1:{port}"), handler) {
            Ok(server) => {
                println!("{version} listening on {}", server.url());
                servers.push(server);
            }
            Err(e) => {
                eprintln!("cannot listen on 127.0.0.1:{port}: {e}");
                std::process::exit(1);
            }
        }
    }
    println!("Press Ctrl+C to stop.");
    loop {
        std::thread::park();
    }
}
