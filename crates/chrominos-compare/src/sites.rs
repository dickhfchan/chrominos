//! Pixel parity on the top sites (SRS FR-CMP-7): each home page is
//! recorded once with Chrome, then the same recording is replayed to
//! Chrome and to Chrominos under the same viewport, DPR 1, virtual time
//! and scroll offsets, and the viewports are compared exactly, every RGBA
//! channel, so that only rendering can differ.
//!
//! The site list, viewport, scroll offsets and per-site budgets (changed
//! pixels summed over the offsets; `null` until first measured) are in
//! `tests/sites/sites.json`. Budgets only shrink: `--update-budgets`
//! lowers a budget to the measured count and never raises it.

use crate::cdp::{Chrome, Mode};
use crate::diff;
use crate::report::CaseResult;
use chrominos_engine::{Page, Viewport};
use chrominos_gfx::Image;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Virtual time both browsers let pass once the network is idle, as the
/// rest of the harness does (`Page::load`'s budget).
const BUDGET_MS: u32 = 3000;

/// The site list.
pub struct SiteList {
    path: PathBuf,
    json: Value,
}

/// One site of the list.
#[derive(Clone, Debug)]
pub struct Site {
    /// Short name: the recording's directory and the report's case names.
    pub name: String,
    /// The home page.
    pub url: String,
    /// Changed pixels allowed, summed over the scroll offsets.
    pub budget: Option<u64>,
}

impl SiteList {
    /// Reads the list.
    ///
    /// # Errors
    /// I/O and JSON errors.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let json = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Self { path: path.to_owned(), json })
    }

    /// The viewport every site is compared at.
    #[must_use]
    pub fn viewport(&self) -> (u32, u32) {
        let v = &self.json["viewport"];
        let dim = |i: usize, d: u32| v[i].as_u64().and_then(|n| u32::try_from(n).ok()).unwrap_or(d);
        (dim(0, 1280), dim(1, 800))
    }

    /// The scroll offsets compared, from the top.
    #[must_use]
    pub fn scrolls(&self) -> Vec<u32> {
        let s: Vec<u32> =
            self.json["scrolls"].as_array().into_iter().flatten().filter_map(|n| n.as_u64().and_then(|n| u32::try_from(n).ok())).collect();
        if s.is_empty() { vec![0] } else { s }
    }

    /// The sites whose name contains `filter`.
    #[must_use]
    pub fn sites(&self, filter: Option<&str>) -> Vec<Site> {
        self.json["sites"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| {
                Some(Site { name: s["name"].as_str()?.to_owned(), url: s["url"].as_str()?.to_owned(), budget: s["budget"].as_u64() })
            })
            .filter(|s| filter.is_none_or(|f| s.name.contains(f)))
            .collect()
    }

    /// Lowers each measured site's budget to what it measured (never
    /// raises one) and writes the list back; the sites changed.
    ///
    /// # Errors
    /// I/O errors.
    pub fn shrink_budgets(&mut self, measured: &[(String, u64)]) -> Result<Vec<String>, String> {
        let mut changed = Vec::new();
        for s in self.json["sites"].as_array_mut().into_iter().flatten() {
            let Some((name, px)) = measured.iter().find(|(n, _)| s["name"] == n.as_str()) else { continue };
            if s["budget"].as_u64().is_none_or(|b| *px < b) {
                s["budget"] = json!(px);
                changed.push(name.clone());
            }
        }
        let text = serde_json::to_string_pretty(&self.json).map_err(|e| e.to_string())? + "\n";
        std::fs::write(&self.path, text).map_err(|e| e.to_string())?;
        Ok(changed)
    }
}

/// The recording's metadata: when it was made, the virtual time both
/// browsers start from.
fn meta_path(dir: &Path) -> PathBuf {
    dir.join("meta.json")
}

/// Records `site` with Chrome into `dir` (replacing an earlier recording).
///
/// # Errors
/// Chrome failures.
pub fn record(chrome: &Path, site: &Site, dir: &Path, (width, height): (u32, u32)) -> Result<String, String> {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    #[allow(clippy::cast_precision_loss)]
    let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_millis() as f64).floor();
    let c = Chrome::launch(chrome, width, height, false)?;
    let t = Instant::now();
    let loaded = c.load(&site.url, width, height, &Mode::Record(dir), now_ms, BUDGET_MS)?;
    let meta = json!({"url": site.url, "time_ms": now_ms, "chrome": crate::chrome::chrome_version(chrome), "viewport": [width, height]});
    std::fs::write(meta_path(dir), serde_json::to_string_pretty(&meta).unwrap_or_default()).map_err(|e| e.to_string())?;
    Ok(format!(
        "{} responses in {:.1} s{}",
        loaded.answered,
        t.elapsed().as_secs_f64(),
        if loaded.misses.is_empty() { String::new() } else { format!(", {} unreadable", loaded.misses.len()) }
    ))
}

/// A site compared at every offset.
pub struct SiteResult {
    /// The site.
    pub site: Site,
    /// One case per scroll offset, for the report.
    pub cases: Vec<CaseResult>,
    /// Changed pixels (exact, every RGBA channel) summed over the offsets.
    pub changed: Option<u64>,
    /// Pixels compared.
    pub pixels: u64,
    /// Requests the recording could not answer: Chrome's, then Chrominos's.
    pub misses: (Vec<String>, Vec<String>),
}

impl SiteResult {
    /// Within budget (a site without one has not been measured yet, and passes).
    #[must_use]
    pub fn passed(&self) -> bool {
        match (self.changed, self.site.budget) {
            (Some(c), Some(b)) => c <= b,
            (Some(_), None) => true,
            (None, _) => false,
        }
    }
}

/// Replays `site`'s recording in `dir` to both browsers and compares them
/// at each offset; images go to `out`.
pub fn compare(
    chrome: &Path,
    site: &Site,
    dir: &Path,
    out: &Path,
    (width, height): (u32, u32),
    scrolls: &[u32],
    tolerance: u8,
) -> SiteResult {
    let mut result = SiteResult { site: site.clone(), cases: Vec::new(), changed: None, pixels: 0, misses: (Vec::new(), Vec::new()) };
    let case = |y: u32| {
        let name = format!("{}@{y}", site.name);
        CaseResult {
            chrome_png: format!("{}-{y}.chrome.png", site.name),
            chrominos_png: format!("{}-{y}.chrominos.png", site.name),
            diff_png: format!("{}-{y}.diff.png", site.name),
            name,
            url: site.url.clone(),
            outcome: Err(String::new()),
            budget_percent: 100.0,
            render_ms: 0.0,
        }
    };
    let fail = |mut r: SiteResult, e: String| {
        r.cases = scrolls
            .iter()
            .map(|&y| {
                let mut c = case(y);
                c.outcome = Err(e.clone());
                c
            })
            .collect();
        r
    };
    let meta: Value = match std::fs::read_to_string(meta_path(dir)) {
        Ok(t) => serde_json::from_str(&t).unwrap_or_default(),
        Err(_) => return fail(result, format!("no recording in {}: run `chrominos-compare record` first", dir.display())),
    };
    let start_ms = meta["time_ms"].as_f64().unwrap_or(0.0);

    // Chrome, from the recording: the offsets it actually reached.
    let mut reached = Vec::new();
    let chrome_run = Chrome::launch(chrome, width, height, true).and_then(|c| {
        let loaded = c.load(&site.url, width, height, &Mode::Replay(dir), start_ms, BUDGET_MS)?;
        result.misses.0 = loaded.misses;
        for &y in scrolls {
            reached.push(c.screenshot(y, &out.join(case(y).chrome_png))?);
        }
        Ok(())
    });
    if let Err(e) = chrome_run {
        return fail(result, format!("Chrome: {e}"));
    }

    // Chrominos, from the same recording.
    chrominos_net::replay::replay_from(Some(dir.to_owned()));
    let _ = chrominos_net::replay::take_misses();
    let t = Instant::now();
    let page = chrominos_engine::fixup_url(&site.url)
        .map_err(|e| e.to_string())
        .and_then(|u| Page::load(&u, Viewport::new(width, height)).map_err(|e| e.to_string()));
    let load_ms = t.elapsed().as_secs_f64() * 1000.0;
    result.misses.1 = chrominos_net::replay::take_misses();
    chrominos_net::replay::replay_from(None);

    let mut total = 0u64;
    for (&y, &at) in scrolls.iter().zip(&reached) {
        let mut c = case(y);
        c.render_ms = load_ms;
        #[allow(clippy::cast_possible_truncation)]
        let ours = page
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|p| p.render_viewport(at as f32).map(|c| Image::from_canvas(&c)).map_err(|e| e.to_string()));
        c.outcome = ours.map_err(|e| format!("Chrominos: {e}")).and_then(|ours| {
            let _ = ours.save_png(&out.join(&c.chrominos_png));
            let reference = Image::load_png(&out.join(&c.chrome_png)).map_err(|e| e.to_string())?;
            let (stats, vis) = diff::diff(&reference, &ours, tolerance);
            let _ = vis.save_png(&out.join(&c.diff_png));
            total += stats.changed;
            result.pixels += stats.pixels;
            Ok(stats)
        });
        result.cases.push(c);
    }
    if result.cases.iter().all(|c| c.outcome.is_ok()) {
        result.changed = Some(total);
    }
    result
}
