//! Texts in Spanish or English, depending on the system locale.

use std::sync::OnceLock;

fn spanish() -> bool {
    static ES: OnceLock<bool> = OnceLock::new();
    *ES.get_or_init(|| {
        #[cfg(windows)]
        return sys_locale::get_locale().is_some_and(|l| l.starts_with("es"));
        #[cfg(not(windows))]
        ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .filter_map(|k| std::env::var(k).ok())
            .find(|v| !v.is_empty())
            .is_some_and(|v| v.starts_with("es"))
    })
}

pub fn t(es: &'static str, en: &'static str) -> &'static str {
    if spanish() { es } else { en }
}

/// Number with the local decimal separator.
pub fn num(v: f64, decimals: usize) -> String {
    let s = format!("{v:.decimals$}");
    if spanish() { s.replace('.', ",") } else { s }
}

pub fn bytes(n: u64) -> String {
    let n = n as f64;
    match n {
        _ if n >= 1e9 => format!("{} GB", num(n / 1e9, 2)),
        _ if n >= 1e6 => format!("{} MB", num(n / 1e6, 1)),
        _ if n >= 1e3 => format!("{} kB", num(n / 1e3, 0)),
        _ => format!("{n} bytes"),
    }
}
