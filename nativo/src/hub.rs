//! Estado central: sala, pessoas assistindo, distribuicao dos pacotes e o que a
//! interface mostra. Servidor, midia e janela so conversam por aqui.
//!
//! Distribuicao (mesma regra do servidor da versao web): cada pacote e cifrado
//! UMA vez e enviado a todos; quem tem fila grande (internet lenta) recebe so
//! quadros-chave ate a fila esvaziar, sem atrasar os outros.

use crate::ajustes::{Ajustes, Seguranca};
use crate::cripto::{self, Canal, Chaves};
use crate::direto::{self, Direto, Ponte};
use crate::pacote;
use crate::sala::Sala;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

pub const MAX_PESSOAS: usize = 50;
pub const MAX_TENTATIVAS_PIN: u32 = 10;
pub const PAUSA_PIN: Duration = Duration::from_secs(5 * 60);
const FILA_SUAVE: usize = 1_536 * 1024; // acima: so quadros-chave
const FILA_DURA: usize = 6 * 1024 * 1024; // acima: descarta tudo
pub const CODEC_H264: &str = "avc1.640034";

pub enum Saida {
    Texto(String),
    Binario(Arc<Vec<u8>>),
    Fechar,
}

pub struct Pessoa {
    pub tx: mpsc::UnboundedSender<Saida>,
    pub na_fila: Arc<AtomicUsize>,
    pub canal: Canal,
    pub retransmissao: bool,
    pub precisa_chave: bool,
    pub ip: String,
    pub desde: Instant,
    pub atraso_ms: Option<(u32, Instant)>,
    /// Como esta recebendo: "direta" (WebRTC) ou "retransmissao".
    pub transporte: String,
}

#[derive(Clone, Default)]
pub struct Link {
    pub estado: String, // "preparando" | "pronto" | "desligado" | "erro"
    pub base: Option<String>,
    pub provedor: String,
    pub erro: String,
}

#[derive(Clone, Default)]
pub struct InfoMidia {
    pub codificador: String,
    pub na_placa: bool,
    pub largura: u32,
    pub altura: u32,
    pub fps: f32,
    pub kbps: u32,
    pub erro: String,
    pub som: String,
    pub gpu: String,
    /// Quadros que sairam com atraso (> 2x o intervalo) nos ultimos instantes.
    pub engasgos: u32,
    /// Quanto da imagem enviada esta preta (0..1), medido 1x por segundo.
    pub preto: f32,
    /// Pico do som enviado no ultimo segundo (0..1); 0 = silencio.
    pub nivel_som: f32,
}

pub struct Hub {
    pub pasta: PathBuf,
    sala: Mutex<Sala>,
    chaves: Mutex<Chaves>,
    pub pessoas: Mutex<HashMap<String, Pessoa>>,
    pub link: Mutex<Link>,
    pub midia: Mutex<InfoMidia>,
    pub pedir_chave: AtomicBool,
    ultimo_pedido_chave: Mutex<Instant>,
    vseq: AtomicU32,
    aseq: AtomicU32,
    pub trancada: AtomicBool,
    tentativas: Mutex<(u32, Option<Instant>, u32)>, // (seguidas, pausa ate, total)
    falhas_ip: Mutex<HashMap<String, (u32, Instant)>>,
    pub transmitindo: AtomicBool,
    pub eventos: Mutex<Vec<String>>,
    pub ajustes: Mutex<Ajustes>,
    direto: Mutex<Option<Arc<Direto>>>,
}

/// A conexao direta conversa com o hub por aqui (sem prender o hub vivo).
struct PonteHub(std::sync::Weak<Hub>);

impl Ponte for PonteHub {
    fn sinal(&self, id: &str, msg: Value) {
        if let Some(h) = self.0.upgrade() {
            h.enviar_sinal(id, &msg);
        }
    }
    fn quadro_chave(&self) {
        if let Some(h) = self.0.upgrade() {
            h.solicitar_chave(false);
        }
    }
    fn estado(&self, id: &str, conectado: bool) {
        if let Some(h) = self.0.upgrade() {
            if let Some(p) = h.pessoas.lock().unwrap().get_mut(id) {
                if conectado {
                    p.transporte = "direta".into();
                }
            }
            if conectado {
                h.solicitar_chave(true);
            }
        }
    }
    fn log(&self, texto: String) {
        crate::log!("{texto}");
    }
}

impl Hub {
    pub fn novo(pasta: PathBuf) -> Arc<Self> {
        let sala = Sala::carregar_ou_criar(&pasta);
        let chaves = cripto::derivar(&sala.chave_bytes(), &sala.id);
        let ajustes = Ajustes::carregar(&pasta);
        let hub = Arc::new(Hub {
            pasta,
            sala: Mutex::new(sala),
            chaves: Mutex::new(chaves),
            pessoas: Mutex::new(HashMap::new()),
            link: Mutex::new(Link { estado: "preparando".into(), ..Default::default() }),
            midia: Mutex::new(InfoMidia::default()),
            pedir_chave: AtomicBool::new(true),
            ultimo_pedido_chave: Mutex::new(Instant::now() - Duration::from_secs(5)),
            vseq: AtomicU32::new(0),
            aseq: AtomicU32::new(0),
            trancada: AtomicBool::new(false),
            tentativas: Mutex::new((0, None, 0)),
            falhas_ip: Mutex::new(HashMap::new()),
            transmitindo: AtomicBool::new(false),
            eventos: Mutex::new(Vec::new()),
            ajustes: Mutex::new(ajustes),
            direto: Mutex::new(None),
        });
        match Direto::novo(Arc::new(PonteHub(Arc::downgrade(&hub)))) {
            Ok(d) => *hub.direto.lock().unwrap() = Some(d),
            Err(e) => crate::log!("[AVISO] conexao direta indisponivel: {e} (todos pela retransmissao)"),
        }
        hub
    }

    fn direto(&self) -> Option<Arc<Direto>> {
        self.direto.lock().unwrap().clone()
    }

    /// Mensagem de sinalizacao cifrada para uma pessoa.
    pub fn enviar_sinal(&self, id: &str, msg: &Value) {
        let mut p = self.pessoas.lock().unwrap();
        if let Some(pessoa) = p.get_mut(id) {
            let s = pessoa.canal.selar("h2v", msg);
            let _ = pessoa.tx.send(Saida::Texto(json!({"type": "signal", "from": "host", "data": s}).to_string()));
        }
    }

    /// Esta pessoa pode receber pela conexao direta agora?
    fn cabe_direto(&self) -> bool {
        let a = self.ajustes.lock().unwrap().clone();
        a.seguranca == Seguranca::Padrao && self.direto().map(|d| d.quantos() < a.max_direto as usize).unwrap_or(false)
    }

    /// Banda que os navegadores diretos dizem aguentar (kbps).
    pub fn banda_direta(&self) -> Option<u32> {
        self.direto().and_then(|d| d.banda_kbps())
    }

    /// Ajustes mudaram: a politica de seguranca vale na hora para quem ja assiste.
    pub fn aplicar_ajustes(&self, novo: Ajustes) {
        let antes = std::mem::replace(&mut *self.ajustes.lock().unwrap(), novo.clone());
        novo.salvar(&self.pasta);
        if antes.seguranca != novo.seguranca {
            let politica = if novo.seguranca == Seguranca::Maxima { "relay" } else { "auto" };
            if novo.seguranca == Seguranca::Maxima {
                if let Some(d) = self.direto() {
                    d.fechar_todos();
                }
            }
            let ids: Vec<String> = self.pessoas.lock().unwrap().keys().cloned().collect();
            for id in ids {
                self.enviar_sinal(&id, &json!({"kind": "policy", "policy": politica}));
            }
        }
    }

    pub fn evento(&self, txt: impl Into<String>) {
        let t = txt.into();
        crate::log!("{t}");
        let mut e = self.eventos.lock().unwrap();
        e.push(t);
        if e.len() > 50 {
            e.remove(0);
        }
    }

    pub fn sala(&self) -> Sala {
        self.sala.lock().unwrap().clone()
    }

    pub fn link_completo(&self) -> Option<String> {
        let base = self.link.lock().unwrap().base.clone()?;
        Some(self.sala().link(&base))
    }

    pub fn convite(&self) -> Option<String> {
        let l = self.link_completo()?;
        Some(format!("Assista minha tela pelo TelaLink:\n{}\nPIN: {}", l, self.sala().pin))
    }

    pub fn novo_pin(&self) -> String {
        let mut s = self.sala.lock().unwrap();
        s.pin = crate::sala::novo_pin();
        s.salvar(&self.pasta);
        *self.tentativas.lock().unwrap() = (0, None, 0);
        s.pin.clone()
    }

    /// "Gerar link novo": sala, chave e PIN novos; quem estava assistindo sai.
    pub fn link_novo(&self) {
        let nova = Sala::nova();
        nova.salvar(&self.pasta);
        *self.chaves.lock().unwrap() = cripto::derivar(&nova.chave_bytes(), &nova.id);
        *self.sala.lock().unwrap() = nova;
        *self.tentativas.lock().unwrap() = (0, None, 0);
        let mut p = self.pessoas.lock().unwrap();
        for (_, pessoa) in p.drain() {
            let _ = pessoa.tx.send(Saida::Texto(json!({"type": "error", "reason": "sala-inexistente"}).to_string()));
            let _ = pessoa.tx.send(Saida::Fechar);
        }
        self.evento("Link novo gerado: o link antigo deixou de valer.");
    }

    // ------------------------------------------------------------ entrada
    pub fn ip_bloqueado(&self, ip: &str) -> bool {
        let mut f = self.falhas_ip.lock().unwrap();
        match f.get(ip) {
            Some((n, desde)) if desde.elapsed() < Duration::from_secs(15 * 60) => *n >= 30,
            Some(_) => {
                f.remove(ip);
                false
            }
            None => false,
        }
    }

    fn falha_ip(&self, ip: &str) {
        let mut f = self.falhas_ip.lock().unwrap();
        let e = f.entry(ip.to_string()).or_insert((0, Instant::now()));
        e.0 += 1;
    }

    /// Confere sala e PIN. Ok(()) = pode entrar; Err(motivo) = mensagem de erro do protocolo.
    pub fn conferir_entrada(&self, sala_id: &str, pin: &str, ip: &str) -> Result<(), &'static str> {
        use subtle::ConstantTimeEq;
        if self.ip_bloqueado(ip) {
            return Err("bloqueado");
        }
        let sala = self.sala();
        if sala_id != sala.id {
            self.falha_ip(ip);
            return Err("sala-inexistente");
        }
        let mut t = self.tentativas.lock().unwrap();
        if let Some(ate) = t.1 {
            if Instant::now() < ate {
                return Err("bloqueado");
            }
            t.1 = None;
        }
        let ok = pin.len() == 6 && bool::from(pin.as_bytes().ct_eq(sala.pin.as_bytes()));
        if !ok {
            t.0 += 1;
            t.2 += 1;
            self.falha_ip(ip);
            let total = t.2;
            if t.0 >= MAX_TENTATIVAS_PIN {
                t.1 = Some(Instant::now() + PAUSA_PIN);
                t.0 = 0;
                drop(t);
                self.evento(format!("PIN errado {total} vezes: novas entradas pausadas por 5 minutos. Use \"Novo PIN\" se nao foi alguem seu."));
                return Err("bloqueado");
            }
            drop(t);
            self.evento(format!("Alguem errou o PIN ({total} no total)."));
            return Err("pin-invalido");
        }
        drop(t);
        if self.trancada.load(Ordering::Relaxed) {
            return Err("sala-trancada");
        }
        if self.pessoas.lock().unwrap().len() >= MAX_PESSOAS {
            return Err("sala-cheia");
        }
        Ok(())
    }

    pub fn entrar(&self, id: &str, tx: mpsc::UnboundedSender<Saida>, na_fila: Arc<AtomicUsize>, ip: String) {
        let sala = self.sala();
        let chaves = self.chaves.lock().unwrap().clone();
        let mut canal = Canal::novo(chaves.sinalizacao, format!("{}|{}", sala.id, id));
        // Como na versao web: conexao direta (WebRTC) enquanto couber; senao, ou
        // na Seguranca maxima, pela retransmissao cifrada de ponta a ponta.
        let direto = self.cabe_direto();
        let ola = canal.selar("h2v", &json!({"kind": "hello", "policy": if direto { "auto" } else { "relay" }}));
        let _ = tx.send(Saida::Texto(json!({"type": "viewer-accepted", "viewerId": id, "iceServers": direto::ice_servers_json()}).to_string()));
        let _ = tx.send(Saida::Texto(json!({"type": "signal", "from": "host", "data": ola}).to_string()));
        self.pessoas.lock().unwrap().insert(
            id.to_string(),
            Pessoa {
                tx,
                na_fila,
                canal,
                retransmissao: false,
                precisa_chave: true,
                ip,
                desde: Instant::now(),
                atraso_ms: None,
                transporte: "conectando".into(),
            },
        );
        if direto {
            if let Some(d) = self.direto() {
                d.oferecer(id);
            }
        }
        let n = self.pessoas.lock().unwrap().len();
        self.evento(format!("Alguem entrou ({n} assistindo)."));
    }

    pub fn sair(&self, id: &str) {
        if let Some(d) = self.direto() {
            d.fechar(id);
        }
        if self.pessoas.lock().unwrap().remove(id).is_some() {
            let n = self.pessoas.lock().unwrap().len();
            self.evento(format!("Alguem saiu ({n} assistindo)."));
        }
    }

    pub fn remover(&self, id: &str) {
        if let Some(d) = self.direto() {
            d.fechar(id);
        }
        if let Some(p) = self.pessoas.lock().unwrap().remove(id) {
            let _ = p.tx.send(Saida::Texto(json!({"type": "kicked"}).to_string()));
            let _ = p.tx.send(Saida::Fechar);
            self.evento("Uma pessoa foi removida da transmissao.");
        }
    }

    /// Mensagem de sinalizacao cifrada vinda de quem assiste.
    pub fn sinal(&self, id: &str, env: &cripto::Envelope) {
        let v = {
            let mut p = self.pessoas.lock().unwrap();
            let Some(pessoa) = p.get_mut(id) else { return };
            match pessoa.canal.abrir("v2h", env) {
                Ok(v) => {
                    if v["kind"] == "transport" {
                        pessoa.transporte = v["mode"].as_str().unwrap_or("").chars().take(30).collect();
                    }
                    v
                }
                Err(e) => {
                    crate::log!("sinalizacao recusada: {e}");
                    return;
                }
            }
        };
        match v["kind"].as_str() {
            Some("sdp") | Some("ice") => {
                if let Some(d) = self.direto() {
                    d.sinal_de(id, &v);
                }
            }
            Some("want-p2p") => {
                let ja_tem = self.direto().map(|d| d.tem(id)).unwrap_or(false);
                if !ja_tem && self.cabe_direto() {
                    if let Some(d) = self.direto() {
                        d.oferecer(id);
                    }
                } else if !ja_tem {
                    self.enviar_sinal(id, &json!({"kind": "policy", "policy": "relay"}));
                }
            }
            _ => {}
        }
    }

    pub fn quer_retransmissao(&self, id: &str, sim: bool) {
        if let Some(p) = self.pessoas.lock().unwrap().get_mut(id) {
            p.retransmissao = sim;
            p.precisa_chave = true;
            if sim {
                p.transporte = "retransmissao".into();
            }
        }
        // Foi para a retransmissao: a conexao direta dela (se havia) libera a vaga.
        if sim {
            if let Some(d) = self.direto() {
                d.fechar(id);
            }
        }
        if sim {
            self.solicitar_chave(true);
        }
    }

    pub fn precisa_chave(&self, id: &str) {
        if let Some(p) = self.pessoas.lock().unwrap().get_mut(id) {
            p.precisa_chave = true;
        }
        self.solicitar_chave(false);
    }

    pub fn atraso(&self, id: &str, ms: u32) {
        if let Some(p) = self.pessoas.lock().unwrap().get_mut(id) {
            p.atraso_ms = Some((ms.min(60_000), Instant::now()));
        }
    }

    /// Atraso de fila que vale para a banda: o pior; com 3 ou mais, o segundo pior.
    pub fn atraso_para_banda(&self) -> u32 {
        let p = self.pessoas.lock().unwrap();
        let mut v: Vec<u32> = p.values().filter_map(|x| x.atraso_ms.filter(|(_, t)| t.elapsed() < Duration::from_secs(3)).map(|(a, _)| a)).collect();
        v.sort_unstable_by(|a, b| b.cmp(a));
        if v.len() >= 3 {
            v[1]
        } else {
            v.first().copied().unwrap_or(0)
        }
    }

    fn solicitar_chave(&self, ja: bool) {
        let mut u = self.ultimo_pedido_chave.lock().unwrap();
        if ja || u.elapsed() >= Duration::from_secs(1) {
            *u = Instant::now();
            self.pedir_chave.store(true, Ordering::Relaxed);
        }
    }

    pub fn tomar_pedido_chave(&self) -> bool {
        self.pedir_chave.swap(false, Ordering::Relaxed)
    }

    /// Chave da midia (so para o espectador de teste do `--teste-local` conferir os pacotes).
    #[allow(dead_code)]
    pub fn chave_midia(&self) -> [u8; 32] {
        self.chaves.lock().unwrap().midia
    }

    pub fn quantas_pessoas(&self) -> usize {
        self.pessoas.lock().unwrap().len()
    }

    // ------------------------------------------------------------ saida
    pub fn enviar_video(&self, dados: &[u8], chave_quadro: bool, ts_us: i64, dur_us: u32, w: u32, h: u32) {
        if let Some(d) = self.direto() {
            d.enviar_video(dados, ts_us, dur_us);
        }
        if !self.pessoas.lock().unwrap().values().any(|x| x.retransmissao) {
            return; // ninguem na retransmissao: nem cifra o pacote
        }
        let seq = self.vseq.fetch_add(1, Ordering::Relaxed);
        let meta = chave_quadro.then(|| json!({"codec": CODEC_H264, "w": w, "h": h}).to_string());
        let chave = self.chaves.lock().unwrap().midia;
        let pkt = Arc::new(pacote::montar(&chave, pacote::VIDEO, chave_quadro, seq, ts_us, dur_us, meta.as_deref(), dados));
        self.distribuir(pkt, true, chave_quadro);
    }

    pub fn enviar_audio(&self, dados: &[u8], ts_us: i64, dur_us: u32, taxa: u32, canais: u32) {
        if let Some(d) = self.direto() {
            d.enviar_audio(dados, dur_us);
        }
        if !self.pessoas.lock().unwrap().values().any(|x| x.retransmissao) {
            return;
        }
        let seq = self.aseq.fetch_add(1, Ordering::Relaxed);
        let meta = json!({"sr": taxa, "ch": canais}).to_string();
        let chave = self.chaves.lock().unwrap().midia;
        let pkt = Arc::new(pacote::montar(&chave, pacote::AUDIO, true, seq, ts_us, dur_us, Some(&meta), dados));
        self.distribuir(pkt, false, true);
    }

    fn distribuir(&self, pkt: Arc<Vec<u8>>, video: bool, chave_quadro: bool) {
        let mut quer_chave = false;
        let mut p = self.pessoas.lock().unwrap();
        for pessoa in p.values_mut().filter(|x| x.retransmissao) {
            let fila = pessoa.na_fila.load(Ordering::Relaxed);
            if fila > FILA_DURA {
                pessoa.precisa_chave = true;
                continue;
            }
            if video {
                if chave_quadro {
                    if fila > FILA_SUAVE * 2 {
                        pessoa.precisa_chave = true;
                        continue;
                    }
                    pessoa.precisa_chave = false;
                } else if pessoa.precisa_chave || fila > FILA_SUAVE {
                    // So pede quadro-chave quando a fila desta pessoa ja esvaziou:
                    // pedir com a fila cheia so manda mais um quadro grande para
                    // todos e piora (era um ciclo de travadinhas).
                    pessoa.precisa_chave = true;
                    if fila < FILA_SUAVE / 2 {
                        quer_chave = true;
                    }
                    continue;
                }
            } else if fila > FILA_SUAVE {
                continue;
            }
            pessoa.na_fila.fetch_add(pkt.len(), Ordering::Relaxed);
            let _ = pessoa.tx.send(Saida::Binario(pkt.clone()));
        }
        drop(p);
        if quer_chave {
            self.solicitar_chave(false);
        }
    }

    /// Aviso para todos que assistem ("Quem transmite ajustou: ..."), cifrado.
    pub fn avisar_todos(&self, texto: &str) {
        let mut p = self.pessoas.lock().unwrap();
        for pessoa in p.values_mut() {
            let s = pessoa.canal.selar("h2v", &json!({"kind": "settings", "text": texto}));
            let _ = pessoa.tx.send(Saida::Texto(json!({"type": "signal", "from": "host", "data": s}).to_string()));
        }
    }

    /// Fim da transmissao: avisa quem assiste (o link continua valendo).
    pub fn encerrar(&self) {
        if let Some(d) = self.direto() {
            d.fechar_todos();
        }
        let p = self.pessoas.lock().unwrap();
        for pessoa in p.values() {
            let _ = pessoa.tx.send(Saida::Texto(json!({"type": "host-left"}).to_string()));
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn hub() -> Arc<Hub> {
        Hub::novo(std::env::temp_dir().join(format!("tl-hub-{}", uuid::Uuid::new_v4())))
    }

    #[test]
    fn pin_errado_conta_e_pausa() {
        let h = hub();
        let s = h.sala();
        let errado = if s.pin == "000000" { "111111" } else { "000000" };
        for _ in 0..MAX_TENTATIVAS_PIN - 1 {
            assert_eq!(h.conferir_entrada(&s.id, errado, "1.1.1.1"), Err("pin-invalido"));
        }
        assert_eq!(h.conferir_entrada(&s.id, errado, "1.1.1.1"), Err("bloqueado"));
        assert_eq!(h.conferir_entrada(&s.id, &s.pin, "2.2.2.2"), Err("bloqueado"), "pausa vale para todos");
        h.novo_pin();
        let s2 = h.sala();
        assert_eq!(h.conferir_entrada(&s2.id, &s2.pin, "2.2.2.2"), Ok(()), "Novo PIN libera");
        assert_eq!(h.conferir_entrada("outra-sala", &s2.pin, "3.3.3.3"), Err("sala-inexistente"));
    }

    #[test]
    fn fila_cheia_recebe_so_quadro_chave() {
        let h = hub();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let fila = Arc::new(AtomicUsize::new(0));
        h.entrar("v1", tx, fila.clone(), "ip".into());
        h.quer_retransmissao("v1", true);
        while rx.try_recv().is_ok() {}
        h.enviar_video(b"delta", false, 0, 0, 2, 2);
        assert!(rx.try_recv().is_err(), "antes do primeiro quadro-chave, nada de delta");
        h.enviar_video(b"chave", true, 1, 0, 2, 2);
        assert!(matches!(rx.try_recv(), Ok(Saida::Binario(_))));
        h.enviar_video(b"delta", false, 2, 0, 2, 2);
        assert!(matches!(rx.try_recv(), Ok(Saida::Binario(_))));
        fila.store(FILA_SUAVE + 1, Ordering::Relaxed);
        h.enviar_video(b"delta", false, 3, 0, 2, 2);
        assert!(rx.try_recv().is_err(), "fila grande: descarta delta");
        assert!(h.pessoas.lock().unwrap()["v1"].precisa_chave, "e espera o proximo quadro-chave");
    }
}
