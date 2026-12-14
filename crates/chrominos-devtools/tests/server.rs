//! The server end to end: Chrome's HTTP endpoints and a protocol session
//! over a real socket, with a page that runs jobs on the test's thread.

use chrominos_devtools::{Backend, Job, Server, Target, client};
use chrominos_engine::{Page, Viewport};
use serde_json::json;
use std::sync::{Arc, Mutex};

struct OnePage(Mutex<Page>);

impl Backend for OnePage {
    fn targets(&self) -> Vec<Target> {
        vec![Target { id: "T1".into(), title: "Test".into(), url: "about:blank".into(), page: 1 }]
    }
    fn run(&self, target: &str, job: Job) -> bool {
        if target != "T1" {
            return false;
        }
        job(&mut self.0.lock().unwrap());
        true
    }
    fn navigate(&self, _: &str, _: &str) {}
    fn reload(&self, _: &str) {}
}

#[test]
fn chrome_endpoints_and_a_session_work() {
    let page = Page::from_html("<!doctype html><body><p id=a>hi</p><script>console.log('x')</script>", None, Viewport::new(800, 600));
    let server = Server::start(0, Arc::new(OnePage(Mutex::new(page)))).unwrap();
    let port = server.addr().port();

    let list: serde_json::Value = serde_json::from_str(&client::http_get(port, "/json/list").unwrap()).unwrap();
    assert_eq!(list[0]["id"], "T1");
    assert_eq!(list[0]["type"], "page");
    assert_eq!(list[0]["webSocketDebuggerUrl"], format!("ws://127.0.0.1:{port}/devtools/page/T1"));
    assert!(list[0]["devtoolsFrontendUrl"].as_str().unwrap().starts_with("devtools://devtools/bundled/devtools_app.html?ws="));
    let version: serde_json::Value = serde_json::from_str(&client::http_get(port, "/json/version").unwrap()).unwrap();
    assert_eq!(version["Protocol-Version"], "1.3");

    let r = client::call(port, "/devtools/page/T1", "Runtime.evaluate", &json!({"expression": "document.getElementById('a').textContent + 1"})).unwrap();
    assert_eq!(r["result"]["result"]["value"], "hi1");
    let r = client::call(port, "/devtools/page/T1", "DOM.getDocument", &json!({"depth": -1})).unwrap();
    assert_eq!(r["result"]["root"]["children"][1]["nodeName"], "HTML");
    let r = client::call(port, "/devtools/page/T1", "Page.getResourceTree", &json!({})).unwrap();
    assert_eq!(r["result"]["frameTree"]["frame"]["id"], "main");
    let r = client::call(port, "/devtools/page/T1", "Emulation.setTouchEmulationEnabled", &json!({"enabled": false})).unwrap();
    assert_eq!(r["result"], json!({}), "settings are accepted");
    let r = client::call(port, "/devtools/page/T1", "Nope.nothing", &json!({})).unwrap();
    assert_eq!(r["error"]["code"], -32601);
    assert!(client::call(port, "/devtools/page/T2", "Runtime.enable", &json!({})).is_err(), "no such target");
}
