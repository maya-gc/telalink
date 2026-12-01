//! Quanto o proprio TelaLink usa de processador e memoria (mostrado na janela
//! e medido no CI). CPU em % do computador inteiro (todos os nucleos).

use std::time::Instant;

pub struct Medidor {
    ultimo: Option<(u64, Instant)>,
    nucleos: f64,
}

impl Default for Medidor {
    fn default() -> Self {
        Medidor { ultimo: None, nucleos: std::thread::available_parallelism().map(|n| n.get() as f64).unwrap_or(1.0) }
    }
}

impl Medidor {
    /// (cpu %, memoria em MB)
    pub fn medir(&mut self) -> (f32, f32) {
        let (cpu_100ns, ram) = leitura();
        let agora = Instant::now();
        let cpu = match self.ultimo {
            Some((antes, t)) if cpu_100ns >= antes => {
                let usado = (cpu_100ns - antes) as f64 / 10_000_000.0;
                (usado / agora.duration_since(t).as_secs_f64().max(0.001) / self.nucleos * 100.0) as f32
            }
            _ => 0.0,
        };
        self.ultimo = Some((cpu_100ns, agora));
        (cpu, ram as f32 / 1_048_576.0)
    }
}

#[cfg(windows)]
fn leitura() -> (u64, u64) {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    unsafe {
        let p = GetCurrentProcess();
        let (mut a, mut b, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        let cpu = if GetProcessTimes(p, &mut a, &mut b, &mut k, &mut u).is_ok() {
            let f = |t: FILETIME| ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64;
            f(k) + f(u)
        } else {
            0
        };
        let mut m = PROCESS_MEMORY_COUNTERS { cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
        let ram = if GetProcessMemoryInfo(p, &mut m, m.cb).is_ok() { m.WorkingSetSize as u64 } else { 0 };
        (cpu, ram)
    }
}

#[cfg(not(windows))]
fn leitura() -> (u64, u64) {
    // /proc/self/stat: utime e stime em "ticks" (100 por segundo na pratica).
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let campos: Vec<&str> = stat.rsplit(')').next().unwrap_or("").split_whitespace().collect();
    let ticks: u64 = campos.get(11).and_then(|x| x.parse().ok()).unwrap_or(0) + campos.get(12).and_then(|x| x.parse().ok()).unwrap_or(0);
    let rss_paginas: u64 = std::fs::read_to_string("/proc/self/statm").ok().and_then(|s| s.split_whitespace().nth(1).and_then(|x| x.parse().ok())).unwrap_or(0);
    (ticks * 100_000, rss_paginas * 4096)
}

#[cfg(test)]
mod testes {
    #[test]
    fn mede_algo() {
        let mut m = super::Medidor::default();
        let _ = m.medir();
        let mut x = 0u64;
        for i in 0..3_000_000u64 {
            x = x.wrapping_add(i * i);
        }
        let (cpu, ram) = m.medir();
        assert!(x > 0 && cpu >= 0.0 && ram > 0.0);
    }
}
