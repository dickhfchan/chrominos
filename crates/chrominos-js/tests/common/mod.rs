//! Runs a suite of JavaScript expressions recorded from Chrome
//! (`scripts/js-oracle.py SUITE`) and lists the cases whose results differ.

use chrominos_js::{ScriptOptions, run_scripts, start_session};
use std::time::{Duration, Instant};

/// The oracle's runner: each result as JSON, errors as "throws <name>".
#[allow(dead_code)] // each test binary uses one of the two runners
const RUNNER: &str = r#"
const results = CASES.map((src) => {
  try {
    const v = (0, eval)(src);
    return JSON.stringify(v === undefined ? '(undefined)' : v);
  } catch (e) {
    return JSON.stringify('throws ' + e.name);
  }
});
document.getElementById('out').textContent = JSON.stringify(results);
"#;

/// The oracle's runner for suites with promise results (as
/// `scripts/js-oracle.py` runs every suite): settled values are recorded,
/// rejections as "rejects <name>".
const ASYNC_RUNNER: &str = r#"
const show = (v) => JSON.stringify(v === undefined ? '(undefined)' : v) ?? JSON.stringify('(' + typeof v + ')');
Promise.all(CASES.map((src) => {
  let v;
  try {
    v = (0, eval)(src);
  } catch (e) {
    return JSON.stringify('throws ' + e.name);
  }
  return v instanceof Promise ? v.then(show, (e) => JSON.stringify('rejects ' + (e && e.name))) : show(v);
})).then((results) => { document.getElementById('out').textContent = JSON.stringify(results); });
"#;

/// Like [`check`], for cases that may return promises (workers, Web
/// Crypto): runs a live session, at `base`, until every case has settled.
#[allow(dead_code)] // each test binary uses one of the two
pub fn check_async(suite: &str, cases: &str, expected: &str, base: &str) {
    check_async_with(suite, cases, expected, base, &ScriptOptions::default());
}

/// [`check_async`] with other script options (a longer budget for suites
/// that wait on the GPU).
#[allow(dead_code)]
pub fn check_async_with(suite: &str, cases: &str, expected: &str, base: &str, opts: &ScriptOptions) {
    let page = format!("<!doctype html><pre id=out></pre><script>{}</script><script>{ASYNC_RUNNER}</script>", cases.replace("</script", "<\\/script"));
    let mut doc = chrominos_html::parse_with_scripting(&page, true);
    let base = url::Url::parse(base).unwrap();
    let (report, session) = start_session(&mut doc, Some(&base), opts);
    assert!(report.errors.is_empty(), "script errors: {:?}", report.errors);
    let end = Instant::now() + Duration::from_secs(20);
    while pre_text(&doc).trim().is_empty() && Instant::now() < end {
        if let Some(s) = &session {
            s.poll(&mut doc);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let ours: Vec<String> = serde_json::from_str(pre_text(&doc).trim()).expect("runner output: did every case settle?");
    compare(suite, cases, &ours, expected);
}

/// Evaluates `cases` (a script defining `CASES`) and compares each result
/// with `expected` (the oracle's JSON). Panics listing every difference;
/// `INTL_REPORT`/`JS_ORACLE_REPORT=<file>` also writes them to a file.
#[allow(dead_code)] // each test binary uses one of the two
pub fn check(suite: &str, cases: &str, expected: &str, opts: ScriptOptions) {
    let page = |tail: &str| {
        format!("<!doctype html><pre id=out></pre><script>{}</script><script>{tail}</script>", cases.replace("</script", "<\\/script"))
    };
    let mut doc = chrominos_html::parse_with_scripting(&page(RUNNER), true);
    let report = run_scripts(&mut doc, None, &opts);
    assert!(report.errors.is_empty(), "script errors: {:?}", report.errors);
    let ours: Vec<String> = serde_json::from_str(pre_text(&doc).trim()).expect("runner output");
    compare(suite, cases, &ours, expected);
}

/// Compares results `ours` with the oracle's, listing every difference.
fn compare(suite: &str, cases: &str, ours: &[String], expected: &str) {
    let page = |tail: &str| {
        format!("<!doctype html><pre id=out></pre><script>{}</script><script>{tail}</script>", cases.replace("</script", "<\\/script"))
    };
    let mut doc2 = chrominos_html::parse_with_scripting(&page("document.getElementById('out').textContent = JSON.stringify(CASES)"), true);
    run_scripts(&mut doc2, None, &ScriptOptions::default());
    let sources: Vec<String> = serde_json::from_str(pre_text(&doc2).trim()).unwrap();
    let expected: serde_json::Value = serde_json::from_str(expected).unwrap();
    let want = expected["results"].as_array().unwrap();
    assert_eq!(ours.len(), want.len(), "case count: re-record with scripts/js-oracle.py {suite}");
    let mut bad = Vec::new();
    for (i, (got, want)) in ours.iter().zip(want).enumerate() {
        let got: serde_json::Value = serde_json::from_str(got).unwrap();
        if &got != want {
            bad.push(format!("#{i} {}\n    chrome:    {want}\n    chrominos: {got}", sources[i]));
        }
    }
    if let Ok(path) = std::env::var("JS_ORACLE_REPORT").or_else(|_| std::env::var("INTL_REPORT")) {
        std::fs::write(path, bad.join("\n")).unwrap();
    }
    assert!(bad.is_empty(), "{} of {} {suite} cases differ from Chrome:\n{}", bad.len(), want.len(), bad.join("\n"));
}

/// The text of `<pre id=out>`, the body's first child.
fn pre_text(doc: &chrominos_dom::Document) -> String {
    let body = doc.body().unwrap();
    doc.text_content(doc.first_child(body).unwrap())
}
