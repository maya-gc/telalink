//! Midia: captura da tela/janela, codificacao e som. Arquitetura de portas e
//! adaptadores (estudo DAR): o resto do programa so conhece `iniciar`/`parar`/
//! `ajustar` e recebe pacotes prontos pelo `Hub`. Adaptador Windows: Windows
//! Graphics Capture + conversao na GPU (D3D11) + H.264 na placa de video via
//! Media Foundation (NVENC/AMF/Quick Sync), reserva por software; som por
//! WASAPI (computador, dispositivo, so um programa, microfone) + Opus.

use crate::hub::Hub;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Instant;

pub mod cor;
pub mod medidas;
#[cfg(windows)]
mod win;

pub use medidas::Medidas;

/// O que transmitir.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fonte {
    /// Monitor (indice na lista de `telas()`; o principal e o 0).
    Tela(usize),
    /// Uma janela (identificador do Windows; nao e salvo entre aberturas).
    Janela { id: isize, titulo: String },
}

/// Qual som enviar.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Som {
    Nenhum,
    /// Tudo o que toca no dispositivo de saida padrao.
    Computador,
    /// Tudo o que toca num dispositivo de saida especifico (id do Windows).
    Dispositivo {
        id: String,
        nome: String,
    },
    /// So o som de um programa (e dos processos filhos dele), como no Discord.
    Programa {
        pid: u32,
        nome: String,
    },
}

/// Onde a imagem e convertida e codificada.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Processamento {
    /// A melhor placa de video do PC (NVIDIA NVENC, AMD AMF ou Intel Quick Sync).
    #[default]
    Automatico,
    Nvidia,
    Amd,
    Intel,
    /// Tudo no processador (mais pesado; so para diagnostico ou PC sem placa).
    Processador,
}

impl Processamento {
    pub fn nome(self) -> &'static str {
        match self {
            Processamento::Automatico => "Placa de video (automatico)",
            Processamento::Nvidia => "NVIDIA (NVENC)",
            Processamento::Amd => "AMD (AMF)",
            Processamento::Intel => "Intel (Quick Sync)",
            Processamento::Processador => "Processador (CPU)",
        }
    }
    /// Trecho do nome do codificador da placa (filtro); None = qualquer.
    pub fn fabricante(self) -> Option<&'static str> {
        match self {
            Processamento::Nvidia => Some("nvidia"),
            Processamento::Amd => Some("amd"),
            Processamento::Intel => Some("intel"),
            _ => None,
        }
    }
}

/// Preset do codificador da placa (vira o "QualityVsSpeed" da Media Foundation,
/// que a NVENC traduz para os presets P1..P7).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Preset {
    Velocidade,
    Equilibrado,
    /// Padrao: placas atuais codificam 1080p60 com folga no capricho alto.
    #[default]
    Qualidade,
    Maxima,
}

impl Preset {
    pub fn nome(self) -> &'static str {
        match self {
            Preset::Velocidade => "Velocidade (menos carga)",
            Preset::Equilibrado => "Equilibrado",
            Preset::Qualidade => "Qualidade",
            Preset::Maxima => "Qualidade maxima",
        }
    }
    pub fn valor(self) -> u32 {
        match self {
            Preset::Velocidade => 20,
            Preset::Equilibrado => 50,
            Preset::Qualidade => 80,
            Preset::Maxima => 100,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Opcoes {
    pub fonte: Fonte,
    /// Altura maxima enviada (0 = original).
    pub altura_max: u32,
    pub fps: u32,
    /// Limite de banda em kbps (0 = automatico).
    pub banda_max: u32,
    /// Texto/detalhes (prioriza nitidez) em vez de movimento (prioriza fluidez).
    pub detalhe: bool,
    /// Onde codificar: placa de video (qual) ou processador.
    pub codificador: Processamento,
    /// Capricho do codificador da placa: mais qualidade x menos carga.
    pub preset: Preset,
    pub som: Som,
    /// Volume do som enviado, 0 a 200 (%).
    pub volume: u32,
    pub mudo: bool,
    /// Somar o microfone (id do dispositivo; vazio = microfone padrao).
    pub microfone: Option<String>,
    pub volume_mic: u32,
    pub mic_mudo: bool,
    pub pausado: bool,
}

impl Default for Opcoes {
    fn default() -> Self {
        Opcoes {
            fonte: Fonte::Tela(0),
            altura_max: 1080,
            fps: 30,
            banda_max: 0,
            detalhe: false,
            codificador: Processamento::Automatico,
            preset: Preset::Qualidade,
            som: Som::Computador,
            volume: 100,
            mudo: false,
            microfone: None,
            volume_mic: 100,
            mic_mudo: false,
            pausado: false,
        }
    }
}

/// Opcoes salvas entre aberturas (nativo-config.json na pasta de dados).
/// Janela e programa escolhidos nao sao salvos (mudam a cada abertura).
pub fn carregar_opcoes(pasta: &std::path::Path) -> Opcoes {
    let mut o: Opcoes = std::fs::read_to_string(pasta.join("nativo-config.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    o.pausado = false;
    o.fps = if o.fps >= 45 { 60 } else { 30 };
    o.volume = o.volume.min(200);
    o.volume_mic = o.volume_mic.min(200);
    o
}

pub fn salvar_opcoes(pasta: &std::path::Path, o: &Opcoes) {
    let mut s = o.clone();
    if matches!(s.fonte, Fonte::Janela { .. }) {
        s.fonte = Fonte::Tela(0);
    }
    if matches!(s.som, Som::Programa { .. }) {
        s.som = Som::Computador;
    }
    s.pausado = false;
    let _ = std::fs::create_dir_all(pasta);
    if let Ok(t) = serde_json::to_string_pretty(&s) {
        let _ = std::fs::write(pasta.join("nativo-config.json"), t);
    }
}

pub const QUALIDADES: [(&str, u32); 6] = [
    ("Automatica (ate 1080p)", 1080),
    ("Maxima (original)", 0),
    ("Muito alta (1440p)", 1440),
    ("Alta (1080p)", 1081),
    ("Media (720p)", 720),
    ("Economica (480p)", 480),
];

/// Altura real de um valor de `QUALIDADES` (1081 = "Alta (1080p)" fixa, mesma altura).
pub fn altura_de(q: u32) -> u32 {
    if q == 1081 {
        1080
    } else {
        q
    }
}

/// Estado vivo da transmissao: as opcoes podem mudar SEM parar (o laco de video
/// e o de som conferem a versao a cada volta e se ajustam).
pub struct Controle {
    pub rodando: AtomicBool,
    pub opcoes: Mutex<Opcoes>,
    pub versao: AtomicU64,
    pub medidas: Mutex<Medidas>,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

impl Controle {
    pub fn opcoes(&self) -> Opcoes {
        self.opcoes.lock().unwrap().clone()
    }
    pub fn versao(&self) -> u64 {
        self.versao.load(Ordering::Acquire)
    }
}

#[derive(Clone, Debug)]
pub struct ItemLista {
    pub nome: String,
    pub id: String,
    pub pid: u32,
}

/// Monitores ("Tela 1 - 1920x1080 (principal)").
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

/// Janelas abertas que da para transmitir (id = HWND).
pub fn janelas() -> Vec<ItemLista> {
    #[cfg(windows)]
    {
        win::fontes::janelas()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Dispositivos de saida de som (para enviar o que toca neles).
pub fn saidas_de_som() -> Vec<ItemLista> {
    #[cfg(windows)]
    {
        win::fontes::dispositivos_som(false)
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Microfones e entradas de som.
pub fn microfones() -> Vec<ItemLista> {
    #[cfg(windows)]
    {
        win::fontes::dispositivos_som(true)
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Programas com janela (para "so o som deste programa").
pub fn programas() -> Vec<ItemLista> {
    #[cfg(windows)]
    {
        win::fontes::programas()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Liga coletas extras so do teste local (miniaturas da imagem enviada).
pub static DIAGNOSTICO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Relogio comum dos horarios dos pacotes (microssegundos).
#[allow(dead_code)]
pub fn relogio_us() -> i64 {
    #[cfg(windows)]
    {
        win::agora_us()
    }
    #[cfg(not(windows))]
    {
        0
    }
}

pub fn suportado() -> bool {
    cfg!(windows)
}

pub fn iniciar(hub: Arc<Hub>, op: Opcoes) -> Arc<Controle> {
    let c = Arc::new(Controle {
        rodando: AtomicBool::new(true),
        opcoes: Mutex::new(op),
        versao: AtomicU64::new(1),
        medidas: Mutex::new(Medidas::new(Instant::now())),
        threads: Mutex::new(Vec::new()),
    });
    hub.transmitindo.store(true, Ordering::Relaxed);
    #[cfg(windows)]
    {
        let mut t = c.threads.lock().unwrap();
        t.push(win::iniciar_video(hub.clone(), c.clone()));
        t.push(win::iniciar_som(hub.clone(), c.clone()));
    }
    #[cfg(not(windows))]
    {
        hub.midia.lock().unwrap().erro = "Transmitir por este sistema chega numa proxima fase (por enquanto: Windows).".into();
    }
    c
}

/// Muda opcoes AO VIVO (quem assiste continua conectado).
pub fn ajustar(c: &Controle, f: impl FnOnce(&mut Opcoes)) {
    let mut o = c.opcoes.lock().unwrap();
    f(&mut o);
    c.versao.fetch_add(1, Ordering::AcqRel);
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

/// Cartao "Transmissao pausada" (BGRA), como na versao web.
pub fn cartao_pausado(w: u32, h: u32) -> Vec<u8> {
    cartao(w, h, "TRANSMISSAO PAUSADA")
}

/// Cartao com um aviso (BGRA): fundo escuro e texto grande, desenhado com uma
/// fonte de pixels embutida (so maiusculas sem acento).
pub fn cartao(w: u32, h: u32, texto: &str) -> Vec<u8> {
    let (w, h) = (w as usize, h as usize);
    let mut img = vec![0u8; w * h * 4];
    for px in img.chunks_exact_mut(4) {
        px.copy_from_slice(&[40, 24, 17, 255]); // azul bem escuro (BGRA)
    }
    let escala = (w / (texto.len() * 6 + 4)).clamp(2, 24);
    let largura = texto.len() * 6 * escala;
    let (x0, y0) = (w.saturating_sub(largura) / 2, h.saturating_sub(7 * escala) / 2);
    for (i, ch) in texto.chars().enumerate() {
        let g = glifo(ch);
        for (lin, bits) in g.iter().enumerate() {
            for col in 0..5 {
                if bits & (0b10000 >> col) == 0 {
                    continue;
                }
                for dy in 0..escala {
                    for dx in 0..escala {
                        let x = x0 + (i * 6 + col) * escala + dx;
                        let y = y0 + lin * escala + dy;
                        if x < w && y < h {
                            img[(y * w + x) * 4..(y * w + x) * 4 + 4].copy_from_slice(&[240, 240, 240, 255]);
                        }
                    }
                }
            }
        }
    }
    img
}

fn glifo(c: char) -> [u8; 7] {
    match c {
        'T' => [0x1f, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'R' => [0x1e, 0x11, 0x11, 0x1e, 0x14, 0x12, 0x11],
        'A' => [0x0e, 0x11, 0x11, 0x1f, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'S' => [0x0f, 0x10, 0x10, 0x0e, 0x01, 0x01, 0x1e],
        'M' => [0x11, 0x1b, 0x15, 0x15, 0x11, 0x11, 0x11],
        'I' => [0x0e, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0e],
        'O' => [0x0e, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0e],
        'P' => [0x1e, 0x11, 0x11, 0x1e, 0x10, 0x10, 0x10],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0e],
        'D' => [0x1e, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1e],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0c],
        'E' => [0x1f, 0x10, 0x10, 0x1e, 0x10, 0x10, 0x1f],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1f],
        'F' => [0x1f, 0x10, 0x10, 0x1e, 0x10, 0x10, 0x10],
        'C' => [0x0e, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0e],
        'H' => [0x11, 0x11, 0x11, 0x1f, 0x11, 0x11, 0x11],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0a, 0x04],
        _ => [0; 7],
    }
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
        assert_eq!(altura_de(1081), 1080);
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

    #[test]
    fn cartao() {
        let img = cartao_pausado(640, 360);
        assert_eq!(img.len(), 640 * 360 * 4);
        assert!(img.chunks_exact(4).any(|p| p[0] == 240), "tem texto");
        let mut c = Opcoes::default();
        c.fonte = Fonte::Janela { id: 5, titulo: "x".into() };
        let j = serde_json::to_string(&c).unwrap();
        assert_eq!(serde_json::from_str::<Opcoes>(&j).unwrap(), c, "salva e le de volta");
    }
}
