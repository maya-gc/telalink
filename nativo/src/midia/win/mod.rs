//! Adaptador Windows: captura (WGC), conversao (GPU ou CPU), H.264 (Media
//! Foundation: placa de video ou software) e som (WASAPI + Opus).
//!
//! Ritmo dos quadros (contra travadinhas):
//!   - a captura avisa quando ha quadro novo; o laco acorda na hora (sem
//!     relogio fixo que "erra" o quadro por alguns ms);
//!   - um balde de fichas limita aos quadros/s escolhidos sem descartar quadros
//!     a toa (monitor de 60 Hz a 60 quadros/s: passa tudo);
//!   - cada quadro leva o horario da captura;
//!   - o codificador ocupado faz o laco ESPERAR um pouco, nao descartar;
//!   - relogio do Windows em 1 ms enquanto transmite e thread com prioridade
//!     de multimidia (MMCSS), como players e o OBS.

mod captura;
mod codificador;
mod conversor;
mod d3d;
pub mod fontes;
mod som;

use super::{ajustar_banda, banda_inicial, cartao, cartao_pausado, tamanho_saida, Controle, Fonte, Opcoes};
use crate::hub::Hub;
use codificador::{Codificador, Entrada};
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT, TRUE};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
use windows::Win32::UI::WindowsAndMessaging::{IsWindow, MONITORINFOF_PRIMARY};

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

/// Prioridade de multimidia do Windows (MMCSS) para esta thread: o Windows
/// garante a vez dela mesmo com o PC cheio (jogo pesado).
pub(crate) fn prioridade_multimidia(tarefa: &str) {
    use windows::core::HSTRING;
    use windows::Win32::System::Threading::{AvSetMmThreadCharacteristicsW, GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST};
    let mut idx = 0u32;
    unsafe {
        if AvSetMmThreadCharacteristicsW(&HSTRING::from(tarefa), &mut idx).is_err() {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        }
    }
}

/// Relogio do Windows com precisao de 1 ms enquanto transmite (o normal e
/// 15,6 ms: esperas "de 5 ms" virariam 15 e o ritmo dos quadros oscilaria).
struct RelogioFino;
impl RelogioFino {
    fn ligar() -> Self {
        unsafe {
            windows::Win32::Media::timeBeginPeriod(1);
        }
        RelogioFino
    }
}
impl Drop for RelogioFino {
    fn drop(&mut self) {
        unsafe {
            windows::Win32::Media::timeEndPeriod(1);
        }
    }
}

pub fn iniciar_video(hub: Arc<Hub>, c: Arc<Controle>) -> JoinHandle<()> {
    std::thread::Builder::new()
        .name("video".into())
        .spawn(move || {
            prioridade_multimidia("Capture");
            let _relogio = RelogioFino::ligar();
            let mut falhas = 0;
            while c.rodando.load(Ordering::Relaxed) {
                let inicio = Instant::now();
                match laco_video(&hub, &c) {
                    Ok(true) => continue, // trocou a placa de video: recomeca nela
                    Ok(false) => break,
                    Err(e) => {
                        if inicio.elapsed() > Duration::from_secs(30) {
                            falhas = 0; // funcionou um tempo: nao e falha repetida
                        }
                        falhas += 1;
                        crate::log!("[ERRO] video: {e}");
                        hub.midia.lock().unwrap().erro = e;
                        if falhas >= 5 {
                            hub.evento("A captura falhou varias vezes. Veja o registro (logs\\nativo.log).");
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
            prioridade_multimidia("Audio");
            let mut falhas = 0u32;
            while c.rodando.load(Ordering::Relaxed) {
                let versao = c.versao();
                if let Err(e) = som::laco_som(&hub, &c) {
                    falhas += 1;
                    if falhas <= 3 || falhas % 30 == 0 {
                        crate::log!("[AVISO] som: {e}");
                    }
                    hub.midia.lock().unwrap().som = format!("sem som: {e}");
                    // Ex.: fone desconectado: tenta de novo, cada vez mais devagar
                    // (ou na hora, se a pessoa escolher outro som).
                    let espera = Duration::from_secs(2u64.saturating_mul(falhas.min(15) as u64));
                    let ate = Instant::now() + espera;
                    while c.rodando.load(Ordering::Relaxed) && Instant::now() < ate && c.versao() == versao {
                        std::thread::sleep(Duration::from_millis(100));
                    }
                } else {
                    falhas = 0;
                }
            }
        })
        .expect("thread de som")
}

/// Texturas NV12 em rodizio: o codificador da placa pode ainda estar lendo uma
/// enquanto a proxima e preenchida.
const ANEL: usize = 4;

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
    fps: u32,
    brilho: Option<conversor::Brilho>,
}

fn alvo_kbps(op: &Opcoes, dst: (u32, u32)) -> u32 {
    if op.banda_max > 0 {
        op.banda_max.clamp(500, 50_000)
    } else {
        banda_inicial(dst.0, dst.1, op.fps)
    }
}

fn montar(d3d: &d3d::D3d, src: (u32, u32), op: &Opcoes) -> Result<Pipe, String> {
    let dst = tamanho_saida(src.0, src.1, super::altura_de(op.altura_max));
    let alvo = alvo_kbps(op, dst);
    let fps = op.fps.clamp(5, 60);
    // Texto/detalhes: no minimo o capricho alto (a tela muda pouco, sobra placa).
    let qualidade = op.preset.valor().max(if op.detalhe { 80 } else { 0 });
    if op.codificador != super::Processamento::Processador {
        let rapido = conversor::ConversorGpu::novo(d3d, src, dst, ANEL)
            .and_then(|conv| Codificador::hardware(d3d, dst.0, dst.1, fps, alvo, qualidade, op.codificador.fabricante()).map(|enc| (conv, enc)));
        match rapido {
            Ok((conv, enc)) => {
                crate::log!("caminho rapido: {} ({}x{} -> {}x{}, {fps} q/s, {alvo} kbps)", enc.nome, src.0, src.1, dst.0, dst.1);
                return Ok(Pipe { src, dst, caminho: Caminho::Gpu { conv }, enc, alvo_kbps: alvo, kbps: alvo, fps, brilho: None });
            }
            Err(e) => crate::log!("[AVISO] placa de video indisponivel para codificar ({e}); usando o processador"),
        }
    }
    let enc = Codificador::software(dst.0, dst.1, fps, alvo, qualidade)?;
    crate::log!("caminho de reserva: {} ({}x{} -> {}x{}, {fps} q/s, {alvo} kbps)", enc.nome, src.0, src.1, dst.0, dst.1);
    let leitor = conversor::LeitorCpu::novo(d3d, src)?;
    let tam = (dst.0 * dst.1 * 3 / 2) as usize;
    Ok(Pipe { src, dst, caminho: Caminho::Cpu { leitor, nv12: vec![vec![0; tam]; ANEL] }, enc, alvo_kbps: alvo, kbps: alvo, fps, brilho: None })
}

fn abrir_fonte(d3d: &d3d::D3d, f: &Fonte) -> Result<captura::Captura, String> {
    match f {
        Fonte::Tela(i) => {
            let mons = monitores();
            let (hmon, _, _) = *mons.get(*i).or(mons.first()).ok_or("nenhuma tela encontrada")?;
            captura::Captura::nova(d3d, captura::Alvo::Monitor(hmon))
        }
        Fonte::Janela { id, .. } => {
            let h = HWND(*id as *mut _);
            if !unsafe { IsWindow(h) }.as_bool() {
                return Err("a janela escolhida foi fechada".into());
            }
            captura::Captura::nova(d3d, captura::Alvo::Janela(h))
        }
    }
}

/// Por que nao ha imagem da tela agora (mostra um cartao no lugar).
#[derive(Clone, Copy, PartialEq)]
enum Cartao {
    Nenhum,
    Pausado,
    Fechada,
}

fn laco_video(hub: &Hub, c: &Controle) -> Result<bool, String> {
    use windows::Win32::Media::MediaFoundation::{MFStartup, MFSTARTUP_FULL, MF_VERSION};
    use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_FULL).ctx("MFStartup")?;
    }
    let mut op = c.opcoes();
    let d3d = d3d::D3d::novo(op.codificador.fabricante())?;
    let mut versao = c.versao();
    {
        let mut m = hub.midia.lock().unwrap();
        m.erro.clear();
        m.codificador = "preparando...".into();
        m.gpu = d3d.gpu.clone();
    }

    let mut cap: Option<captura::Captura> = None;
    let mut tentar_abrir = Instant::now();
    let mut pipe: Option<Pipe> = None;
    let mut src_conhecido = (1280u32, 720u32);
    let (mut idx, mut ultimo) = (0usize, None::<usize>);
    let mut ultimo_envio = Instant::now() - Duration::from_secs(10);
    let mut ultimo_ts = 0i64;
    let mut fichas = 1.0f64;
    let mut ultima_ficha = Instant::now();
    let mut pendente = false;
    let mut cartao_atual = Cartao::Nenhum;
    let mut cartao_mostrado = Cartao::Nenhum;
    let mut janela_seg = (Instant::now(), 0u32, 0usize); // (inicio, quadros, bytes) - numeros da janela
    let mut ultimo_ajuste = Instant::now();
    let mut checar_janela = Instant::now();

    while c.rodando.load(Ordering::Relaxed) {
        // ---------------------------------------------- opcoes mudaram (ao vivo)
        let v = c.versao();
        if v != versao {
            let novo = c.opcoes();
            if novo.codificador != op.codificador {
                return Ok(true); // outra placa: recomeca com o dispositivo dela
            }
            if novo.fonte != op.fonte {
                cap = None;
                tentar_abrir = Instant::now();
                cartao_atual = Cartao::Nenhum;
                hub.pedir_chave.store(true, Ordering::Relaxed);
            }
            let refazer = novo.altura_max != op.altura_max
                || novo.fps != op.fps
                || novo.codificador != op.codificador
                || novo.preset != op.preset
                || novo.detalhe != op.detalhe;
            if refazer {
                // Remonta com as opcoes novas. A captura recomeca junto: ela entrega
                // a imagem atual na hora (com a tela parada nao viria quadro novo).
                pipe = None;
                ultimo = None;
                cap = None;
                tentar_abrir = Instant::now();
            } else if novo.banda_max != op.banda_max {
                if let Some(p) = pipe.as_mut() {
                    p.alvo_kbps = alvo_kbps(&novo, p.dst);
                    p.kbps = p.kbps.min(p.alvo_kbps).max(p.alvo_kbps / 2);
                    p.enc.definir_banda(p.kbps);
                }
            }
            if novo.pausado != op.pausado {
                hub.pedir_chave.store(true, Ordering::Relaxed);
            }
            op = novo;
            versao = v;
        }

        // ---------------------------------------------- fonte (tela ou janela)
        if !op.pausado && cap.is_none() && Instant::now() >= tentar_abrir {
            match abrir_fonte(&d3d, &op.fonte) {
                Ok(cp) => {
                    cap = Some(cp);
                    cartao_atual = Cartao::Nenhum;
                    hub.midia.lock().unwrap().erro.clear();
                }
                Err(e) => {
                    crate::log!("[AVISO] fonte: {e}");
                    if cartao_atual != Cartao::Fechada {
                        hub.evento(format!("Nao deu para capturar: {e}. Escolha outra tela ou janela."));
                    }
                    hub.midia.lock().unwrap().erro = e;
                    cartao_atual = Cartao::Fechada;
                    tentar_abrir = Instant::now() + Duration::from_secs(3);
                }
            }
        }
        if let (Fonte::Janela { id, titulo }, true) = (&op.fonte, checar_janela.elapsed() >= Duration::from_secs(1)) {
            checar_janela = Instant::now();
            if cap.is_some() && !unsafe { IsWindow(HWND(*id as *mut _)) }.as_bool() {
                cap = None;
                cartao_atual = Cartao::Fechada;
                tentar_abrir = Instant::now() + Duration::from_secs(3);
                hub.evento(format!("A janela \"{titulo}\" foi fechada: escolha outra tela ou janela."));
            }
        }
        let cartao_agora = if op.pausado { Cartao::Pausado } else { cartao_atual };

        // ---------------------------------------------- espera um quadro novo
        let alguem = hub.quantas_pessoas() > 0;
        // Sem ninguem assistindo: so 2 quadros/s (mantem uma imagem recente, gasta quase nada).
        let fps = if alguem { op.fps.clamp(5, 60) as f64 } else { 2.0 };
        let taxa = fps * 1.02; // folga: monitor de 60 Hz a 60 quadros/s nao perde quadro
        let espera_ms = if pendente { (((1.0 - fichas).max(0.0) / taxa) * 1000.0).ceil() as u32 } else { 50 };
        let chegou = match &cap {
            Some(cp) if cartao_agora == Cartao::Nenhum => cp.esperar(espera_ms.clamp(1, 50)),
            _ => {
                std::thread::sleep(Duration::from_millis(20));
                false
            }
        };
        pendente |= chegou;
        let agora = Instant::now();
        fichas = (fichas + agora.duration_since(ultima_ficha).as_secs_f64() * taxa).min(1.5);
        ultima_ficha = agora;

        let mut novo_quadro = false;
        let mut ts_quadro = 0i64;
        if pendente && fichas >= 1.0 && cartao_agora == Cartao::Nenhum {
            pendente = false;
            if let Some(q) = cap.as_mut().map(|cp| cp.proximo()).transpose()?.flatten() {
                fichas -= 1.0;
                c.medidas.lock().unwrap().capturou();
                src_conhecido = (q.w, q.h);
                if pipe.as_ref().map(|p| p.src != (q.w, q.h)).unwrap_or(true) {
                    drop(pipe.take()); // tamanho mudou (ou primeira vez): monta de novo
                    pipe = Some(preparar(hub, &d3d, (q.w, q.h), &op)?);
                    ultimo = None;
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
                ts_quadro = q.ts_us;
                drop(q); // devolve o quadro ao Windows o quanto antes
                ultimo = Some(idx);
                novo_quadro = true;
            }
        }

        // ---------------------------------------------- cartao (pausado / janela fechada)
        if cartao_agora != Cartao::Nenhum && (cartao_mostrado != cartao_agora || ultimo.is_none()) {
            if pipe.is_none() {
                pipe = Some(preparar(hub, &d3d, src_conhecido, &op)?);
            }
            let p = pipe.as_mut().unwrap();
            let img = if cartao_agora == Cartao::Pausado { cartao_pausado(p.src.0, p.src.1) } else { cartao(p.src.0, p.src.1, "JANELA FECHADA") };
            match &mut p.caminho {
                Caminho::Gpu { conv } => {
                    let t = conversor::textura_com(&d3d, p.src.0, p.src.1, &img)?;
                    conv.converter(&d3d, &t, idx)?;
                }
                Caminho::Cpu { nv12, .. } => conversor::bgra_para_nv12(&img, p.src.0, p.src.1, p.src.0 as usize * 4, &mut nv12[idx], p.dst.0, p.dst.1),
            }
            ultimo = Some(idx);
            novo_quadro = true;
            ts_quadro = agora_us();
            hub.pedir_chave.store(true, Ordering::Relaxed);
        }
        cartao_mostrado = cartao_agora;

        let Some(p) = pipe.as_mut() else { continue };
        let medir_saida = |s: &codificador::Saida, janela: &mut (Instant, u32, usize)| {
            janela.1 += 1;
            janela.2 += s.dados.len();
            c.medidas.lock().unwrap().saiu(s.ts_us, s.dados.len(), s.chave);
        };
        let dur = 1_000_000 / p.fps.max(1);
        p.enc.coletar(0, &mut |s| {
            medir_saida(&s, &mut janela_seg);
            hub.enviar_video(&s.dados, s.chave, s.ts_us, dur, p.dst.0, p.dst.1);
        })?;

        // ---------------------------------------------- codifica (so com alguem assistindo)
        let chave = alguem && ultimo.is_some() && hub.tomar_pedido_chave();
        let parado = ultimo_envio.elapsed() > Duration::from_millis(1000);
        if let (true, Some(i)) = (alguem && (novo_quadro || chave || parado), ultimo) {
            let repetido = !novo_quadro;
            let ts = if novo_quadro { ts_quadro } else { agora_us() }.max(ultimo_ts + 1_000);
            let entrada = match &p.caminho {
                Caminho::Gpu { conv } => Entrada::Textura(conv.textura(i)),
                Caminho::Cpu { nv12, .. } => Entrada::Memoria(&nv12[i]),
            };
            // Codificador ocupado: espera ate meio quadro em vez de jogar este fora.
            let espera = (500 / p.fps.max(1)) as u64;
            if p.enc.enviar(entrada, ts, chave, espera)? {
                ultimo_envio = Instant::now();
                ultimo_ts = ts;
                let mut md = c.medidas.lock().unwrap();
                md.enviou(ts, repetido);
                md.chaves_pedidas += chave as u64;
                drop(md);
                if novo_quadro {
                    idx = (idx + 1) % ANEL;
                }
            } else {
                c.medidas.lock().unwrap().recusou();
                if chave {
                    hub.pedir_chave.store(true, Ordering::Relaxed); // tenta no proximo quadro
                }
            }
            // Baixa latencia: espera um pouco pela saida deste quadro.
            p.enc.coletar(8, &mut |s| {
                medir_saida(&s, &mut janela_seg);
                hub.enviar_video(&s.dados, s.chave, s.ts_us, dur, p.dst.0, p.dst.1);
            })?;
        } else if novo_quadro && !alguem {
            idx = (idx + 1) % ANEL;
        }

        // ---------------------------------------------- a cada segundo
        if ultimo_ajuste.elapsed() >= Duration::from_secs(1) {
            ultimo_ajuste = Instant::now();
            // Quem recebe direto (WebRTC) informa quanto aguenta (REMB): o
            // codificador nao passa disso (senao a imagem trava do lado de la).
            let mut alvo = p.alvo_kbps;
            if let Some(r) = hub.banda_direta() {
                alvo = alvo.min((r as f64 * 0.9) as u32).max(800);
            }
            let novo_kbps = ajustar_banda(p.kbps, alvo, hub.atraso_para_banda());
            if (novo_kbps as f64 - p.kbps as f64).abs() / p.kbps as f64 >= 0.07 {
                p.kbps = novo_kbps;
                p.enc.definir_banda(novo_kbps);
            }
            // Tela preta? (video protegido por DRM, ou falha de captura): mede o
            // que esta saindo. Com o cartao de pausa, nao conta.
            let preto = match (ultimo, cartao_agora == Cartao::Nenhum) {
                (Some(i), true) => match &p.caminho {
                    Caminho::Gpu { conv } => {
                        if p.brilho.is_none() {
                            p.brilho = conversor::Brilho::novo(&d3d, p.dst.0, p.dst.1).ok();
                        }
                        p.brilho.as_mut().and_then(|b| b.medir(&d3d, conv.textura(i)))
                    }
                    Caminho::Cpu { nv12, .. } => Some(conversor::medir_preto(&nv12[i], p.dst.0 as usize, p.dst.1 as usize, p.dst.0 as usize)),
                },
                _ => None,
            };
            let s = janela_seg.0.elapsed().as_secs_f32().max(0.001);
            let eng = {
                let mut md = c.medidas.lock().unwrap();
                if let Some(x) = preto {
                    md.brilho(x.0, x.1);
                }
                if let Some(mini) = p.brilho.as_mut().and_then(|b| b.ultima_miniatura.take()) {
                    md.miniatura = Some(mini);
                } else if let (true, Some(i), Caminho::Cpu { nv12, .. }) = (super::DIAGNOSTICO.load(Ordering::Relaxed), ultimo, &p.caminho) {
                    md.miniatura = Some(conversor::miniatura(&nv12[i], p.dst.0 as usize, p.dst.1 as usize, p.dst.0 as usize));
                }
                md.engasgos(p.fps)
            };
            let mut m = hub.midia.lock().unwrap();
            m.preto = preto.map(|x| x.0).unwrap_or(0.0);
            m.fps = janela_seg.1 as f32 / s;
            m.kbps = (janela_seg.2 as f32 * 8.0 / 1000.0 / s) as u32;
            m.engasgos = eng as u32;
            janela_seg = (Instant::now(), 0, 0);
        }
    }
    Ok(false)
}

/// Monta conversao + codificador e atualiza o que a janela mostra.
fn preparar(hub: &Hub, d3d: &d3d::D3d, src: (u32, u32), op: &Opcoes) -> Result<Pipe, String> {
    let p = montar(d3d, src, op)?;
    let mut m = hub.midia.lock().unwrap();
    m.codificador = p.enc.nome.clone();
    m.na_placa = p.enc.na_placa;
    (m.largura, m.altura) = p.dst;
    drop(m);
    hub.pedir_chave.store(true, Ordering::Relaxed);
    Ok(p)
}
