//! Adaptador Windows: captura (WGC), conversao (GPU ou CPU), H.264 (Media
//! Foundation: placa de video ou software) e som (WASAPI + Opus).

mod captura;
mod codificador;
mod conversor;
mod d3d;
mod som;

use super::{ajustar_banda, banda_inicial, tamanho_saida, Controle, Opcoes};
use crate::hub::Hub;
use codificador::{Codificador, Entrada};
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{BOOL, LPARAM, RECT, TRUE};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;

/// Erro com contexto ("o que estava fazendo: motivo").
pub(crate) trait Ctx<T> {
    fn ctx(self, oque: &str) -> Result<T, String>;
}
impl<T> Ctx<T> for windows::core::Result<T> {
    fn ctx(self, oque: &str) -> Result<T, String> {
        self.map_err(|e| format!("{oque}: {e}"))
    }
}

/// Relogio comum de video e som (sincronia labial em quem assiste).
pub(crate) fn agora_us() -> i64 {
    static INICIO: OnceLock<Instant> = OnceLock::new();
    INICIO.get_or_init(Instant::now).elapsed().as_micros() as i64
}

pub(crate) fn monitores() -> Vec<(HMONITOR, RECT, bool)> {
    unsafe extern "system" fn cb(h: HMONITOR, _hdc: HDC, _r: *mut RECT, dados: LPARAM) -> BOOL {
        let v = &mut *(dados.0 as *mut Vec<HMONITOR>);
        v.push(h);
        TRUE
    }
    let mut v: Vec<HMONITOR> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(HDC::default(), None, Some(cb), LPARAM(&mut v as *mut _ as isize));
    }
    let mut out: Vec<(HMONITOR, RECT, bool)> = v
        .into_iter()
        .map(|h| {
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            unsafe {
                let _ = GetMonitorInfoW(h, &mut mi);
            }
            (h, mi.rcMonitor, mi.dwFlags & MONITORINFOF_PRIMARY != 0)
        })
        .collect();
    out.sort_by_key(|m| !m.2); // principal primeiro
    out
}

pub fn telas() -> Vec<String> {
    monitores()
        .iter()
        .enumerate()
        .map(|(i, (_, r, p))| format!("Tela {} - {}x{}{}", i + 1, r.right - r.left, r.bottom - r.top, if *p { " (principal)" } else { "" }))
        .collect()
}

fn prioridade_da_thread() {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST};
    // O processo roda abaixo do normal (nao disputa com o jogo); esta thread sobe
    // um pouco dentro dele para a imagem nao engasgar quando o PC esta cheio.
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
    }
}

pub fn iniciar_video(hub: Arc<Hub>, c: Arc<Controle>, op: Opcoes) -> JoinHandle<()> {
    std::thread::Builder::new()
        .name("video".into())
        .spawn(move || {
            prioridade_da_thread();
            let mut falhas = 0;
            while c.rodando.load(Ordering::Relaxed) {
                match laco_video(&hub, &c, &op) {
                    Ok(()) => break,
                    Err(e) => {
                        falhas += 1;
                        crate::log!("[ERRO] video: {e}");
                        hub.midia.lock().unwrap().erro = e;
                        if falhas >= 5 {
                            hub.evento("A captura da tela falhou varias vezes. Veja o registro (logs\\nativo.log).");
                            break;
                        }
                        std::thread::sleep(Duration::from_secs(2));
                    }
                }
            }
        })
        .expect("thread de video")
}

pub fn iniciar_som(hub: Arc<Hub>, c: Arc<Controle>) -> JoinHandle<()> {
    std::thread::Builder::new()
        .name("som".into())
        .spawn(move || {
            prioridade_da_thread();
            let mut falhas = 0u32;
            while c.rodando.load(Ordering::Relaxed) {
                if let Err(e) = som::laco_som(&hub, &c) {
                    falhas += 1;
                    if falhas <= 3 || falhas % 30 == 0 {
                        crate::log!("[AVISO] som: {e}");
                    }
                    hub.midia.lock().unwrap().som = format!("sem som: {e}");
                    // Ex.: fone desconectado ou PC sem saida de som: tenta de novo, cada vez mais devagar.
                    let espera = Duration::from_secs(2u64.saturating_mul(falhas.min(15) as u64));
                    let ate = std::time::Instant::now() + espera;
                    while c.rodando.load(Ordering::Relaxed) && std::time::Instant::now() < ate {
                        std::thread::sleep(Duration::from_millis(200));
                    }
                } else {
                    falhas = 0;
                }
            }
        })
        .expect("thread de som")
}

const ANEL: usize = 3;

/// Caminho escolhido: tudo na GPU (rapido) ou leitura pela CPU (reserva).
enum Caminho {
    Gpu { conv: conversor::ConversorGpu },
    Cpu { leitor: conversor::LeitorCpu, nv12: Vec<Vec<u8>> },
}

struct Pipe {
    src: (u32, u32),
    dst: (u32, u32),
    caminho: Caminho,
    enc: Codificador,
    alvo_kbps: u32,
    kbps: u32,
}

fn montar(d3d: &d3d::D3d, src: (u32, u32), op: &Opcoes) -> Result<Pipe, String> {
    let dst = tamanho_saida(src.0, src.1, op.altura_max);
    let alvo = banda_inicial(dst.0, dst.1, op.fps);
    if !op.so_software {
        let rapido =
            conversor::ConversorGpu::novo(d3d, src, dst, ANEL).and_then(|conv| Codificador::hardware(d3d, dst.0, dst.1, op.fps, alvo).map(|enc| (conv, enc)));
        match rapido {
            Ok((conv, enc)) => {
                crate::log!("caminho rapido: {} ({}x{} -> {}x{}, {} kbps)", enc.nome, src.0, src.1, dst.0, dst.1, alvo);
                return Ok(Pipe { src, dst, caminho: Caminho::Gpu { conv }, enc, alvo_kbps: alvo, kbps: alvo });
            }
            Err(e) => crate::log!("[AVISO] placa de video indisponivel para codificar ({e}); usando o processador"),
        }
    }
    let enc = Codificador::software(dst.0, dst.1, op.fps, alvo)?;
    crate::log!("caminho de reserva: {} ({}x{} -> {}x{}, {} kbps)", enc.nome, src.0, src.1, dst.0, dst.1, alvo);
    let leitor = conversor::LeitorCpu::novo(d3d, src)?;
    let tam = (dst.0 * dst.1 * 3 / 2) as usize;
    Ok(Pipe { src, dst, caminho: Caminho::Cpu { leitor, nv12: vec![vec![0; tam]; ANEL] }, enc, alvo_kbps: alvo, kbps: alvo })
}

fn laco_video(hub: &Hub, c: &Controle, op: &Opcoes) -> Result<(), String> {
    use windows::Win32::Media::MediaFoundation::{MFStartup, MFSTARTUP_FULL, MF_VERSION};
    use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_FULL).ctx("MFStartup")?;
    }
    let d3d = d3d::D3d::novo()?;
    let mons = monitores();
    let (hmon, _, _) = *mons.get(op.tela).or(mons.first()).ok_or("nenhuma tela encontrada")?;
    let mut cap = captura::Captura::nova(&d3d, hmon)?;
    {
        let mut m = hub.midia.lock().unwrap();
        m.erro.clear();
        m.codificador = "preparando...".into();
    }

    let intervalo = Duration::from_secs_f64(1.0 / op.fps.max(1) as f64);
    let mut proximo = Instant::now();
    let mut pipe: Option<Pipe> = None;
    let (mut idx, mut ultimo) = (0usize, None::<usize>);
    let mut ultimo_envio = Instant::now();
    let mut janela = (Instant::now(), 0u32, 0usize); // medicao: (inicio, quadros, bytes)
    let mut ultimo_ajuste = Instant::now();

    while c.rodando.load(Ordering::Relaxed) {
        // Ritmo fixo de quadros: dorme ate o proximo (CPU parada entre quadros).
        let agora = Instant::now();
        if proximo > agora {
            std::thread::sleep(proximo - agora);
        }
        proximo += intervalo;
        if proximo < Instant::now() {
            proximo = Instant::now() + intervalo;
        }

        let mut novo = false;
        if let Some(q) = cap.proximo()? {
            if pipe.as_ref().map(|p| p.src != (q.w, q.h)).unwrap_or(true) {
                drop(pipe.take()); // tela mudou de tamanho (ou primeira vez): libera e monta de novo
                let p = montar(&d3d, (q.w, q.h), op)?;
                let mut m = hub.midia.lock().unwrap();
                m.codificador = p.enc.nome.clone();
                m.na_placa = p.enc.na_placa;
                (m.largura, m.altura) = p.dst;
                pipe = Some(p);
                hub.pedir_chave.store(true, Ordering::Relaxed);
            }
            let p = pipe.as_mut().unwrap();
            match &mut p.caminho {
                Caminho::Gpu { conv } => conv.converter(&d3d, &q.tex, idx)?,
                Caminho::Cpu { leitor, nv12 } => {
                    let passo = leitor.passo();
                    let bgra = leitor.ler(&d3d, &q.tex)?;
                    conversor::bgra_para_nv12(bgra, p.src.0, p.src.1, passo, &mut nv12[idx], p.dst.0, p.dst.1);
                }
            }
            drop(q); // devolve o quadro ao Windows o quanto antes
            ultimo = Some(idx);
            novo = true;
        }

        let Some(p) = pipe.as_mut() else { continue };
        p.enc.coletar(0, &mut |s| {
            janela.1 += 1;
            janela.2 += s.dados.len();
            hub.enviar_video(&s.dados, s.chave, s.ts_us, (1_000_000 / op.fps.max(1)) as u32, p.dst.0, p.dst.1);
        })?;

        // Sem ninguem assistindo: nao codifica nada (placa de video e processador livres).
        let alguem = hub.quantas_pessoas() > 0;
        let chave = alguem && hub.tomar_pedido_chave();
        let parado = ultimo_envio.elapsed() > Duration::from_millis(1000);
        if let (true, Some(i)) = (alguem && (novo || chave || parado), ultimo) {
            let entrada = match &p.caminho {
                Caminho::Gpu { conv } => Entrada::Textura(conv.textura(i)),
                Caminho::Cpu { nv12, .. } => Entrada::Memoria(&nv12[i]),
            };
            if p.enc.enviar(entrada, agora_us(), chave)? {
                ultimo_envio = Instant::now();
            } else if chave {
                hub.pedir_chave.store(true, Ordering::Relaxed); // codificador ocupado: tenta no proximo quadro
            }
            if novo {
                idx = (idx + 1) % ANEL;
            }
            // Baixa latencia: espera um pouco pela saida deste quadro.
            p.enc.coletar(6, &mut |s| {
                janela.1 += 1;
                janela.2 += s.dados.len();
                hub.enviar_video(&s.dados, s.chave, s.ts_us, (1_000_000 / op.fps.max(1)) as u32, p.dst.0, p.dst.1);
            })?;
        }

        // A cada segundo: banda pelo atraso que quem assiste mede, e numeros para a janela.
        if ultimo_ajuste.elapsed() >= Duration::from_secs(1) {
            ultimo_ajuste = Instant::now();
            let novo_kbps = ajustar_banda(p.kbps, p.alvo_kbps, hub.atraso_para_banda());
            if (novo_kbps as f64 - p.kbps as f64).abs() / p.kbps as f64 >= 0.07 {
                p.kbps = novo_kbps;
                p.enc.definir_banda(novo_kbps);
            }
            let s = janela.0.elapsed().as_secs_f32().max(0.001);
            let mut m = hub.midia.lock().unwrap();
            m.fps = janela.1 as f32 / s;
            m.kbps = (janela.2 as f32 * 8.0 / 1000.0 / s) as u32;
            janela = (Instant::now(), 0, 0);
        }
    }
    Ok(())
}
