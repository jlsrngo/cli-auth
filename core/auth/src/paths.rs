use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static COUNTER: AtomicU64 = AtomicU64::new(1);

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn now_iso() -> String {
    let ms = now_ms();
    let secs = ms / 1000;
    let millis = ms % 1000;
    let days = secs / 86400;
    let rem = secs % 86400;
    let hours = rem / 3600;
    let mins = (rem % 3600) / 60;
    let s = rem % 60;

    let z = days as i64 + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };

    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        year, m, d, hours, mins, s, millis
    )
}

pub fn gen_id(prefix: &str) -> String {
    let ms = now_ms();
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    format!("{}_{:x}{:04x}{:04x}", prefix, ms, pid & 0xffff, seq & 0xffff)
}

pub fn home_dir() -> PathBuf {
    if let Ok(profile) = std::env::var("USERPROFILE") {
        if !profile.trim().is_empty() {
            return PathBuf::from(profile);
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home);
        }
    }
    PathBuf::from(".")
}

pub fn arunika_dot_dir() -> PathBuf {
    let dir = home_dir().join(".arunika");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn arunika_config_dir() -> PathBuf {
    let base = if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.trim().is_empty() {
            PathBuf::from(xdg)
        } else {
            home_dir().join(".config")
        }
    } else {
        home_dir().join(".config")
    };
    let dir = base.join("arunika");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn arunika_data_dir() -> PathBuf {
    let base = if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
        if !xdg.trim().is_empty() {
            PathBuf::from(xdg)
        } else {
            home_dir().join(".local").join("share")
        }
    } else {
        home_dir().join(".local").join("share")
    };
    let dir = base.join("arunika");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn normalize_workspace_path(raw: &str) -> String {
    #[cfg(windows)]
    {
        let trimmed = raw.trim().replace('/', "\\");
        let clean = trimmed.trim_end_matches('\\');
        if clean.len() == 2 && clean.ends_with(':') {
            format!("{}\\", clean)
        } else {
            clean.to_string()
        }
    }
    #[cfg(not(windows))]
    {
        let trimmed = raw.trim().replace('\\', "/");
        let clean = trimmed.trim_end_matches('/');
        if clean.is_empty() && trimmed.starts_with('/') {
            "/".to_string()
        } else {
            clean.to_string()
        }
    }
}

fn resolve_lexical_or_canonical(path: &Path) -> PathBuf {
    let mut existing = path.to_path_buf();
    let mut tail = Vec::new();
    while !existing.exists() {
        if let Some(name) = existing.file_name() {
            tail.push(name.to_os_string());
        }
        if let Some(parent) = existing.parent() {
            if parent == existing {
                break;
            }
            existing = parent.to_path_buf();
        } else {
            break;
        }
    }
    let mut base = existing.canonicalize().unwrap_or(existing);
    for comp in tail.into_iter().rev() {
        base.push(comp);
    }
    base
}

fn clean_win_path_str(p: &Path) -> String {
    let s = p.to_string_lossy().replace('/', "\\");
    let stripped = s.strip_prefix("\\\\?\\").unwrap_or(&s);
    stripped.trim_end_matches('\\').to_lowercase()
}

pub fn contains_path(parent: &Path, child: &Path) -> bool {
    for comp in child.components() {
        if matches!(comp, std::path::Component::ParentDir) {
            return false;
        }
    }
    let p_canon = resolve_lexical_or_canonical(parent);
    let c_canon = resolve_lexical_or_canonical(child);

    let p_str = clean_win_path_str(&p_canon);
    let c_str = clean_win_path_str(&c_canon);

    if c_str == p_str {
        return true;
    }
    let prefix = format!("{}\\", p_str);
    c_str.starts_with(&prefix)
}

pub fn log_engine(category: &str, message: &str) {
    use std::io::Write;
    let line = format!("[{}] [{}] {}", now_iso(), category, message);
    println!("{}", line);
    let _ = std::io::stdout().flush();
    let log_file = arunika_dot_dir().join("engine.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log_file) {
        let _ = writeln!(f, "{}", line);
    }
}

pub fn urlencoding_decode(s: &str) -> String {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(b) = u8::from_str_radix(hex_str, 16) {
                    out.push(b);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn glob_match_chars(pat: &[char], tgt: &[char]) -> bool {
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (None, 0usize);
    while ti < tgt.len() {
        if pi < pat.len() && (pat[pi] == '?' || pat[pi] == tgt[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < pat.len() && pat[pi] == '*' {
            star_p = Some(pi);
            star_t = ti;
            pi += 1;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < pat.len() && pat[pi] == '*' {
        pi += 1;
    }
    pi == pat.len()
}

pub fn wildcard_match(pattern: &str, target: &str) -> bool {
    if pattern == "*" || pattern.is_empty() {
        return true;
    }
    let norm_pattern = if cfg!(windows) {
        pattern.replace('\\', "/").to_lowercase()
    } else {
        pattern.replace('\\', "/")
    };
    let norm_target = if cfg!(windows) {
        target.replace('\\', "/").to_lowercase()
    } else {
        target.replace('\\', "/")
    };
    let pat_chars: Vec<char> = norm_pattern.chars().collect();
    let tgt_chars: Vec<char> = norm_target.chars().collect();
    if glob_match_chars(&pat_chars, &tgt_chars) {
        return true;
    }
    if let Some(prefix) = norm_pattern.strip_suffix(" *") {
        let pref_chars: Vec<char> = prefix.chars().collect();
        return glob_match_chars(&pref_chars, &tgt_chars);
    }
    false
}

pub fn normalize_workspace_relative_path(workspace_dir: Option<&str>, raw: &str) -> String {
    let mut norm = raw.trim().replace('\\', "/");
    if let Some(ws) = workspace_dir {
        let ws_norm = ws.trim().replace('\\', "/");
        let ws_clean = ws_norm.trim_end_matches('/');
        if !ws_clean.is_empty() {
            let matched = if cfg!(windows) {
                let lower_norm = norm.to_lowercase();
                let lower_ws = ws_clean.to_lowercase();
                if lower_norm == lower_ws {
                    Some(String::new())
                } else if lower_norm.starts_with(&format!("{}/", lower_ws)) {
                    Some(norm[ws_clean.len() + 1..].to_string())
                } else {
                    None
                }
            } else if norm == ws_clean {
                Some(String::new())
            } else if let Some(rest) = norm.strip_prefix(&format!("{}/", ws_clean)) {
                Some(rest.to_string())
            } else {
                None
            };
            if let Some(rel) = matched {
                norm = rel;
            }
        }
    }
    while let Some(rest) = norm.strip_prefix("./") {
        norm = rest.to_string();
    }
    norm.trim_start_matches('/').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_contains_path_isolation() {
        let base = std::env::temp_dir().join("arunika_test_ws");
        let _ = std::fs::create_dir_all(&base);
        let inside = base.join("sub").join("report.xlsx");
        let outside = std::env::temp_dir().join("other_folder").join("secret.txt");
        assert!(contains_path(&base, &inside));
        assert!(!contains_path(&base, &outside));
    }

    #[test]
    fn test_path_traversal_parent_dir_rejected() {
        let base = std::env::temp_dir().join("arunika_test_ws");
        let _ = std::fs::create_dir_all(&base);

        let parent_escape = base.join("..").join("secret.txt");
        assert!(!contains_path(&base, &parent_escape));

        let nested_escape = base.join("sub").join("..").join("..").join("etc").join("passwd");
        assert!(!contains_path(&base, &nested_escape));
    }

    #[test]
    fn test_sibling_prefix_prevented() {
        let temp = std::env::temp_dir();
        let base = temp.join("arunika_ws");
        let sibling = temp.join("arunika_ws_sibling").join("file.txt");
        let _ = std::fs::create_dir_all(&base);
        let _ = std::fs::create_dir_all(temp.join("arunika_ws_sibling"));

        assert!(!contains_path(&base, &sibling));
    }

    #[test]
    fn test_nested_nonexistent_file_allowed() {
        let base = std::env::temp_dir().join("arunika_test_ws");
        let _ = std::fs::create_dir_all(&base);

        let future_nested = base.join("level1").join("level2").join("new_report.xlsx");
        assert!(contains_path(&base, &future_nested));
    }

    #[test]
    fn test_absolute_system_path_rejected() {
        let base = std::env::temp_dir().join("arunika_test_ws");
        let _ = std::fs::create_dir_all(&base);

        let win_sys = Path::new("C:\\Windows\\System32\\drivers\\etc\\hosts");
        assert!(!contains_path(&base, win_sys));
    }
}