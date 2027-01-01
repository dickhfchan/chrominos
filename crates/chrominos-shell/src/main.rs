//! `chrominos` — the Chrominos browser.
//!
//! ```text
//! chrominos [URL]                                  open a browser window
//! chrominos render URL -o page.png                 render the viewport headlessly
//! chrominos screenshot-ui URL -o window.png        render the whole window (UI + page) offscreen
//! chrominos dump URL                               print the DOM and fragment tree
//! ```

mod app;
mod browser;
#[cfg(target_os = "macos")]
mod compositor;
mod devtools;
mod dock;
mod downloads;
mod history;
mod bookmarks;
mod dialogs;
mod extensions;
mod prefs;
mod print;
mod task_manager;
mod frame;
#[cfg(target_os = "macos")]
mod present;
#[cfg(target_os = "linux")]
#[path = "present_wayland.rs"]
mod present;
#[cfg(target_os = "linux")]
mod pacer;
mod renderer;

use chrominos_engine::{Page, Viewport};
use chrominos_layout::{BoxFragment, Fragment};
use chrominos_net::Url;
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(name = "chrominos", version, about = "A Chromium-compatible browser written in Rust")]
struct Cli {
    #[command(subcommand)]
    command: Option<Cmd>,
    /// URLs or file paths to open in a window, one tab each.
    urls: Vec<String>,
    /// Serve the Chrome DevTools Protocol on this port, as Chrome's flag
    /// of the same name does (ADR-0041).
    #[arg(long)]
    remote_debugging_port: Option<u16>,
    /// Open DevTools for the first tab once it has loaded, as Chrome's
    /// flag of the same name does.
    #[arg(long)]
    auto_open_devtools_for_tabs: bool,
    /// Load these unpacked extensions (comma-separated folders) for this
    /// run, as Chromium's flag of the same name does (ADR-0062).
    #[arg(long, value_delimiter = ',')]
    load_extension: Vec<std::path::PathBuf>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Render a page's viewport to PNG without opening a window.
    Render {
        /// URL or path.
        url: String,
        /// Output PNG.
        #[arg(short, long, default_value = "page.png")]
        output: PathBuf,
        /// Viewport width.
        #[arg(long, default_value_t = 800)]
        width: u32,
        /// Viewport height.
        #[arg(long, default_value_t = 600)]
        height: u32,
        /// Capture the whole document height instead of one viewport.
        #[arg(long)]
        full_page: bool,
        /// Print per-stage timings.
        #[arg(long)]
        timings: bool,
        /// Also save the page as it is after its scripts to this directory
        /// (`page.html` and `res/`), to render in Chrome from the file.
        #[arg(long)]
        save: Option<PathBuf>,
    },
    /// Render the full browser window (UI + content) offscreen, for
    /// comparison with a Chrome window capture.
    ScreenshotUi {
        /// URL or path.
        url: String,
        /// Output PNG.
        #[arg(short, long, default_value = "window.png")]
        output: PathBuf,
        /// Window width (CSS px).
        #[arg(long, default_value_t = 1200)]
        width: u32,
        /// Window height (CSS px).
        #[arg(long, default_value_t = 860)]
        height: u32,
        /// Device scale factor.
        #[arg(long, default_value_t = 1.0)]
        scale: f32,
        /// Show the app menu open.
        #[arg(long)]
        menu: bool,
        /// Also open one of its submenus: find-and-edit, cast-save-share,
        /// more-tools or help.
        #[arg(long)]
        submenu: Option<String>,
        /// Open the find bar searching for this.
        #[arg(long)]
        find: Option<String>,
        /// Then press Enter in it this many times (next match).
        #[arg(long, default_value_t = 0)]
        find_next: u32,
        /// Show the bookmark bubble, as after ⌘D on the page.
        #[arg(long)]
        bookmark: bool,
        /// Show the "Bookmark all tabs" dialog, as after ⇧⌘D.
        #[arg(long)]
        bookmark_all: bool,
        /// Write the Task manager's table (sampled twice, a second apart)
        /// instead of the window.
        #[arg(long)]
        task_manager: bool,
        /// Show the "Create QR code" bubble for the page.
        #[arg(long)]
        qr: bool,
        /// Show the "Name this window" prompt with this name in it.
        #[arg(long)]
        name_window: Option<String>,
        /// Show the bookmarks bar with the bookmarks in this Chrome
        /// `Bookmarks` file.
        #[arg(long)]
        bookmarks: Option<PathBuf>,
        /// Open the bar's drop-down for this button (0-based), or the
        /// » with `overflow`, or `all`.
        #[arg(long)]
        bar_menu: Option<String>,
    },
    /// Print the DOM tree and the laid-out fragment tree.
    Dump {
        /// URL or path.
        url: String,
        /// Viewport width.
        #[arg(long, default_value_t = 800)]
        width: u32,
    },
}

fn parse_url(s: &str) -> Result<Url, String> {
    chrominos_engine::fixup_url(s).map_err(|e| e.to_string())
}

fn main() -> ExitCode {
    // Started by the browser to decode video on the GPU (ADR-0082).
    #[cfg(target_os = "linux")]
    if std::env::args_os().nth(1).is_some_and(|a| a == chrominos_engine::DECODER_ARGUMENT) {
        chrominos_engine::decoder_process();
        return ExitCode::SUCCESS;
    }
    let cli = Cli::parse();
    if let Some(dir) = cache_dir() {
        chrominos_net::enable_disk_cache(&dir);
        chrominos_engine::enable_bytecode_cache(Some(&dir));
    }
    let result = match cli.command {
        None => {
            // The settings first: they say what to open (none kept in
            // Incognito).
            prefs::init(cookie_file().map(|f| f.with_file_name("Preferences")));
            let urls: Result<Vec<Url>, String> = if cli.urls.is_empty() {
                let (startup, pages) = prefs::startup();
                let pages: Vec<Url> = match startup {
                    prefs::Startup::NewTabPage => Vec::new(),
                    _ => pages.iter().filter_map(|u| Url::parse(u).ok()).collect(),
                };
                if pages.is_empty() { Url::parse(browser::NEW_TAB_URL).map(|u| vec![u]).map_err(|e| e.to_string()) } else { Ok(pages) }
            } else {
                cli.urls.iter().map(|u| parse_url(u)).collect()
            };
            chrominos_engine::set_interactive_loads(true);
            // The window keeps its logins across restarts; headless
            // renders and comparisons start with no cookies.
            if let Some(file) = cookie_file() {
                chrominos_net::enable_cookie_store(&file);
                // localStorage beside the cookies, kept or not with them.
                chrominos_engine::enable_local_storage(&file.with_file_name("Local Storage.json"));
                // IndexedDB databases too, one file per origin.
                chrominos_engine::enable_indexed_db(&file.with_file_name("IndexedDB"));
            }
            // The download list beside them too (none in Incognito).
            // The download list and history beside them too (none in
            // Incognito).
            let profile = app::Profile { downloads: cookie_file().map(|f| f.with_file_name("Downloads.json")), history: cookie_file().map(|f| f.with_file_name("History.json")), bookmarks: cookie_file().map(|f| f.with_file_name("Bookmarks")), extensions: cookie_file().and_then(|f| f.parent().map(std::path::Path::to_path_buf)), load_extensions: cli.load_extension.clone() };
            let r = urls.and_then(|u| app::run(u, cli.remote_debugging_port, cli.auto_open_devtools_for_tabs, profile).map_err(|e| e.to_string()));
            chrominos_net::save_cookies();
            chrominos_engine::save_local_storage();
            chrominos_engine::save_indexed_db();
            r
        }
        Some(Cmd::Render { url, output, width, height, full_page, timings, save }) => render(&url, &output, width, height, full_page, timings, save.as_deref()),
        Some(Cmd::ScreenshotUi { url, output, width, height, scale, menu, submenu, find, find_next, bookmark, bookmark_all, name_window, task_manager, qr, bookmarks, bar_menu }) => {
            if let Some(file) = bookmarks {
                bookmarks::init(Some(file), Box::new(|| ()));
            }
            screenshot_ui(&url, &output, width, height, scale, (menu, submenu.as_deref()), (find.as_deref().map(|q| (q, find_next)), bookmark, bar_menu.as_deref()), (bookmark_all, name_window.as_deref(), task_manager, qr))
        }
        Some(Cmd::Dump { url, width }) => dump(&url, width),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("chrominos: {e}");
            ExitCode::FAILURE
        }
    }
}

fn render(
    url: &str,
    output: &std::path::Path,
    width: u32,
    height: u32,
    full_page: bool,
    timings: bool,
    save: Option<&std::path::Path>,
) -> Result<(), String> {
    let url = parse_url(url)?;
    let start = std::time::Instant::now();
    let first_paint = std::sync::Mutex::new(None);
    let mut page = if url.scheme() == "chrominos" {
        browser::internal_page(&url, Viewport::new(width, height))
    } else {
        Page::load_progressive(&url, None, Viewport::new(width, height), |_| {
            first_paint.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get_or_insert(start.elapsed());
        })
        .map_err(|e| e.to_string())?
    };
    let loaded = start.elapsed();
    if full_page {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let h = page.document_height().ceil() as u32;
        // Keep the layout viewport; only the capture area grows.
        let mut c = chrominos_gfx::Canvas::new(width, h.max(height)).map_err(|e| e.to_string())?;
        c.clear(chrominos_gfx::Color::WHITE);
        page.paint_into(&mut c, 0.0, 0.0, 0.0);
        c.save_png(output).map_err(|e| e.to_string())?;
    } else {
        page.set_viewport(Viewport::new(width, height));
        page.render_viewport(0.0).map_err(|e| e.to_string())?.save_png(output).map_err(|e| e.to_string())?;
    }
    if timings {
        let t = page.timings();
        let first = first_paint
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .map_or_else(|| "none (no scripts)".to_owned(), |d| format!("{:.2}s", d.as_secs_f32()));
        eprintln!("first paint {first}  loaded {:.2}s", loaded.as_secs_f32());
        eprintln!("parse {:?}  style {:?}  layout {:?}  paint {:?}", t.parse, t.style, t.layout, t.paint);
    }
    if let Some(dir) = save {
        let path = chrominos_engine::save::save_page(&page, dir).map_err(|e| e.to_string())?;
        eprintln!("saved {}", path.display());
    }
    eprintln!("wrote {}", output.display());
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn screenshot_ui(url: &str, output: &std::path::Path, width: u32, height: u32, scale: f32, (menu, submenu): (bool, Option<&str>), (find, bookmark, bar_menu): (Option<(&str, u32)>, bool, Option<&str>), (bookmark_all, name_window, task_manager, qr): (bool, Option<&str>, bool, bool)) -> Result<(), String> {
    let url = parse_url(url)?;
    // The bar, as the window shows it: on all pages once there are
    // bookmarks to show.
    let (items, all_bookmarks, any) = bookmarks::bar();
    let mut bar = any.then_some(chrominos_ui::BookmarkBar { items, all_bookmarks, menu: None });
    if let (Some(b), Some(which)) = (&mut bar, bar_menu) {
        use chrominos_ui::BarTarget;
        b.menu = Some(match which {
            "all" => (BarTarget::AllBookmarks, bookmarks::all_bookmarks()),
            "overflow" => (BarTarget::Overflow, b.overflowed(width as f32)),
            i => {
                let i: usize = i.parse().map_err(|_| "--bar-menu takes a button number, overflow or all")?;
                (BarTarget::Item(i), bookmarks::children(b.items.get(i).ok_or("no such button")?.id))
            }
        });
    }
    let top_ui = chrominos_ui::BrowserUi { bookmark_bar: bar.clone(), ..chrominos_ui::BrowserUi::default() };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let top = top_ui.content_top() as u32;
    let mut b = browser::Browser::new(Viewport::new(width, height.saturating_sub(top).max(1)));
    let req = b.new_tab(url.clone());
    let result = browser::execute(&req).map_err(|e| e.to_string());
    b.complete(req.tab_id, req.nav_id, result, &req.url);
    use chrominos_ui::Submenu;
    let submenu = match submenu {
        None => None,
        Some("find-and-edit") => Some(Submenu::FindAndEdit),
        Some("cast-save-share") => Some(Submenu::CastSaveShare),
        Some("more-tools") => Some(Submenu::MoreTools),
        Some("help") => Some(Submenu::Help),
        Some("history") => Some(Submenu::History),
        Some("bookmarks") => Some(Submenu::Bookmarks),
        Some("extensions") => Some(Submenu::Extensions),
        Some(other) => return Err(format!("unknown submenu {other}")),
    };
    let mut ui = chrominos_ui::BrowserUi { menu_open: menu || submenu.is_some(), submenu, bookmark_bar: bar, ..chrominos_ui::BrowserUi::default() };
    b.sync_ui(&mut ui);
    if let Some((query, presses)) = find {
        // As ⌘F, typing the query, then Enter `presses` times.
        let q = query.to_owned();
        let host = b.active_page().ok_or("no page")?;
        let host_id = host.id();
        let scroll = host.call(move |p| {
            p.find(&q, 0);
            for _ in 0..presses {
                p.find(&q, 1);
            }
            p.take_scroll_request()
        });
        // The page's view is published after the job; wait for it.
        let _ = host.call(|_| ());
        let result = host.view().find.map(|r| (r.active, r.total));
        if let Some(Some(y)) = scroll {
            b.scroll_page_to(host_id, y);
            let _ = b.active_page().and_then(|h| h.call(|_| ()));
        }
        ui.find = Some(chrominos_ui::FindBar { field: chrominos_ui::Omnibox { text: query.to_owned(), focused: true, select_all: false }, result });
    }
    if let Some(name) = name_window {
        ui.prompt = Some(chrominos_ui::Prompt::name_window(name));
    }
    if qr {
        ui.qr_bubble = Some(chrominos_ui::QrBubble::new(url.as_str()));
        // `CHROMINOS_QR_SWEEP=dir`: also write the downloaded image for
        // texts of many lengths (every version and mask), to decode.
        if let Some(dir) = std::env::var_os("CHROMINOS_QR_SWEEP") {
            for len in [1usize, 30, 80, 120, 150, 200, 260, 330, 400, 520, 700, 900, 1200, 1500, 1800, 2000] {
                let text: String = (0..len).map(|i| char::from(b"abcdefghijklmnopqrstuvwxyz0123456789/:.?=&"[(i * 7 + len) % 42])).collect();
                let Some(code) = chrominos_ui::qr::QrCode::encode(&text) else { continue };
                let (list, side) = chrominos_ui::qr_image(&code);
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let mut c = chrominos_gfx::Canvas::new(side as u32, side as u32).map_err(|e| e.to_string())?;
                c.draw_display_list(&list, chrominos_text::FontContext::global(), 0.0, 0.0);
                let dir = std::path::Path::new(&dir);
                c.save_png(&dir.join(format!("{len}.png"))).map_err(|e| e.to_string())?;
                std::fs::write(dir.join(format!("{len}.txt")), &text).map_err(|e| e.to_string())?;
            }
        }
    }
    if bookmark_all {
        ui.bookmark_all = Some(chrominos_ui::BookmarkAllDialog {
            name: chrominos_ui::Omnibox { text: "New folder".to_owned(), focused: true, select_all: true },
            folders: bookmarks::folders(),
            folder: bookmarks::BAR,
            scroll: 0,
        });
    }
    if bookmark {
        // As ⌘D: bookmarked in the Bookmarks bar (in memory: headless
        // keeps no profile), the bubble open with the name selected.
        let title = b.active_tab().title();
        let id = bookmarks::add(bookmarks::BAR, &title, url.as_str()).ok_or("bookmarking failed")?;
        ui.bookmarked = true;
        ui.bookmark_bubble = Some(chrominos_ui::BookmarkBubble {
            id,
            added: true,
            name: chrominos_ui::Omnibox { text: title, focused: true, select_all: true },
            folders: bookmarks::folders(),
            folder: bookmarks::BAR,
            folder_open: false,
        });
    }
    if task_manager {
        let tabs: Vec<(u64, String, Option<String>)> = b.tabs.iter().map(|t| (t.id, t.title(), t.page.as_ref().map(renderer::PageHost::thread_name))).collect();
        let mut s = task_manager::Sampler::default();
        s.sample(&tabs);
        std::thread::sleep(std::time::Duration::from_secs(1));
        s.sample(&tabs);
        s.view.selected = Some(1);
        let (w, h) = (640.0, 400.0);
        let list = s.view.paint(w, h, chrominos_text::FontContext::global());
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let mut c = chrominos_gfx::Canvas::new((w * scale) as u32, (h * scale) as u32).map_err(|e| e.to_string())?;
        c.set_scale(scale);
        c.draw_display_list(&list, chrominos_text::FontContext::global(), 0.0, 0.0);
        c.save_png(output).map_err(|e| e.to_string())?;
        eprintln!("wrote {}", output.display());
        return Ok(());
    }
    #[allow(clippy::cast_precision_loss)]
    let canvas = frame::compose(&b, &ui, width as f32, height as f32, scale).map_err(|e| e.to_string())?;
    canvas.save_png(output).map_err(|e| e.to_string())?;
    eprintln!("wrote {}", output.display());
    Ok(())
}

fn dump(url: &str, width: u32) -> Result<(), String> {
    let url = parse_url(url)?;
    let page = Page::load(&url, Viewport::new(width, 600)).map_err(|e| e.to_string())?;
    println!("== DOM ==\n{}", page.document().debug_tree(page.document().root()));
    println!("== Fragments ==");
    if let Some(root) = &page.layout().root {
        dump_fragment(page.document(), root, 0);
    }
    Ok(())
}

fn dump_fragment(doc: &chrominos_dom::Document, f: &BoxFragment, depth: usize) {
    let name = f.node.and_then(|n| doc.node(n).as_element()).map_or_else(|| "(anonymous)".to_owned(), |e| format!("<{}>", e.local_name));
    let r = f.border_box;
    println!("{}{name} {:?} x={} y={} w={} h={}", "  ".repeat(depth), f.kind, r.x, r.y, r.width, r.height);
    for c in &f.children {
        match c {
            Fragment::Box(b) => dump_fragment(doc, b, depth + 1),
            Fragment::Text(t) => {
                println!("{}\"{}\" @ ({:.2}, {:.2}) w={:.2}", "  ".repeat(depth + 1), t.text, t.origin.0, t.origin.1, t.run.width)
            }
            Fragment::Marker(m) => println!("{}marker {:?} {:?}", "  ".repeat(depth + 1), m.shape, m.rect),
        }
    }
}

/// Where the HTTP cache keeps responses between runs (SRS FR-NET-11):
/// `CHROMINOS_CACHE_DIR`, else the platform cache directory. Set
/// `CHROMINOS_CACHE=0` to keep the cache in memory only.
/// The window's cookie store: `CHROMINOS_COOKIES=0` turns it off,
/// `CHROMINOS_PROFILE_DIR` moves it; by default it is in the user's
/// application data (not the cache, which may be cleared).
fn cookie_file() -> Option<std::path::PathBuf> {
    if std::env::var_os("CHROMINOS_COOKIES").is_some_and(|v| v == "0") {
        return None;
    }
    if let Some(dir) = std::env::var_os("CHROMINOS_PROFILE_DIR") {
        return Some(std::path::PathBuf::from(dir).join("Cookies"));
    }
    let home = std::path::PathBuf::from(std::env::var_os("HOME")?);
    let dir = if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Chrominos")
    } else {
        std::env::var_os("XDG_DATA_HOME").map_or_else(|| home.join(".local/share"), Into::into).join("chrominos")
    };
    Some(dir.join("Cookies"))
}

fn cache_dir() -> Option<std::path::PathBuf> {
    if std::env::var_os("CHROMINOS_CACHE").is_some_and(|v| v == "0") {
        return None;
    }
    if let Some(dir) = std::env::var_os("CHROMINOS_CACHE_DIR") {
        return Some(dir.into());
    }
    let home = std::path::PathBuf::from(std::env::var_os("HOME")?);
    Some(if cfg!(target_os = "macos") {
        home.join("Library/Caches/Chrominos")
    } else {
        std::env::var_os("XDG_CACHE_HOME").map_or_else(|| home.join(".cache"), Into::into).join("chrominos")
    })
}
