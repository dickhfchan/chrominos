//! HTML and JSON reports for a comparison run.

use crate::diff::DiffStats;
use std::fmt::Write as _;
use std::path::Path;

/// One compared case.
#[derive(Clone, Debug)]
pub struct CaseResult {
    /// Case name (file stem or URL).
    pub name: String,
    /// What was loaded.
    pub url: String,
    /// Image file names, relative to the report directory.
    pub chrome_png: String,
    /// Chrominos screenshot.
    pub chrominos_png: String,
    /// Diff visualisation.
    pub diff_png: String,
    /// Metrics, or the error that prevented comparison.
    pub outcome: Result<DiffStats, String>,
    /// Allowed mismatch percentage.
    pub budget_percent: f64,
    /// Chrominos render time.
    pub render_ms: f64,
}

impl CaseResult {
    /// Whether the case is within budget.
    #[must_use]
    pub fn passed(&self) -> bool {
        matches!(&self.outcome, Ok(s) if s.mismatch_percent <= self.budget_percent && !s.size_mismatch)
    }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Writes `index.html` and `results.json` into `dir`.
///
/// # Errors
/// Fails on I/O errors.
pub fn write(dir: &Path, cases: &[CaseResult], chrome_version: &str, viewport: (u32, u32)) -> std::io::Result<()> {
    let passed = cases.iter().filter(|c| c.passed()).count();
    let mut html = String::new();
    let _ = write!(
        html,
        r#"<!doctype html>
<html lang="en"><head><meta charset="utf-8"><title>Chrominos vs Chrome</title>
<style>
  :root {{ color-scheme: light dark; font: 14px/1.4 system-ui, sans-serif; }}
  body {{ margin: 0 auto; padding: 24px; max-width: 2600px; }}
  h1 {{ font-size: 22px; margin: 0 0 4px; }}
  .meta {{ color: #666; margin-bottom: 16px; }}
  table.summary {{ border-collapse: collapse; margin-bottom: 24px; }}
  table.summary td, table.summary th {{ padding: 4px 12px; border-bottom: 1px solid #ddd; text-align: left; }}
  td.num {{ text-align: right; font-variant-numeric: tabular-nums; }}
  .pass {{ color: #137333; font-weight: 600; }} .fail {{ color: #c5221f; font-weight: 600; }}
  section {{ margin: 0 0 40px; }}
  section h2 {{ font-size: 16px; margin: 0 0 8px; }}
  .row {{ display: flex; gap: 12px; align-items: flex-start; overflow-x: auto; }}
  figure {{ margin: 0; }} figcaption {{ font-weight: 600; margin-bottom: 4px; }}
  img {{ border: 1px solid #ccc; display: block; image-rendering: pixelated; }}
  .swipe {{ position: relative; display: inline-block; }}
  .swipe img.top {{ position: absolute; top: 0; left: 0; clip-path: inset(0 50% 0 0); }}
  .swipe input {{ width: 100%; }}
</style></head><body>
<h1>Chrominos vs Chrome — viewport comparison</h1>
<div class="meta">{chrome} · viewport {w}×{h} · <span class="{cls}">{passed}/{total} within budget</span></div>
<table class="summary"><tr><th>Case</th><th>Status</th><th>Changed px</th><th>Mismatch %</th><th>Budget %</th><th>Mean abs err</th><th>Render ms</th></tr>
"#,
        chrome = esc(chrome_version),
        w = viewport.0,
        h = viewport.1,
        cls = if passed == cases.len() { "pass" } else { "fail" },
        total = cases.len(),
    );
    for c in cases {
        let (status, changed, pct, mae) = match &c.outcome {
            Ok(s) => (
                if c.passed() { "<span class=pass>PASS</span>" } else { "<span class=fail>FAIL</span>" },
                s.changed.to_string(),
                format!("{:.2}", s.mismatch_percent),
                format!("{:.2}", s.mean_abs_error),
            ),
            Err(_) => ("<span class=fail>ERROR</span>", "–".into(), "–".into(), "–".into()),
        };
        let _ = writeln!(
            html,
            "<tr><td><a href=\"#{id}\">{name}</a></td><td>{status}</td><td class=num>{changed}</td><td class=num>{pct}</td><td class=num>{budget:.2}</td><td class=num>{mae}</td><td class=num>{ms:.1}</td></tr>",
            id = esc(&c.name),
            name = esc(&c.name),
            budget = c.budget_percent,
            ms = c.render_ms,
        );
    }
    html.push_str("</table>\n");
    for c in cases {
        let _ = write!(
            html,
            "<section id=\"{id}\"><h2>{name} <small>{url}</small></h2>",
            id = esc(&c.name),
            name = esc(&c.name),
            url = esc(&c.url)
        );
        if let Err(e) = &c.outcome {
            let _ = write!(html, "<p class=fail>{}</p></section>", esc(e));
            continue;
        }
        let _ = write!(
            html,
            r#"<div class="row">
<figure><figcaption>Chrome</figcaption><img src="{chrome}"></figure>
<figure><figcaption>Chrominos</figcaption><img src="{ours}"></figure>
<figure><figcaption>Diff (magenta = mismatch)</figcaption><img src="{diff}"></figure>
<figure><figcaption>Swipe (left: Chrominos, right: Chrome)</figcaption>
  <div class="swipe"><img src="{chrome}"><img class="top" src="{ours}">
  <input type="range" min="0" max="100" value="50" oninput="this.previousElementSibling.style.clipPath='inset(0 '+(100-this.value)+'% 0 0)'"></div>
</figure></div></section>
"#,
            chrome = esc(&c.chrome_png),
            ours = esc(&c.chrominos_png),
            diff = esc(&c.diff_png),
        );
    }
    html.push_str("</body></html>\n");
    std::fs::write(dir.join("index.html"), html)?;

    let json: Vec<serde_json::Value> = cases
        .iter()
        .map(|c| {
            let mut v = serde_json::json!({
                "name": c.name,
                "url": c.url,
                "passed": c.passed(),
                "budget_percent": c.budget_percent,
                "render_ms": c.render_ms,
            });
            match &c.outcome {
                Ok(s) => {
                    v["mismatch_percent"] = s.mismatch_percent.into();
                    v["changed_pixels"] = s.changed.into();
                    v["mean_abs_error"] = s.mean_abs_error.into();
                    v["size_mismatch"] = s.size_mismatch.into();
                }
                Err(e) => v["error"] = e.clone().into(),
            }
            v
        })
        .collect();
    let doc = serde_json::json!({ "chrome": chrome_version, "viewport": [viewport.0, viewport.1], "cases": json });
    std::fs::write(dir.join("results.json"), serde_json::to_string_pretty(&doc).unwrap_or_default())
}
