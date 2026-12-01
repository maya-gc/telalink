//! Midia: captura da tela, codificacao e som. Arquitetura de portas e
//! adaptadores (estudo DAR): o resto do programa so conhece `iniciar`/`parar`
//! e recebe pacotes prontos pelo `Hub`. Cada sistema tem seu adaptador:
//!   - Windows: Windows Graphics Capture + conversao na GPU (D3D11) +
//!     H.264 na placa de video via Media Foundation (NVIDIA NVENC, AMD AMF,
//!     Intel Quick Sync) com reserva por software; som por WASAPI + Opus.
//!   - macOS (ScreenCaptureKit + VideoToolbox) e Linux (PipeWire + VA-API):
//!     proximas fases.

use crate::hub::Hub;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

pub mod cor;
#[cfg(windows)]
mod win;

#[derive(Clone, Debug)]
pub struct Opcoes {
    /// Indice da tela (monitor) a transmitir.
    pub tela: usize,
    /// Altura maxima enviada (0 = original da tela).
    pub altura_max: u32,
    pub fps: u32,
    pub som: bool,
    /// So para testes: forca o codificador por software.
    pub so_software: bool,
}

impl Default for Opcoes {
    fn default() -> Self {
        Opcoes { tela: 0, altura_max: 1080, fps: 30, som: true, so_software: false }
    }
}

pub struct Controle {
    pub rodando: AtomicBool,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

/// Nomes das telas para escolher (ex.: "Tela 1 - 1920x1080 (principal)").
pub fn telas() -> Vec<String> {
    #[cfg(windows)]
    {
        win::telas()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

pub fn suportado() -> bool {
    cfg!(windows)
}

pub fn iniciar(hub: Arc<Hub>, op: Opcoes) -> Arc<Controle> {
    let c = Arc::new(Controle { rodando: AtomicBool::new(true), threads: Mutex::new(Vec::new()) });
    hub.transmitindo.store(true, Ordering::Relaxed);
    #[cfg(windows)]
    {
        let mut t = c.threads.lock().unwrap();
        t.push(win::iniciar_video(hub.clone(), c.clone(), op.clone()));
        if op.som {
            t.push(win::iniciar_som(hub.clone(), c.clone()));
        }
    }
    #[cfg(not(windows))]
    {
        let _ = op;
        hub.midia.lock().unwrap().erro = "Transmitir por este sistema chega numa proxima fase (por enquanto: Windows).".into();
    }
    c
}

pub fn parar(hub: &Hub, c: &Controle) {
    c.rodando.store(false, Ordering::Relaxed);
    for t in c.threads.lock().unwrap().drain(..) {
        let _ = t.join();
    }
    hub.transmitindo.store(false, Ordering::Relaxed);
    hub.encerrar();
}

/// Tamanho enviado: cabe em `altura_max` mantendo a proporcao, dimensoes pares.
pub fn tamanho_saida(w: u32, h: u32, altura_max: u32) -> (u32, u32) {
    let par = |x: f64| ((x / 2.0).floor() as u32 * 2).max(2);
    if altura_max == 0 || h <= altura_max {
        return (par(w as f64), par(h as f64));
    }
    let s = altura_max as f64 / h as f64;
    (par(w as f64 * s), par(h as f64 * s))
}

/// Banda inicial (kbps): ~0,1 bit por pixel por quadro, entre 1,5 e 20 Mbps.
pub fn banda_inicial(w: u32, h: u32, fps: u32) -> u32 {
    ((w as f64 * h as f64 * fps as f64 * 0.1 / 1000.0) as u32).clamp(1_500, 20_000)
}

/// Mesma regra da versao web: reduz rapido quando quem assiste mede fila,
/// sobe devagar quando esta tudo bem; nunca passa do alvo nem fica abaixo de 1 Mbps.
pub fn ajustar_banda(atual: u32, alvo: u32, atraso_ms: u32) -> u32 {
    let novo = if atraso_ms > 600 {
        atual as f64 * 0.7
    } else if atraso_ms > 250 {
        atual as f64 * 0.85
    } else if atraso_ms < 80 {
        atual as f64 * 1.08
    } else {
        atual as f64
    };
    (novo as u32).clamp(1_000.min(alvo), alvo)
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn tamanhos() {
        assert_eq!(tamanho_saida(3840, 2160, 1080), (1920, 1080));
        assert_eq!(tamanho_saida(2560, 1080, 720), (1706, 720));
        assert_eq!(tamanho_saida(1366, 768, 1080), (1366, 768), "menor que o limite: original");
        assert_eq!(tamanho_saida(1365, 767, 0), (1364, 766), "sempre par");
    }

    #[test]
    fn banda() {
        assert_eq!(banda_inicial(1920, 1080, 30), 6_220);
        assert_eq!(banda_inicial(640, 360, 15), 1_500);
        assert_eq!(banda_inicial(3840, 2160, 60), 20_000);
        assert_eq!(ajustar_banda(8_000, 8_000, 900), 5_600);
        assert_eq!(ajustar_banda(8_000, 8_000, 0), 8_000, "nunca passa do alvo");
        assert_eq!(ajustar_banda(4_000, 8_000, 0), 4_320);
        assert_eq!(ajustar_banda(4_000, 8_000, 120), 4_000, "zona estavel");
        assert_eq!(ajustar_banda(1_100, 8_000, 900), 1_000, "piso de 1 Mbps");
    }
}
