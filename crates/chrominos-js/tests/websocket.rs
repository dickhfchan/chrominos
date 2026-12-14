//! WebSocket and EventSource against Chrome (SRS FR-NET-16, FR-NET-17,
//! ADR-0064): the interfaces' shape, the constructors' checks and
//! messages, CloseEvent, and real connections to the local test server
//! (`common/ws_server.rs`): text and binary echo, `bufferedAmount`,
//! closing from either side, failed handshakes, subprotocols,
//! `permessage-deflate`, ping, the handshake's headers; event streams with
//! fields split across reads, reconnection with `Last-Event-ID`, and
//! failures.
//!
//! Compares with `tests/websocket/expected.json`, recorded from Chrome by
//! `node scripts/gpu-oracle.mjs websocket` with the
//! `ws-test-server` example running.

mod common;
#[path = "common/ws_server.rs"]
mod ws_server;

#[test]
fn websocket_and_event_source_match_chrome() {
    ws_server::start();
    common::check_async("websocket", include_str!("websocket/cases.js"), include_str!("websocket/expected.json"), "http://127.0.0.1:47123/");
}
