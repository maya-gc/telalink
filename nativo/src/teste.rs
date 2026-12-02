//! `telalink --teste-local N`: mede a transmissao NO PROPRIO PC, sem internet.
//! Abre uma janela animada (muda a cada quadro), transmite em varios cenarios
//! com um espectador de teste ligado direto ao hub (abre e confere cada pacote,
//! como o navegador faria) e grava um relatorio JSON com o ritmo de quadros,
//! engasgos, atraso, CPU/memoria e o que foi encontrado (telas, janelas, sons).

use crate::estatisticas::Medidor;
use crate::hub::{Hub, Saida};
use crate::midia::{self, medidas::resumo_de, Controle, Fonte, Medidas, Opcoes, Som};
use crate::pacote;
use eframe::egui;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const TITULO: &str = "TelaLink - teste local";

static PASTA_MINIATURAS: Mutex<Option<PathBuf>> = Mutex::new(None);

#[derive(Default)]
struct Chegadas {
    video: u64,
    audio: u64,
    chaves: u64,
    invalidos: u64,
    /// Intervalo entre pacotes de video que chegaram (ms).
    intervalos: Vec<f32>,
    /// Atraso de cada pacote: chegada - horario da captura (ms).
    atrasos: Vec<f32>,
    ultimo: Option<Instant>,
}

/// Espectador de teste: entra como uma pessoa de verdade (retransmissao) e
/// confere/mede tudo o que chega.
struct Espectador {
    dados: Arc<Mutex<Chegadas>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

const ID: &str = "teste-local";

impl Espectador {
    fn novo(hub: &Arc<Hub>) -> Self {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let fila = Arc::new(AtomicUsize::new(0));
        hub.entrar(ID, tx, fila.clone(), "127.0.0.1".into());
        hub.quer_retransmissao(ID, true);
        let chave = hub.chave_midia();
        let dados = Arc::new(Mutex::new(Chegadas::default()));
        let d = dados.clone();
        let thread = std::thread::spawn(move || {
            while let Some(m) = rx.blocking_recv() {
                let Saida::Binario(b) = m else { continue };
                fila.fetch_sub(b.len(), Ordering::Relaxed);
                let agora = Instant::now();
                let rel = midia::relogio_us();
                let mut c = d.lock().unwrap();
                let Some((tipo, chave_q, ts)) = abrir(&chave, &b) else {
                    c.invalidos += 1;
                    continue;
                };
                if tipo == pacote::VIDEO {
                    c.video += 1;
                    c.chaves += chave_q as u64;
                    if let Some(u) = c.ultimo {
                        let ms = agora.duration_since(u).as_secs_f32() * 1000.0;
                        c.intervalos.push(ms);
                    }
                    c.ultimo = Some(agora);
                    c.atrasos.push((rel - ts) as f32 / 1000.0);
                } else {
                    c.audio += 1;
                }
            }
        });
        Espectador { dados, thread: Some(thread) }
    }

    fn zerar(&self) {
        *self.dados.lock().unwrap() = Chegadas::default();
    }

    fn encerrar(mut self, hub: &Hub, segundos: f32) -> Value {
        hub.sair(ID);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        let c = std::mem::take(&mut *self.dados.lock().unwrap());
        // Variacao do atraso = o que o buffer de quem assiste precisa absorver.
        let minimo = c.atrasos.iter().copied().fold(f32::INFINITY, f32::min);
        let variacao: Vec<f32> = c.atrasos.iter().map(|a| a - minimo).collect();
        let limite = 2.0 * 1000.0 / (c.video as f32 / segundos.max(0.1)).max(1.0);
        json!({
            "video_por_s": ((c.video as f32 / segundos) * 10.0).round() / 10.0,
            "audio_por_s": ((c.audio as f32 / segundos) * 10.0).round() / 10.0,
            "quadros_chave": c.chaves,
            "pacotes_invalidos": c.invalidos,
            "engasgos_na_chegada": c.intervalos.iter().filter(|&&x| x > limite).count(),
            "intervalo_chegada_ms": resumo_de(c.intervalos),
            "variacao_atraso_ms": resumo_de(variacao),
            "atraso_minimo_ms": if minimo.is_finite() { (minimo * 10.0).round() / 10.0 } else { -1.0 },
        })
    }
}

/// Confere a autenticacao do pacote (como o navegador) e devolve tipo, se e
/// quadro-chave e o horario de captura.
fn abrir(chave: &[u8; 32], b: &[u8]) -> Option<(u8, bool, i64)> {
    if b.len() < 2 {
        return None;
    }
    let plano = crate::cripto::abrir(chave, &b[2..], &b[..2]).ok()?;
    let ts = i64::from_be_bytes(plano.get(4..12)?.try_into().ok()?);
    Some((b[0], b[1] & pacote::FLAG_CHAVE != 0, ts))
}

type Acao = Box<dyn Fn(&Controle) + Send>;

fn cenario(hub: &Arc<Hub>, nome: &str, op: Opcoes, seg: u64, acoes: Vec<(u64, &'static str, Acao)>) -> Value {
    crate::log!("teste local: cenario {nome}");
    let esp = Espectador::novo(hub);
    let mut medidor = Medidor::default();
    let c = midia::iniciar(hub.clone(), op.clone());
    std::thread::sleep(Duration::from_secs(3)); // aquecimento (abre captura e codificador)
    *c.medidas.lock().unwrap() = Medidas::new(Instant::now());
    esp.zerar();
    medidor.medir();
    let inicio = Instant::now();
    let mut feitas = Vec::new();
    for s in 1..=seg {
        std::thread::sleep(Duration::from_secs(1));
        for (quando, oque, f) in &acoes {
            if *quando == s {
                f(&c);
                feitas.push(json!({"segundo": s, "acao": oque}));
            }
        }
    }
    let segundos = inicio.elapsed().as_secs_f32();
    let fps = c.opcoes().fps;
    let rel = c.medidas.lock().unwrap().relatorio(fps);
    // Miniatura do que estava saindo (PGM em tons de cinza) ao lado do relatorio.
    if let (Some((w, h, px)), Some(pasta)) = (c.medidas.lock().unwrap().miniatura.take(), PASTA_MINIATURAS.lock().unwrap().clone()) {
        let mut arq = format!("P5\n{w} {h}\n255\n").into_bytes();
        arq.extend_from_slice(&px);
        let _ = std::fs::create_dir_all(&pasta);
        let _ = std::fs::write(pasta.join(format!("{nome}.pgm")), arq);
    }
    let (cpu, ram) = medidor.medir();
    let m = hub.midia.lock().unwrap().clone();
    let chegada = esp.encerrar(hub, segundos);
    midia::parar(hub, &c);
    json!({
        "cenario": nome,
        "opcoes": {"fonte": format!("{:?}", op.fonte), "altura_max": op.altura_max, "fps": op.fps, "processamento": op.codificador.nome(), "preset": op.preset.nome(), "som": format!("{:?}", op.som)},
        "codificador": m.codificador, "na_placa": m.na_placa, "gpu": m.gpu, "enviando": format!("{}x{}", m.largura, m.altura),
        "som": m.som, "erro": m.erro,
        "cpu_pct": (cpu * 10.0).round() / 10.0, "ram_mb": ram.round(),
        "acoes": feitas,
        "transmissor": rel,
        "espectador": chegada,
    })
}

fn achar_janela_de_teste() -> Option<isize> {
    #[cfg(windows)]
    unsafe {
        use windows::core::{HSTRING, PCWSTR};
        use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
        FindWindowW(PCWSTR::null(), &HSTRING::from(TITULO)).ok().filter(|h| !h.is_invalid()).map(|h| h.0 as isize)
    }
    #[cfg(not(windows))]
    None
}

fn listas() -> Value {
    let nomes = |v: Vec<midia::ItemLista>| v.into_iter().map(|i| i.nome).collect::<Vec<_>>();
    json!({
        "telas": midia::telas(),
        "janelas": midia::janelas().len(),
        "programas": midia::programas().len(),
        "saidas_de_som": nomes(midia::saidas_de_som()),
        "microfones": nomes(midia::microfones()),
    })
}

/// Navegador de TESTE separado (perfil proprio em %TEMP%, fechado no fim):
/// toca um video comum (sem DRM) com som, decodificado pela placa de video,
/// como o YouTube. Nao mexe no navegador nem nas abas da pessoa.
struct Navegador {
    filho: std::process::Child,
    perfil: PathBuf,
    nome: String,
}

fn achar_navegador() -> Option<PathBuf> {
    let var = |v: &str| std::env::var(v).ok().map(PathBuf::from);
    let mut c = Vec::new();
    for base in [var("ProgramFiles"), var("ProgramFiles(x86)"), var("LOCALAPPDATA")].into_iter().flatten() {
        c.push(base.join("Google\\Chrome\\Application\\chrome.exe"));
    }
    for base in [var("ProgramFiles(x86)"), var("ProgramFiles")].into_iter().flatten() {
        c.push(base.join("Microsoft\\Edge\\Application\\msedge.exe"));
    }
    c.into_iter().find(|p| p.exists())
}

impl Navegador {
    fn abrir(pagina: &std::path::Path, tela_cheia: bool) -> Option<Self> {
        let url = format!("file:///{}", pagina.display().to_string().replace('\\', "/").replace(' ', "%20"));
        Self::abrir_url(&url, tela_cheia)
    }

    fn abrir_url(url: &str, tela_cheia: bool) -> Option<Self> {
        Self::abrir_com(url, tela_cheia, "telalink-teste-navegador", &[])
    }

    fn abrir_com(url: &str, tela_cheia: bool, perfil_nome: &str, extra: &[String]) -> Option<Self> {
        let exe = achar_navegador()?;
        let perfil = std::env::temp_dir().join(perfil_nome);
        let mut cmd = std::process::Command::new(&exe);
        cmd.arg(format!("--user-data-dir={}", perfil.display())).args([
            "--no-first-run",
            "--no-default-browser-check",
            "--autoplay-policy=no-user-gesture-required",
            "--disable-session-crashed-bubble",
        ]);
        if tela_cheia {
            cmd.arg("--start-fullscreen");
        } else {
            cmd.args(["--window-position=80,80", "--window-size=1280,760"]);
        }
        cmd.args(extra);
        cmd.arg(format!("--app={url}"));
        let filho = cmd.spawn().ok()?;
        let nome = exe.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        crate::log!("teste local: navegador de teste aberto ({nome}, pid {}, tela cheia: {tela_cheia})", filho.id());
        std::thread::sleep(Duration::from_secs(5)); // carrega a pagina e comeca o video
        Some(Navegador { filho, perfil, nome })
    }

    fn janela(&self) -> Option<(isize, String)> {
        let pid = self.filho.id();
        midia::janelas().into_iter().find(|j| j.pid == pid).map(|j| (j.id.parse().unwrap_or(0), j.nome))
    }
}

impl Drop for Navegador {
    fn drop(&mut self) {
        let _ = self.filho.kill();
        let _ = self.filho.wait();
        std::thread::sleep(Duration::from_secs(2));
        let _ = std::fs::remove_dir_all(&self.perfil);
    }
}

/// Video tocando num navegador: a imagem sai preta? o som chega?
fn cenarios_de_video(hub: &Arc<Hub>, seg: u64, pagina: &std::path::Path, base: &Opcoes, resultados: &mut Vec<Value>) {
    if !pagina.exists() {
        resultados.push(json!({"cenario": "video_no_navegador", "erro": format!("pagina de teste nao encontrada: {}", pagina.display())}));
        return;
    }
    match Navegador::abrir(pagina, false) {
        Some(nav) => {
            match nav.janela() {
                Some((id, titulo)) => {
                    let op = Opcoes {
                        fonte: Fonte::Janela { id, titulo },
                        fps: 30,
                        som: Som::Programa { pid: nav.filho.id(), nome: nav.nome.clone() },
                        ..base.clone()
                    };
                    resultados.push(cenario(hub, "video_janela_do_navegador_som_do_programa", op, seg, vec![]));
                }
                None => resultados.push(json!({"cenario": "video_janela_do_navegador", "erro": "janela do navegador de teste nao encontrada"})),
            }
            let op = Opcoes { fonte: Fonte::Tela(0), fps: 30, som: Som::Computador, ..base.clone() };
            resultados.push(cenario(hub, "video_navegador_em_janela_tela_inteira_som_do_pc", op, seg, vec![]));
        }
        None => {
            resultados.push(json!({"cenario": "video_no_navegador", "erro": "Chrome/Edge nao encontrado"}));
            return;
        }
    }
    if let Some(nav) = Navegador::abrir(pagina, true) {
        let op = Opcoes { fonte: Fonte::Tela(0), fps: 30, som: Som::Computador, ..base.clone() };
        resultados.push(cenario(hub, "video_em_tela_cheia_som_do_pc", op, seg, vec![]));
        if let Some((id, titulo)) = nav.janela() {
            let op =
                Opcoes { fonte: Fonte::Janela { id, titulo }, fps: 30, som: Som::Programa { pid: nav.filho.id(), nome: nav.nome.clone() }, ..base.clone() };
            resultados.push(cenario(hub, "video_em_tela_cheia_janela_som_do_programa", op, seg, vec![]));
        }
    }
    // YouTube de verdade (video publico, sem DRM), no navegador de teste.
    if let Some(nav) = Navegador::abrir_url("https://www.youtube.com/watch?v=aqz-KE-bpKQ", false) {
        std::thread::sleep(Duration::from_secs(8)); // carregamento/propaganda
        if let Some((id, titulo)) = nav.janela() {
            let op =
                Opcoes { fonte: Fonte::Janela { id, titulo }, fps: 30, som: Som::Programa { pid: nav.filho.id(), nome: nav.nome.clone() }, ..base.clone() };
            resultados.push(cenario(hub, "youtube_janela_som_do_programa", op, seg, vec![]));
        }
        let op = Opcoes { fonte: Fonte::Tela(0), fps: 30, som: Som::Computador, ..base.clone() };
        resultados.push(cenario(hub, "youtube_tela_som_do_pc", op, seg, vec![]));
    }
}

// ------------------------------------------------------------------ espectador real
/// Controle do navegador de teste pelo DevTools (so 127.0.0.1): entra na sala
/// pelo LINK PUBLICO com o PIN, como uma pessoa, e le o que ela recebe.
struct Cdp {
    ws: tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<std::net::TcpStream>>,
    id: u64,
}

impl Cdp {
    fn conectar(porta: u16) -> Result<Self, String> {
        use std::io::{Read, Write};
        let mut ultimo_erro = String::new();
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(500));
            let r = (|| -> Result<Self, String> {
                let mut t = std::net::TcpStream::connect(("127.0.0.1", porta)).map_err(|e| e.to_string())?;
                t.set_read_timeout(Some(Duration::from_secs(5))).ok();
                write!(t, "GET /json/list HTTP/1.1\r\nHost: 127.0.0.1:{porta}\r\nConnection: close\r\n\r\n").map_err(|e| e.to_string())?;
                let mut resp = String::new();
                t.read_to_string(&mut resp).map_err(|e| e.to_string())?;
                let corpo = resp.split("\r\n\r\n").nth(1).ok_or("resposta sem corpo")?;
                let lista: Value = serde_json::from_str(corpo).map_err(|e| e.to_string())?;
                let url = lista
                    .as_array()
                    .and_then(|a| a.iter().find(|x| x["type"] == "page"))
                    .and_then(|x| x["webSocketDebuggerUrl"].as_str())
                    .ok_or("sem pagina")?
                    .to_string();
                let (ws, _) = tungstenite::connect(url.as_str()).map_err(|e| e.to_string())?;
                if let tungstenite::stream::MaybeTlsStream::Plain(s) = ws.get_ref() {
                    s.set_read_timeout(Some(Duration::from_secs(10))).ok();
                }
                Ok(Cdp { ws, id: 0 })
            })();
            match r {
                Ok(c) => return Ok(c),
                Err(e) => ultimo_erro = e,
            }
        }
        Err(format!("DevTools: {ultimo_erro}"))
    }

    /// Roda JavaScript na pagina de quem assiste e devolve o valor.
    fn js(&mut self, expr: &str) -> Result<Value, String> {
        self.id += 1;
        let pedido = json!({"id": self.id, "method": "Runtime.evaluate", "params": {"expression": expr, "awaitPromise": true, "returnByValue": true}});
        self.ws.send(tungstenite::Message::Text(pedido.to_string())).map_err(|e| e.to_string())?;
        loop {
            match self.ws.read().map_err(|e| e.to_string())? {
                tungstenite::Message::Text(t) => {
                    let v: Value = serde_json::from_str(&t).map_err(|e| e.to_string())?;
                    if v["id"] == self.id {
                        if let Some(ex) = v["result"]["exceptionDetails"].as_object() {
                            return Err(format!("js: {}", ex.get("text").and_then(|x| x.as_str()).unwrap_or("erro")));
                        }
                        return Ok(v["result"]["result"]["value"].clone());
                    }
                }
                tungstenite::Message::Close(_) => return Err("DevTools fechou".into()),
                _ => {}
            }
        }
    }
}

/// Uma pessoa assistindo PELO LINK PUBLICO (Cloudflare/SSH) num navegador de
/// teste: mede o que ela ve (transporte, resolucao, quadros/s, banda, fluidez).
fn espectador_real(hub: &Arc<Hub>, nome: &str, seguranca: crate::ajustes::Seguranca, seg: u64, base: &Opcoes) -> Value {
    let mut aj = hub.ajustes.lock().unwrap().clone();
    aj.seguranca = seguranca;
    hub.aplicar_ajustes(aj);
    let Some(link) = hub.link_completo().filter(|l| l.starts_with("https://")) else {
        return json!({"cenario": nome, "erro": format!("sem link publico ({:?})", hub.link.lock().unwrap().erro)});
    };
    let pin = hub.sala().pin;
    let provedor = hub.link.lock().unwrap().provedor.clone();
    crate::log!("teste local: {nome} - espectador pelo link publico ({provedor})");
    let c = midia::iniciar(hub.clone(), base.clone());
    let porta = 9333;
    let extra = vec![format!("--remote-debugging-port={porta}")];
    let Some(nav) = Navegador::abrir_com(&link, false, "telalink-teste-espectador", &extra) else {
        midia::parar(hub, &c);
        return json!({"cenario": nome, "erro": "navegador de teste nao abriu"});
    };
    let mut amostras = Vec::new();
    let mut erro = String::new();
    match Cdp::conectar(porta) {
        Ok(mut cdp) => {
            let entrar = format!(
                "(() => {{ const p = document.getElementById('pin'); p.value = '{pin}'; p.dispatchEvent(new Event('input', {{bubbles: true}})); document.getElementById('btnJoin').click(); return true; }})()"
            );
            if let Err(e) = cdp.js(&entrar) {
                erro = e;
            }
            std::thread::sleep(Duration::from_secs(8)); // entra, negocia e comeca a imagem
            *c.medidas.lock().unwrap() = Medidas::new(Instant::now());
            for _ in 0..seg {
                std::thread::sleep(Duration::from_secs(1));
                let leitura = "(async () => { const t = window.__telalink; if (!t) return null; \
                    return { transporte: t.transport, quadros: await t.framesReceived(), q: await t.quality(), fluidez: t.smoothness(), \
                    reconectando: t.reconnecting, buffer: t.playout() }; })()";
                match cdp.js(leitura) {
                    Ok(v) => amostras.push(v),
                    Err(e) => {
                        erro = e;
                        break;
                    }
                }
            }
            if let Ok(d) = cdp.js("JSON.stringify(window.__telalink && window.__telalink.diag)") {
                amostras.push(json!({"diag": d}));
            }
        }
        Err(e) => erro = e,
    }
    let fps = c.opcoes().fps;
    let rel = c.medidas.lock().unwrap().relatorio(fps);
    let m = hub.midia.lock().unwrap().clone();
    let transportes: Vec<String> = hub.pessoas.lock().unwrap().values().map(|p| p.transporte.clone()).collect();
    drop(nav);
    std::thread::sleep(Duration::from_secs(1));
    midia::parar(hub, &c);
    // Resumo do que a pessoa recebeu (ignora as primeiras leituras).
    let qs: Vec<&Value> = amostras.iter().filter_map(|a| a.get("q")).filter(|q| !q.is_null()).collect();
    let col = |k: &str| -> Vec<f32> { qs.iter().filter_map(|q| q[k].as_f64()).map(|x| x as f32).filter(|x| *x > 0.0).collect() };
    json!({
        "cenario": nome,
        "link": provedor,
        "erro": erro,
        "transportes_no_host": transportes,
        "transporte_visto": amostras.iter().rev().find_map(|a| a["transporte"].as_str()).unwrap_or(""),
        "recebido_fps": resumo_de(col("fps")),
        "recebido_mbps": resumo_de(col("bps").into_iter().map(|b| b / 1_000_000.0).collect()),
        "recebido_altura": resumo_de(col("height")),
        "fluidez": amostras.iter().rev().find_map(|a| a.get("fluidez").cloned()).unwrap_or(Value::Null),
        "codificador": m.codificador, "enviando": format!("{}x{}", m.largura, m.altura), "kbps_codificador": m.kbps,
        "transmissor": rel,
        "amostras": amostras,
    })
}

fn todos_cenarios(hub: &Arc<Hub>, seg: u64, pagina: Option<PathBuf>) -> Value {
    let mut resultados = Vec::new();
    let base = Opcoes { fonte: Fonte::Tela(0), altura_max: 1080, fps: 60, som: Som::Computador, ..Opcoes::default() };

    // PRIMEIRO o que mais importa: uma pessoa assistindo pelo link publico,
    // direta (P2P) e pela retransmissao, com um video tocando na tela.
    let ajustes_antes = hub.ajustes.lock().unwrap().clone();
    for _ in 0..90 {
        if hub.link.lock().unwrap().estado == "pronto" {
            break;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    let video = pagina.as_ref().filter(|p| p.exists()).and_then(|p| Navegador::abrir(p, false));
    resultados.push(espectador_real(hub, "pessoa_pelo_link_direta_p2p", crate::ajustes::Seguranca::Padrao, seg + 8, &base));
    resultados.push(espectador_real(hub, "pessoa_pelo_link_retransmissao", crate::ajustes::Seguranca::Maxima, seg + 8, &base));
    drop(video);
    hub.aplicar_ajustes(ajustes_antes);

    resultados.push(cenario(hub, "tela_1080p_60_placa", base.clone(), seg, vec![]));
    resultados.push(cenario(hub, "tela_1080p_30_placa", Opcoes { fps: 30, ..base.clone() }, seg, vec![]));
    match achar_janela_de_teste() {
        Some(id) => {
            let op = Opcoes {
                fonte: Fonte::Janela { id, titulo: TITULO.into() },
                altura_max: 720,
                fps: 60,
                som: Som::Programa { pid: std::process::id(), nome: "telalink".into() },
                ..base.clone()
            };
            resultados.push(cenario(hub, "janela_720p_60_som_do_programa", op, seg, vec![]));
        }
        None => resultados.push(json!({"cenario": "janela", "erro": "janela de teste nao encontrada"})),
    }
    let ao_vivo: Vec<(u64, &'static str, Acao)> = vec![
        (seg / 4, "qualidade -> 720p", Box::new(|c: &Controle| midia::ajustar(c, |o| o.altura_max = 720))),
        (seg / 2, "pausar", Box::new(|c: &Controle| midia::ajustar(c, |o| o.pausado = true))),
        (seg / 2 + 2, "continuar", Box::new(|c: &Controle| midia::ajustar(c, |o| o.pausado = false))),
        (
            seg * 3 / 4,
            "30 quadros/s + volume 50% + banda 4 Mbps",
            Box::new(|c: &Controle| {
                midia::ajustar(c, |o| {
                    o.fps = 30;
                    o.volume = 50;
                    o.banda_max = 4_000;
                })
            }),
        ),
    ];
    resultados.push(cenario(hub, "ajustes_ao_vivo", base.clone(), seg.max(8), ao_vivo));
    if let Some(p) = &pagina {
        cenarios_de_video(hub, seg, p, &base, &mut resultados);
    }
    resultados.push(cenario(
        hub,
        "tela_720p_30_processador",
        Opcoes { altura_max: 720, fps: 30, codificador: midia::Processamento::Processador, ..base.clone() },
        seg,
        vec![],
    ));
    json!({
        "versao": env!("CARGO_PKG_VERSION"),
        "segundos_por_cenario": seg,
        "encontrado": listas(),
        "cenarios": resultados,
    })
}

/// Janela que muda a cada quadro (barra correndo + contador), para medir o ritmo.
struct Animacao {
    inicio: Instant,
    quadros: u64,
    estado: Arc<Mutex<String>>,
}

impl eframe::App for Animacao {
    fn update(&mut self, ctx: &egui::Context, _f: &mut eframe::Frame) {
        self.quadros += 1;
        let t = self.inicio.elapsed().as_secs_f32();
        egui::CentralPanel::default().frame(egui::Frame::none().fill(egui::Color32::from_rgb(20, 24, 40))).show(ctx, |ui| {
            let r = ui.max_rect();
            let x = r.left() + (t * 0.5).fract() * r.width();
            ui.painter().rect_filled(
                egui::Rect::from_min_max(egui::pos2(x - 30.0, r.top()), egui::pos2(x + 30.0, r.bottom())),
                0.0,
                egui::Color32::from_rgb(90, 200, 255),
            );
            let cor = egui::Color32::from_rgb((self.quadros * 7 % 255) as u8, 120, 160);
            ui.painter().circle_filled(r.center(), 40.0 + 20.0 * (t * 3.0).sin(), cor);
            ui.painter().text(
                r.left_top() + egui::vec2(20.0, 20.0),
                egui::Align2::LEFT_TOP,
                format!("quadro {}   {:.3} s", self.quadros, t),
                egui::FontId::monospace(28.0),
                egui::Color32::WHITE,
            );
            let e = self.estado.lock().unwrap().clone();
            ui.painter().text(r.left_bottom() + egui::vec2(20.0, -20.0), egui::Align2::LEFT_BOTTOM, e, egui::FontId::proportional(20.0), egui::Color32::WHITE);
        });
        ctx.request_repaint();
    }
}

pub fn rodar(hub: Arc<Hub>, seg: u64, arquivo: PathBuf, pagina: Option<PathBuf>) {
    midia::DIAGNOSTICO.store(true, std::sync::atomic::Ordering::Relaxed);
    *PASTA_MINIATURAS.lock().unwrap() = arquivo.parent().map(|p| p.join("telalink-nativo-miniaturas"));
    let opcoes = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([960.0, 540.0]).with_position([40.0, 40.0]).with_title(TITULO),
        vsync: true,
        ..Default::default()
    };
    let estado = Arc::new(Mutex::new("TelaLink: teste local em andamento - pode deixar esta janela aberta".to_string()));
    let e2 = estado.clone();
    let r = eframe::run_native(
        TITULO,
        opcoes,
        Box::new(move |cc| {
            let ctx = cc.egui_ctx.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(2));
                let rel = todos_cenarios(&hub, seg, pagina);
                let txt = serde_json::to_string_pretty(&rel).unwrap_or_default();
                let _ = std::fs::write(&arquivo, &txt);
                println!("{txt}");
                crate::log!("teste local concluido: {}", arquivo.display());
                *e2.lock().unwrap() = "Teste concluido.".into();
                std::thread::sleep(Duration::from_millis(500));
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            });
            Ok(Box::new(Animacao { inicio: Instant::now(), quadros: 0, estado }))
        }),
    );
    if let Err(e) = r {
        crate::log!("[ERRO] teste local: {e}");
    }
}
