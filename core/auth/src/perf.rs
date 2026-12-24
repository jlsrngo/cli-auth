use serde_json::json;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

static PERF_ENABLED: AtomicBool = AtomicBool::new(false);
static PERF_FILE: OnceLock<Mutex<Option<File>>> = OnceLock::new();

pub fn log_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        if !local.trim().is_empty() {
            return PathBuf::from(local).join("Arunika");
        }
    }
    std::env::temp_dir().join("Arunika")
}

pub fn perf_log_path() -> PathBuf {
    log_dir().join("ui-perf.log")
}

pub fn panic_log_path() -> PathBuf {
    log_dir().join("ui-panic.log")
}

pub fn enable_perf_logging() {
    let dir = log_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = perf_log_path();
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .ok();
    let slot = PERF_FILE.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = slot.lock() {
        *guard = file;
    }
    PERF_ENABLED.store(true, Ordering::Relaxed);
}

pub fn is_perf_enabled() -> bool {
    PERF_ENABLED.load(Ordering::Relaxed)
}

fn now_epoch_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn current_thread_label() -> String {
    let cur = std::thread::current();
    match cur.name() {
        Some(name) if !name.is_empty() => format!("{} ({:?})", name, cur.id()),
        _ => format!("{:?}", cur.id()),
    }
}

pub fn record_metric(label: &str, ms: f64, note: Option<&str>) {
    if !is_perf_enabled() {
        return;
    }
    let line = json!({
        "ts_ms": now_epoch_ms(),
        "label": label,
        "ms": (ms * 1000.0).round() / 1000.0,
        "warn": ms > 16.0,
        "thread": current_thread_label(),
        "note": note,
    })
    .to_string();
    let slot = PERF_FILE.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = slot.lock() {
        if guard.is_none() {
            let dir = log_dir();
            let _ = std::fs::create_dir_all(&dir);
            *guard = OpenOptions::new()
                .create(true)
                .append(true)
                .open(perf_log_path())
                .ok();
        }
        if let Some(ref mut f) = *guard {
            let _ = writeln!(f, "{}", line);
            let _ = f.flush();
        }
    }
}

pub fn timed<F, R>(label: &str, f: F) -> R
where
    F: FnOnce() -> R,
{
    if !is_perf_enabled() {
        return f();
    }
    let started = Instant::now();
    let out = f();
    let ms = started.elapsed().as_secs_f64() * 1000.0;
    record_metric(label, ms, None);
    out
}

pub fn timed_noted<F, R>(label: &str, f: F) -> R
where
    F: FnOnce() -> (R, Option<String>),
{
    if !is_perf_enabled() {
        return f().0;
    }
    let started = Instant::now();
    let (out, note) = f();
    let ms = started.elapsed().as_secs_f64() * 1000.0;
    record_metric(label, ms, note.as_deref());
    out
}

pub fn install_panic_hook() {
    let dir = log_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = panic_log_path();
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".to_string());
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "non-string panic payload".to_string()
        };
        let bt = std::backtrace::Backtrace::force_capture();
        let entry = format!(
            "=== PANIC ts_ms={} thread={} location={} ===\nmessage: {}\nbacktrace:\n{}\n\n",
            now_epoch_ms(),
            current_thread_label(),
            location,
            payload,
            bt
        );
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
            let _ = f.write_all(entry.as_bytes());
            let _ = f.flush();
        }
        prev(info);
    }));
}
