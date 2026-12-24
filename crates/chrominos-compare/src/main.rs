//! `chrominos-compare` — renders pages with both Google Chrome (headless) and
//! Chrominos, diffs the viewports pixel by pixel, and writes a side-by-side
//! HTML report.
//!
//! ```text
//! cargo run -p chrominos-compare --release                      # all tests/pages
//! cargo run -p chrominos-compare --release -- pages --filter text --check
//! cargo run -p chrominos-compare --release -- url https://example.com
//! cargo run -p chrominos-compare --release -- diff chrome.png ours.png
//! cargo run -p chrominos-compare --release -- record --filter wikipedia
//! cargo run -p chrominos-compare --release -- sites --check
//! ```
//!
//! `record` and `sites` serve the top-site parity goal (FR-CMP-7, see
//! [`sites`]): Chrome records each home page once, then both browsers
//! replay the same recording and the viewports are compared exactly.
//!
//! Each page may declare its mismatch budget (percent of pixels):
//! `<meta name="chrominos-max-mismatch" content="1.5">`. With `--check`, the
//! process exits non-zero if any page exceeds its budget, so the harness can
//! gate CI.

mod cdp;
mod chrome;
mod diff;
mod report;
mod sites;

use chrominos_engine::{Page, Viewport};
use chrominos_gfx::Image;
use clap::{Parser, Subcommand};
use report::CaseResult;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

#[derive(Parser)]
#[command(version, about = "Compare Chrominos rendering against Google Chrome")]
struct Cli {
    #[command(subcommand)]
    command: Option<Cmd>,
    /// Report output directory.
    #[arg(long, global = true, default_value = "target/compare")]
    out: PathBuf,
    /// Viewport width.
    #[arg(long, global = true, default_value_t = 800)]
    width: u32,
    /// Viewport height.
    #[arg(long, global = true, default_value_t = 600)]
    height: u32,
    /// Per-channel difference tolerated before a pixel counts as mismatched.
    #[arg(long, global = true, default_value_t = 24)]
    tolerance: u8,
    /// Chrome executable (default: auto-detect, or $CHROME_PATH).
    #[arg(long, global = true)]
    chrome: Option<PathBuf>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Compare every `*.html` page in a directory (the default command).
    Pages {
        /// Directory of test pages.
        #[arg(long, default_value = "tests/pages")]
        dir: PathBuf,
        /// Only run pages whose name contains this string.
        #[arg(long)]
        filter: Option<String>,
        /// Default mismatch budget in percent for pages without a meta tag.
        #[arg(long, default_value_t = 5.0)]
        budget: f64,
        /// Exit with an error if any page exceeds its budget.
        #[arg(long)]
        check: bool,
        /// Parallel Chrome instances.
        #[arg(long, default_value_t = 4)]
        jobs: usize,
    },
    /// Compare an arbitrary URL.
    Url {
        /// The URL (or local path).
        url: String,
    },
    /// Record the listed sites' home pages with Chrome (FR-CMP-7). Loads
    /// home pages only: never searches.
    Record {
        /// Only sites whose name contains this string.
        #[arg(long)]
        filter: Option<String>,
        /// The site list.
        #[arg(long, default_value = "tests/sites/sites.json")]
        list: PathBuf,
        /// Where recordings live, one directory per site.
        #[arg(long, default_value = "recordings")]
        recordings: PathBuf,
    },
    /// Replay each recorded site to Chrome and Chrominos and count the
    /// changed pixels (FR-CMP-7).
    Sites {
        /// Only sites whose name contains this string.
        #[arg(long)]
        filter: Option<String>,
        /// The site list.
        #[arg(long, default_value = "tests/sites/sites.json")]
        list: PathBuf,
        /// Where recordings live, one directory per site.
        #[arg(long, default_value = "recordings")]
        recordings: PathBuf,
        /// Exit with an error if any site exceeds its budget.
        #[arg(long)]
        check: bool,
        /// Lower each site's budget to what it measured (never raises one).
        #[arg(long)]
        update_budgets: bool,
    },
    /// Diff two existing PNG files (e.g. browser UI screenshots).
    Diff {
        /// Reference image.
        reference: PathBuf,
        /// Candidate image.
        candidate: PathBuf,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if let Err(e) = std::fs::create_dir_all(&cli.out) {
        eprintln!("cannot create {}: {e}", cli.out.display());
        return ExitCode::FAILURE;
    }
    let cmd = cli.command.unwrap_or(Cmd::Pages { dir: PathBuf::from("tests/pages"), filter: None, budget: 5.0, check: false, jobs: 4 });
    let opts = Opts { out: cli.out.clone(), width: cli.width, height: cli.height, tolerance: cli.tolerance };

    if let Cmd::Diff { reference, candidate } = &cmd {
        return run_diff(&opts, reference, candidate);
    }

    let Some(chrome) = cli.chrome.or_else(chrome::find_chrome) else {
        eprintln!("Google Chrome / Chromium not found; set CHROME_PATH or pass --chrome");
        return ExitCode::FAILURE;
    };
    let version = chrome::chrome_version(&chrome).unwrap_or_else(|| "unknown Chrome".into());
    eprintln!("using {version}");

    if let Cmd::Record { filter, list, recordings } = &cmd {
        return run_record(&chrome, filter.as_deref(), list, recordings);
    }
    if let Cmd::Sites { filter, list, recordings, check, update_budgets } = &cmd {
        return run_sites(&opts, &chrome, &version, filter.as_deref(), list, recordings, *check, *update_budgets);
    }

    let (cases, check) = match cmd {
        Cmd::Pages { dir, filter, budget, check, jobs } => {
            let pages = match list_pages(&dir, filter.as_deref()) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("cannot read {}: {e}", dir.display());
                    return ExitCode::FAILURE;
                }
            };
            (run_parallel(&opts, &chrome, &pages, budget, jobs.max(1)), check)
        }
        Cmd::Url { url } => {
            let Ok(u) = chrominos_engine::fixup_url(&url) else {
                eprintln!("invalid URL: {url}");
                return ExitCode::FAILURE;
            };
            let name = sanitize(u.host_str().unwrap_or("page"));
            (vec![run_case(&opts, &chrome, &name, u.as_str(), 100.0)], false)
        }
        Cmd::Diff { .. } | Cmd::Record { .. } | Cmd::Sites { .. } => unreachable!(),
    };

    if let Err(e) = report::write(&opts.out, &cases, &version, (opts.width, opts.height)) {
        eprintln!("failed to write report: {e}");
        return ExitCode::FAILURE;
    }
    for c in &cases {
        match &c.outcome {
            Ok(s) => eprintln!(
                "{:<5} {:<32} mismatch {:>6.2}% (budget {:>5.2}%)  mae {:>5.2}  render {:>6.1} ms",
                if c.passed() { "PASS" } else { "FAIL" },
                c.name,
                s.mismatch_percent,
                c.budget_percent,
                s.mean_abs_error,
                c.render_ms
            ),
            Err(e) => eprintln!("ERROR {:<32} {e}", c.name),
        }
    }
    let report = opts.out.join("index.html");
    eprintln!("report: {}", report.canonicalize().unwrap_or(report).display());
    if check && cases.iter().any(|c| !c.passed()) { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

struct Opts {
    out: PathBuf,
    width: u32,
    height: u32,
    tolerance: u8,
}

fn sanitize(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect()
}

fn list_pages(dir: &Path, filter: Option<&str>) -> std::io::Result<Vec<PathBuf>> {
    let mut pages: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "html"))
        .filter(|p| filter.is_none_or(|f| p.file_stem().is_some_and(|s| s.to_string_lossy().contains(f))))
        .collect();
    pages.sort();
    Ok(pages)
}

/// Reads `<meta name="chrominos-max-mismatch" content="N">` from a page.
fn page_budget(html: &str, default: f64) -> f64 {
    let doc = chrominos_html::parse(html);
    doc.descendants(doc.root())
        .filter_map(|n| doc.node(n).as_element())
        .filter(|e| e.local_name == "meta" && e.attr("name") == Some("chrominos-max-mismatch"))
        .find_map(|e| e.attr("content")?.trim().parse().ok())
        .unwrap_or(default)
}

fn run_parallel(opts: &Opts, chrome: &Path, pages: &[PathBuf], default_budget: f64, jobs: usize) -> Vec<CaseResult> {
    let mut results: Vec<Option<CaseResult>> = vec![None; pages.len()];
    let next = std::sync::atomic::AtomicUsize::new(0);
    let slots = std::sync::Mutex::new(&mut results);
    std::thread::scope(|s| {
        for _ in 0..jobs.min(pages.len()) {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(page) = pages.get(i) else { break };
                    let abs = page.canonicalize().unwrap_or_else(|_| page.clone());
                    let name = page.file_stem().map_or_else(|| format!("page{i}"), |s| s.to_string_lossy().into_owned());
                    let budget = std::fs::read_to_string(page).map_or(default_budget, |h| page_budget(&h, default_budget));
                    let url = chrominos_engine::fixup_url(&abs.to_string_lossy()).map(|u| u.to_string()).unwrap_or_default();
                    let r = run_case(opts, chrome, &name, &url, budget);
                    slots.lock().expect("results poisoned")[i] = Some(r);
                }
            });
        }
    });
    results.into_iter().flatten().collect()
}

fn run_case(opts: &Opts, chrome: &Path, name: &str, url: &str, budget: f64) -> CaseResult {
    let chrome_png = format!("{name}.chrome.png");
    let ours_png = format!("{name}.chrominos.png");
    let diff_png = format!("{name}.diff.png");
    let mut result = CaseResult {
        name: name.to_owned(),
        url: url.to_owned(),
        chrome_png: chrome_png.clone(),
        chrominos_png: ours_png.clone(),
        diff_png: diff_png.clone(),
        outcome: Err(String::new()),
        budget_percent: budget,
        render_ms: 0.0,
    };
    let profile = std::env::temp_dir().join(format!("chrominos-compare-profile-{name}"));
    if let Err(e) = chrome::screenshot(chrome, url, opts.width, opts.height, &opts.out.join(&chrome_png), &profile) {
        result.outcome = Err(e);
        return result;
    }
    let t = Instant::now();
    let page = chrominos_engine::fixup_url(url)
        .map_err(|e| e.to_string())
        .and_then(|u| Page::load(&u, Viewport::new(opts.width, opts.height)).map_err(|e| e.to_string()));
    // `CHROMINOS_GPU=1`: rasterised on the GPU (ADR-0036).
    let rendered = page.and_then(|p| match gpu() {
        Some(g) => Ok(gpu_render(g, &p, name, opts.width, opts.height)),
        None => p.render_viewport(0.0).map(|c| Image::from_canvas(&c)).map_err(|e| e.to_string()),
    });
    result.render_ms = t.elapsed().as_secs_f64() * 1000.0;
    let ours = match rendered {
        Ok(c) => c,
        Err(e) => {
            result.outcome = Err(format!("Chrominos failed: {e}"));
            return result;
        }
    };
    let _ = ours.save_png(&opts.out.join(&ours_png));
    result.outcome = Image::load_png(&opts.out.join(&chrome_png)).map_err(|e| e.to_string()).map(|reference| {
        let (stats, vis) = diff::diff(&reference, &ours, opts.tolerance);
        let _ = vis.save_png(&opts.out.join(&diff_png));
        stats
    });
    result
}

/// The GPU rasteriser, when `CHROMINOS_GPU=1` asks for it.
fn gpu() -> Option<&'static std::sync::Mutex<chrominos_gpu::GpuRaster>> {
    static GPU: std::sync::OnceLock<Option<std::sync::Mutex<chrominos_gpu::GpuRaster>>> = std::sync::OnceLock::new();
    GPU.get_or_init(|| {
        if std::env::var_os("CHROMINOS_GPU").is_none_or(|v| v == "0") {
            return None;
        }
        let g = chrominos_gpu::GpuRaster::new();
        eprintln!("GPU rasterisation: {}", g.as_ref().map_or("no GPU found", chrominos_gpu::GpuRaster::adapter));
        g.map(std::sync::Mutex::new)
    })
    .as_ref()
}

/// The page's viewport rasterised on the GPU, as `render_viewport` draws
/// it on the CPU.
fn gpu_render(gpu: &std::sync::Mutex<chrominos_gpu::GpuRaster>, page: &Page, name: &str, width: u32, height: u32) -> Image {
    let mut g = gpu.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let painter = page.painter();
    let embed = |c: &mut chrominos_gfx::Canvas, id: usize, area: chrominos_gfx::RectF| painter.paint_embed(c, id, area);
    let list = page.display_list();
    let fonts = chrominos_text::FontContext::global();
    let white = chrominos_gfx::Color::WHITE;
    // As the window draws it: in tiles where the page allows (stage 2).
    let tiled = chrominos_gpu::can_tile(list);
    #[allow(clippy::cast_precision_loss)]
    let clip = chrominos_gfx::RectF::new(0.0, 0.0, width as f32, height as f32);
    let mut rgba = if tiled {
        let page = chrominos_gpu::TiledPage {
            list,
            scale: 1.0,
            origin: (0.0, 0.0),
            scroll_y: 0.0,
            clip,
            embed: Some(&embed),
            video_holes: false,
            invalid: None,
        };
        let overlay = chrominos_gpu::Pass {
            list,
            scale: 1.0,
            dx: 0.0,
            dy: 0.0,
            scroll_y: 0.0,
            clip: Some(clip),
            embed: Some(&embed),
            video_holes: false,
            layer: chrominos_gpu::Layering::Overlay,
        };
        g.draw_tiled(&page, &[overlay], fonts, width, height, white);
        g.read_frame()
    } else {
        let pass = chrominos_gpu::Pass {
            list,
            scale: 1.0,
            dx: 0.0,
            dy: 0.0,
            scroll_y: 0.0,
            clip: None,
            embed: Some(&embed),
            video_holes: false,
            layer: chrominos_gpu::Layering::All,
        };
        g.render(&[pass], fonts, width, height, white)
    };
    let s = g.stats();
    if !s.fallback.is_empty() || s.embeds > 0 || !tiled {
        eprintln!(
            "[gpu] {name}: {}; {} native, fallback {:?}, {} embeds left out",
            if tiled { "tiled" } else { "not tileable" },
            s.native,
            s.fallback,
            s.embeds
        );
    }
    // Straight alpha, as `Image` holds it.
    for px in rgba.chunks_mut(4) {
        let a = u16::from(px[3]);
        if a > 0 && a < 255 {
            for c in &mut px[..3] {
                *c = u8::try_from((u16::from(*c) * 255 + a / 2) / a).unwrap_or(255);
            }
        }
    }
    Image { width, height, rgba }
}

fn run_record(chrome: &Path, filter: Option<&str>, list: &Path, recordings: &Path) -> ExitCode {
    let list = match sites::SiteList::load(list) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let mut failed = false;
    for site in list.sites(filter) {
        eprint!("recording {:<12} {} … ", site.name, site.url);
        match sites::record(chrome, &site, &recordings.join(&site.name), list.viewport()) {
            Ok(summary) => eprintln!("{summary}"),
            Err(e) => {
                failed = true;
                eprintln!("ERROR {e}");
            }
        }
    }
    if failed { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

#[allow(clippy::too_many_arguments)]
fn run_sites(
    opts: &Opts,
    chrome: &Path,
    version: &str,
    filter: Option<&str>,
    list_path: &Path,
    recordings: &Path,
    check: bool,
    update: bool,
) -> ExitCode {
    let mut list = match sites::SiteList::load(list_path) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let viewport = list.viewport();
    let scrolls = list.scrolls();
    let results: Vec<sites::SiteResult> = list
        .sites(filter)
        .iter()
        .map(|site| sites::compare(chrome, site, &recordings.join(&site.name), &opts.out, viewport, &scrolls, opts.tolerance))
        .collect();
    let cases: Vec<CaseResult> = results.iter().flat_map(|r| r.cases.iter().cloned()).collect();
    if let Err(e) = report::write(&opts.out, &cases, version, viewport) {
        eprintln!("failed to write report: {e}");
        return ExitCode::FAILURE;
    }
    for r in &results {
        let budget = r.site.budget.map_or_else(|| "none".to_owned(), |b| b.to_string());
        match r.changed {
            #[allow(clippy::cast_precision_loss)]
            Some(px) => eprintln!(
                "{:<5} {:<12} changed {:>9} px ({:>6.2}%)  budget {:>9}  unrecorded requests: chrome {}, chrominos {}",
                if r.passed() { "PASS" } else { "FAIL" },
                r.site.name,
                px,
                px as f64 * 100.0 / r.pixels.max(1) as f64,
                budget,
                r.misses.0.len(),
                r.misses.1.len()
            ),
            None => {
                eprintln!("ERROR {:<12} {}", r.site.name, r.cases.iter().find_map(|c| c.outcome.as_ref().err()).map_or("", String::as_str))
            }
        }
        for m in r.misses.1.iter().take(5) {
            eprintln!("      chrominos asked for unrecorded {m}");
        }
    }
    if update {
        let measured: Vec<(String, u64)> = results.iter().filter_map(|r| Some((r.site.name.clone(), r.changed?))).collect();
        match list.shrink_budgets(&measured) {
            Ok(changed) if !changed.is_empty() => eprintln!("budgets lowered: {}", changed.join(", ")),
            Ok(_) => {}
            Err(e) => eprintln!("cannot write {}: {e}", list_path.display()),
        }
    }
    let report = opts.out.join("index.html");
    eprintln!("report: {}", report.canonicalize().unwrap_or(report).display());
    if check && results.iter().any(|r| !r.passed()) { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

fn run_diff(opts: &Opts, reference: &Path, candidate: &Path) -> ExitCode {
    let (a, b) = match (Image::load_png(reference), Image::load_png(candidate)) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(e), _) | (_, Err(e)) => {
            eprintln!("cannot load images: {e}");
            return ExitCode::FAILURE;
        }
    };
    let (stats, vis) = diff::diff(&a, &b, opts.tolerance);
    for (src, name) in [(&a, "reference.png"), (&b, "candidate.png"), (&vis, "diff.png")] {
        let _ = src.save_png(&opts.out.join(name));
    }
    let case = CaseResult {
        name: "diff".into(),
        url: format!("{} vs {}", reference.display(), candidate.display()),
        chrome_png: "reference.png".into(),
        chrominos_png: "candidate.png".into(),
        diff_png: "diff.png".into(),
        outcome: Ok(stats),
        budget_percent: 100.0,
        render_ms: 0.0,
    };
    let _ = report::write(&opts.out, &[case], "reference image", (a.width, a.height));
    eprintln!(
        "mismatch {:.2}%  mae {:.2}{}",
        stats.mismatch_percent,
        stats.mean_abs_error,
        if stats.size_mismatch { "  (sizes differ; compared the overlap)" } else { "" }
    );
    ExitCode::SUCCESS
}
