//! Serves the WebSocket/EventSource test server (tests/common/ws_server.rs)
//! on 127.0.0.1:47123 until killed, for recording Chrome's answers:
//!
//!     cargo run --release -p chrominos-js --example ws-test-server &
//!     node scripts/gpu-oracle.mjs websocket

#[path = "../tests/common/ws_server.rs"]
mod ws_server;

fn main() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", ws_server::PORT)).expect("port 47123");
    ws_server::serve(&listener);
}
