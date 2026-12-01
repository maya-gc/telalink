//! Registro (log) em arquivo: <pasta de dados>/logs/nativo.log, girado acima de
//! 5 MB. Nunca recebe PIN, chave do link ou tokens.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

static ARQUIVO: Mutex<Option<PathBuf>> = Mutex::new(None);
const MAX: u64 = 5 * 1024 * 1024;

pub fn iniciar(pasta: &std::path::Path) {
    let dir = pasta.join("logs");
    let _ = std::fs::create_dir_all(&dir);
    let arq = dir.join("nativo.log");
    if std::fs::metadata(&arq).map(|m| m.len() > MAX).unwrap_or(false) {
        let _ = std::fs::rename(&arq, dir.join("nativo.log.1"));
    }
    *ARQUIVO.lock().unwrap() = Some(arq);
    // Panico vira linha no log (com panic = "abort" o processo fecha logo depois).
    std::panic::set_hook(Box::new(|info| {
        escrever(&format!("[ERRO FATAL] {info}"));
    }));
}

pub fn escrever(msg: &str) {
    let s = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let linha = format!("{} {}", hora(s), msg);
    eprintln!("{linha}");
    if let Some(arq) = ARQUIVO.lock().ok().and_then(|g| g.clone()) {
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(arq) {
            let _ = writeln!(f, "{linha}");
        }
    }
}

/// "AAAA-MM-DD hh:mm:ss" (UTC) sem depender de bibliotecas de data.
fn hora(secs: u64) -> String {
    let dias = (secs / 86_400) as i64;
    let r = secs % 86_400;
    // Algoritmo civil (Howard Hinnant).
    let z = dias + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}Z", r / 3600, (r % 3600) / 60, r % 60)
}

#[macro_export]
macro_rules! log {
    ($($t:tt)*) => { $crate::registro::escrever(&format!($($t)*)) };
}

#[cfg(test)]
mod testes {
    #[test]
    fn data_conhecida() {
        assert_eq!(super::hora(0), "1970-01-01 00:00:00Z");
        assert_eq!(super::hora(1_796_083_200), "2026-12-01 00:00:00Z");
    }
}
