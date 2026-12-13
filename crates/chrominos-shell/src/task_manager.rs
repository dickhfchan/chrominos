//! The Task manager (⋮ › More tools › Task manager; ADR-0052): a window
//! of its own listing what Chrominos runs, as Chrome's does.
//!
//! Chrominos runs a window's tabs as threads of one process (ADR-0037),
//! and each window as a process. So the tasks are:
//! * "Browser": this process, with its memory footprint (the measure
//!   Chrome shows) and its CPU less the tabs';
//! * "Tab: <title>": each tab's page thread, with that thread's CPU;
//! * "Browser: other window": each other Chrominos window's process.
//!
//! Values are sampled every second. End process stops a tab's page,
//! leaving Chrome's "Aw, Snap!" page in the tab, or ends another window's
//! process. The browser itself cannot be ended, as in Chrome.

use chrominos_ui::{TaskManagerView, TaskRow};
use std::collections::HashMap;
use std::num::NonZeroU32;
use std::rc::Rc;
use std::time::Instant;
use winit::dpi::LogicalSize;
use winit::event_loop::ActiveEventLoop;
use winit::window::Window;

/// What each row stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Task {
    /// This process.
    Browser,
    /// A tab, by tab id.
    Tab(u64),
    /// Another window's process.
    Process(i32),
}

/// The open Task manager.
pub struct TaskManager {
    /// Its window.
    pub window: Rc<Window>,
    surface: softbuffer::Surface<Rc<Window>, Rc<Window>>,
    _context: softbuffer::Context<Rc<Window>>,
    /// The table and what it shows.
    pub s: Sampler,
    /// The pointer, window CSS px.
    pub cursor: (f32, f32),
    /// Tells the ticking thread to stop.
    alive: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for TaskManager {
    fn drop(&mut self) {
        self.alive.store(false, std::sync::atomic::Ordering::Relaxed);
    }
}

impl TaskManager {
    /// Opens the window; `tick` is called every second while it is open.
    pub fn open(event_loop: &ActiveEventLoop, tick: impl Fn() -> bool + Send + 'static) -> Option<Self> {
        let attrs = Window::default_attributes().with_title("Task Manager - Chrominos").with_inner_size(LogicalSize::new(640.0, 400.0)).with_min_inner_size(LogicalSize::new(420.0, 200.0));
        let window = Rc::new(event_loop.create_window(attrs).ok()?);
        let context = softbuffer::Context::new(Rc::clone(&window)).ok()?;
        let surface = softbuffer::Surface::new(&context, Rc::clone(&window)).ok()?;
        let alive = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let a = std::sync::Arc::clone(&alive);
        std::thread::Builder::new()
            .name("task-manager".into())
            .spawn(move || {
                while a.load(std::sync::atomic::Ordering::Relaxed) {
                    std::thread::sleep(std::time::Duration::from_secs(1));
                    if !a.load(std::sync::atomic::Ordering::Relaxed) || !tick() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self { window, surface, _context: context, s: Sampler::default(), cursor: (0.0, 0.0), alive })
    }

    /// The window's size in CSS px.
    pub fn size(&self) -> (f32, f32) {
        let s = self.window.inner_size();
        let k = self.window.scale_factor();
        #[allow(clippy::cast_possible_truncation)]
        ((f64::from(s.width) / k) as f32, (f64::from(s.height) / k) as f32)
    }

    /// Draws the table.
    pub fn redraw(&mut self) {
        let (w, h) = self.size();
        let size = self.window.inner_size();
        let (Some(pw), Some(ph)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else { return };
        let list = self.s.view.paint(w, h, chrominos_text::FontContext::global());
        let Ok(mut canvas) = chrominos_gfx::Canvas::new(pw.get(), ph.get()) else { return };
        #[allow(clippy::cast_possible_truncation)]
        canvas.set_scale(self.window.scale_factor() as f32);
        canvas.draw_display_list(&list, chrominos_text::FontContext::global(), 0.0, 0.0);
        if self.surface.resize(pw, ph).is_err() {
            return;
        }
        let Ok(mut buf) = self.surface.buffer_mut() else { return };
        for (px, rgba) in buf.iter_mut().zip(canvas.data().as_chunks::<4>().0) {
            *px = (u32::from(rgba[0]) << 16) | (u32::from(rgba[1]) << 8) | u32::from(rgba[2]);
        }
        let _ = buf.present();
    }
}

/// The tasks and their values, sampled again each second.
#[derive(Default)]
pub struct Sampler {
    /// The table.
    pub view: TaskManagerView,
    /// What each row of `view` is.
    pub tasks: Vec<Task>,
    /// CPU times (ns) last sampled, by thread name or process, and when.
    last: Option<(Instant, HashMap<String, u64>)>,
}

impl Sampler {
    /// Samples the values again. `tabs` are the window's tabs: id, title
    /// and page thread name.
    pub fn sample(&mut self, tabs: &[(u64, String, Option<String>)]) {
        let now = Instant::now();
        let pid = std::process::id().cast_signed();
        let threads = sys::thread_times();
        let mut times: HashMap<String, u64> = threads.iter().cloned().collect();
        let own = sys::process(pid);
        times.insert(format!("pid {pid}"), own.map_or(0, |p| p.cpu_ns));
        let others: Vec<i32> = sys::other_chrominos_processes();
        let other_info: Vec<(i32, Option<sys::ProcInfo>)> = others.iter().map(|&p| (p, sys::process(p))).collect();
        for (p, info) in &other_info {
            times.insert(format!("pid {p}"), info.map_or(0, |i| i.cpu_ns));
        }
        let cpu = |key: &str| -> Option<f32> {
            let (t0, prev) = self.last.as_ref()?;
            let wall = now.duration_since(*t0).as_nanos();
            let d = times.get(key)?.saturating_sub(*prev.get(key)?);
            #[allow(clippy::cast_precision_loss)]
            Some((d as f64 / wall.max(1) as f64 * 100.0) as f32)
        };
        let mut rows = Vec::new();
        let mut tasks = Vec::new();
        let tab_cpu: Vec<Option<f32>> = tabs.iter().map(|(_, _, thread)| thread.as_deref().and_then(cpu)).collect();
        let browser_cpu = cpu(&format!("pid {pid}")).map(|c| (c - tab_cpu.iter().flatten().sum::<f32>()).max(0.0));
        rows.push(TaskRow { title: "Browser".into(), memory: own.map(|p| p.footprint), cpu: browser_cpu, network: None, pid: Some(pid), group_start: true, endable: false });
        tasks.push(Task::Browser);
        for ((id, title, _), c) in tabs.iter().zip(tab_cpu) {
            rows.push(TaskRow { title: format!("Tab: {title}"), memory: None, cpu: c, network: None, pid: None, group_start: false, endable: true });
            tasks.push(Task::Tab(*id));
        }
        for (p, info) in other_info {
            rows.push(TaskRow { title: "Browser: other window".into(), memory: info.map(|i| i.footprint), cpu: cpu(&format!("pid {p}")), network: None, pid: Some(p), group_start: true, endable: true });
            tasks.push(Task::Process(p));
        }
        // The selection follows its task.
        let chosen = self.view.selected.and_then(|i| self.tasks.get(i)).copied();
        self.view.selected = chosen.and_then(|t| tasks.iter().position(|&u| u == t));
        self.view.rows = rows;
        self.tasks = tasks;
        self.last = Some((now, times));
    }

}

/// The page shown in a tab whose page was ended: Chrome's "Aw, Snap!"
/// with `RESULT_CODE_KILLED` and Reload.
#[must_use]
pub fn ended_page(url: Option<&chrominos_net::Url>, title: &str, viewport: chrominos_engine::Viewport) -> chrominos_engine::Page {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;");
    let html = format!(
        r##"<!DOCTYPE html><title>{t}</title>
<style>body{{font-family:system-ui,sans-serif;color:#202124;margin:0;font-size:15px}}
main{{max-width:600px;margin:14vh auto 0;padding:0 24px}} h1{{font-size:24px;font-weight:500;margin:24px 0 16px}}
p{{color:#5f6368;line-height:20px;margin:0 0 8px}} .code{{font-size:12px;text-transform:uppercase;margin-top:16px}}
button{{margin-top:48px;background:#1a73e8;color:#fff;border:0;border-radius:4px;padding:8px 16px;font:500 14px system-ui,sans-serif}}
.face{{width:72px;height:72px}}</style>
<main><svg class="face" viewBox="0 0 72 72"><rect x="6" y="10" width="60" height="52" rx="4" fill="none" stroke="#757575" stroke-width="4"/>
<circle cx="25" cy="31" r="4" fill="#757575"/><circle cx="47" cy="31" r="4" fill="#757575"/>
<path d="M24 50q12-10 24 0" fill="none" stroke="#757575" stroke-width="4"/></svg>
<h1>Aw, Snap!</h1><p>Something went wrong while displaying this webpage.</p>
<p class="code">Error code: RESULT_CODE_KILLED</p>
<button onclick="location.reload()">Reload</button></main>"##,
        t = esc(title)
    );
    chrominos_engine::Page::from_html(&html, url.cloned(), viewport)
}

/// Ends another Chrominos window's process (End process on its row).
pub fn end_process(pid: i32) {
    sys::terminate(pid);
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod sys {
    use std::ffi::{c_int, c_void};

    #[derive(Clone, Copy, Debug)]
    pub struct ProcInfo {
        /// Memory footprint, bytes (`ri_phys_footprint`).
        pub footprint: u64,
        /// User and system CPU time, ns.
        pub cpu_ns: u64,
    }

    /// `rusage_info_v2` (sys/resource.h).
    #[repr(C)]
    #[derive(Default)]
    struct RusageInfoV2 {
        uuid: [u8; 16],
        user_time: u64,
        system_time: u64,
        pkg_idle_wkups: u64,
        interrupt_wkups: u64,
        pageins: u64,
        wired_size: u64,
        resident_size: u64,
        phys_footprint: u64,
        proc_start_abstime: u64,
        proc_exit_abstime: u64,
        child_user_time: u64,
        child_system_time: u64,
        child_pkg_idle_wkups: u64,
        child_interrupt_wkups: u64,
        child_pageins: u64,
        child_elapsed_abstime: u64,
        diskio_bytesread: u64,
        diskio_byteswritten: u64,
    }

    /// `proc_threadinfo` (sys/proc_info.h).
    #[repr(C)]
    struct ThreadInfo {
        user_time: u64,
        system_time: u64,
        cpu_usage: i32,
        policy: i32,
        run_state: i32,
        flags: i32,
        sleep_time: i32,
        curpri: i32,
        priority: i32,
        maxpriority: i32,
        name: [u8; 64],
    }

    #[repr(C)]
    struct Timebase {
        numer: u32,
        denom: u32,
    }

    unsafe extern "C" {
        fn proc_pid_rusage(pid: c_int, flavor: c_int, buffer: *mut c_void) -> c_int;
        fn proc_pidinfo(pid: c_int, flavor: c_int, arg: u64, buffer: *mut c_void, size: c_int) -> c_int;
        fn proc_listallpids(buffer: *mut c_void, size: c_int) -> c_int;
        fn proc_pidpath(pid: c_int, buffer: *mut c_void, size: u32) -> c_int;
        fn mach_timebase_info(info: *mut Timebase) -> c_int;
    }

    const RUSAGE_INFO_V2: c_int = 2;
    const PROC_PIDLISTTHREADS: c_int = 6;
    const PROC_PIDTHREADINFO: c_int = 5;

    /// Mach absolute time units → ns.
    fn to_ns(t: u64) -> u64 {
        let mut tb = Timebase { numer: 1, denom: 1 };
        // SAFETY: `tb` is a valid out-pointer.
        unsafe { mach_timebase_info(&raw mut tb) };
        (u128::from(t) * u128::from(tb.numer) / u128::from(tb.denom.max(1))).try_into().unwrap_or(u64::MAX)
    }

    /// Asks process `pid` to end (SIGTERM).
    pub fn terminate(pid: i32) {
        // SAFETY: sends a signal; no memory is shared.
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
    }

    /// A process's footprint and CPU time.
    pub fn process(pid: i32) -> Option<ProcInfo> {
        let mut r = RusageInfoV2::default();
        // SAFETY: `r` is a `rusage_info_v2`, as the flavor says.
        let ok = unsafe { proc_pid_rusage(pid, RUSAGE_INFO_V2, (&raw mut r).cast()) } == 0;
        ok.then(|| ProcInfo { footprint: r.phys_footprint, cpu_ns: to_ns(r.user_time + r.system_time) })
    }

    /// This process's named threads and their CPU time, ns.
    pub fn thread_times() -> Vec<(String, u64)> {
        let pid = std::process::id().cast_signed();
        let mut ids = vec![0u64; 1024];
        #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
        // SAFETY: the buffer holds `ids.len()` thread handles.
        let n = unsafe { proc_pidinfo(pid, PROC_PIDLISTTHREADS, 0, ids.as_mut_ptr().cast(), (ids.len() * 8) as c_int) };
        let n = usize::try_from(n).unwrap_or(0) / 8;
        let mut out = Vec::new();
        for &id in &ids[..n.min(ids.len())] {
            let mut t: ThreadInfo = ThreadInfo { user_time: 0, system_time: 0, cpu_usage: 0, policy: 0, run_state: 0, flags: 0, sleep_time: 0, curpri: 0, priority: 0, maxpriority: 0, name: [0; 64] };
            #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
            // SAFETY: `t` is a `proc_threadinfo`, as the flavor says.
            let got = unsafe { proc_pidinfo(pid, PROC_PIDTHREADINFO, id, (&raw mut t).cast(), std::mem::size_of::<ThreadInfo>() as c_int) };
            if got <= 0 {
                continue;
            }
            let end = t.name.iter().position(|&b| b == 0).unwrap_or(t.name.len());
            let name = String::from_utf8_lossy(&t.name[..end]).into_owned();
            if !name.is_empty() {
                out.push((name, t.user_time + t.system_time));
            }
        }
        out
    }

    /// Other running Chrominos processes (other windows), by executable.
    pub fn other_chrominos_processes() -> Vec<i32> {
        let me = std::process::id().cast_signed();
        let Ok(exe) = std::env::current_exe() else { return Vec::new() };
        let mut pids = vec![0i32; 8192];
        #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
        // SAFETY: the buffer holds `pids.len()` pids.
        let n = unsafe { proc_listallpids(pids.as_mut_ptr().cast(), (pids.len() * 4) as c_int) };
        let n = usize::try_from(n).unwrap_or(0).min(pids.len());
        let mut out: Vec<i32> = pids[..n]
            .iter()
            .copied()
            .filter(|&p| p > 0 && p != me)
            .filter(|&p| {
                let mut buf = vec![0u8; 4096];
                // SAFETY: the buffer holds 4096 bytes.
                let len = unsafe { proc_pidpath(p, buf.as_mut_ptr().cast(), 4096) };
                let Ok(len) = usize::try_from(len) else { return false };
                len > 0 && std::path::Path::new(&*String::from_utf8_lossy(&buf[..len])) == exe
            })
            .collect();
        out.sort_unstable();
        out
    }
}

#[cfg(not(target_os = "macos"))]
mod sys {
    #[derive(Clone, Copy, Debug)]
    pub struct ProcInfo {
        pub footprint: u64,
        pub cpu_ns: u64,
    }

    pub fn process(_pid: i32) -> Option<ProcInfo> {
        None
    }
    pub fn thread_times() -> Vec<(String, u64)> {
        Vec::new()
    }
    pub fn other_chrominos_processes() -> Vec<i32> {
        Vec::new()
    }

    pub fn terminate(_pid: i32) {}
}

#[cfg(test)]
mod page_tests {
    /// An ended tab keeps its URL and title and says why, as Chrome's.
    #[test]
    fn an_ended_tab_shows_aw_snap() {
        let url = chrominos_net::Url::parse("https://a.test/x").unwrap();
        let p = super::ended_page(Some(&url), "A <page>", chrominos_engine::Viewport::new(800, 600));
        assert_eq!(p.title(), "A <page>");
        assert_eq!(p.url(), Some(&url));
        let text = p.document().text_content(p.document().root());
        assert!(text.contains("Aw, Snap!") && text.contains("RESULT_CODE_KILLED"), "{text}");
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    /// The sampler sees this process, its footprint, and its threads by
    /// name (page threads are found as `page-N`).
    #[test]
    fn samples_this_process_and_its_threads() {
        let p = super::sys::process(std::process::id().cast_signed()).expect("own process");
        assert!(p.footprint > 1024 * 1024, "{}", p.footprint);
        let h = std::thread::Builder::new()
            .name("page-test".into())
            .spawn(|| {
                let t = std::time::Instant::now();
                while t.elapsed().as_millis() < 300 {
                    std::hint::black_box(0);
                }
            })
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(100));
        let threads = super::sys::thread_times();
        h.join().unwrap();
        assert!(threads.iter().any(|(n, t)| n == "page-test" && *t > 0), "{threads:?}");
    }
}
