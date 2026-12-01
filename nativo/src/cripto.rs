//! Criptografia de ponta a ponta, identica a `public/crypto.js` (quem assiste
//! continua no navegador e precisa abrir exatamente o que sai daqui).
//!
//! - Chave da sessao K: 32 bytes aleatorios, vai no link depois do `#`.
//! - HKDF-SHA-512(K, sal = "telalink:v1:<sala>", info = "sinalizacao" | "midia")
//!   -> duas chaves AES-256-GCM.
//! - Selo: iv(12) | cifrado + etiqueta(16), com dados adicionais autenticados.
//! - Canal de sinalizacao: JSON {n, p} cifrado, com contador contra replay.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hkdf::Hkdf;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha512;

pub const KEY_BYTES: usize = 32;
pub const IV_BYTES: usize = 12;
const VERSION: u32 = 1;

pub fn b64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn from_b64url(s: &str) -> Result<Vec<u8>, String> {
    if !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return Err("base64url invalido".into());
    }
    URL_SAFE_NO_PAD.decode(s).map_err(|e| e.to_string())
}

pub fn chave_aleatoria() -> [u8; KEY_BYTES] {
    let mut k = [0u8; KEY_BYTES];
    rand::thread_rng().fill_bytes(&mut k);
    k
}

/// Chaves derivadas da chave do link para uma sala.
#[derive(Clone)]
pub struct Chaves {
    pub sinalizacao: [u8; 32],
    pub midia: [u8; 32],
}

pub fn derivar(chave: &[u8; KEY_BYTES], sala: &str) -> Chaves {
    let sal = format!("telalink:v{VERSION}:{sala}");
    let hk = Hkdf::<Sha512>::new(Some(sal.as_bytes()), chave);
    let mut sinalizacao = [0u8; 32];
    let mut midia = [0u8; 32];
    hk.expand(b"sinalizacao", &mut sinalizacao).expect("tamanho valido");
    hk.expand(b"midia", &mut midia).expect("tamanho valido");
    Chaves { sinalizacao, midia }
}

/// iv(12) | cifrado+etiqueta(16).
pub fn selar(chave: &[u8; 32], texto: &[u8], aad: &[u8]) -> Vec<u8> {
    let cifra = Aes256Gcm::new_from_slice(chave).expect("chave de 32 bytes");
    let mut iv = [0u8; IV_BYTES];
    rand::thread_rng().fill_bytes(&mut iv);
    let ct = cifra.encrypt(Nonce::from_slice(&iv), Payload { msg: texto, aad }).expect("AES-GCM nao falha ao cifrar");
    let mut out = Vec::with_capacity(IV_BYTES + ct.len());
    out.extend_from_slice(&iv);
    out.extend_from_slice(&ct);
    out
}

pub fn abrir(chave: &[u8; 32], selado: &[u8], aad: &[u8]) -> Result<Vec<u8>, String> {
    if selado.len() < IV_BYTES + 16 {
        return Err("pacote curto demais".into());
    }
    let cifra = Aes256Gcm::new_from_slice(chave).expect("chave de 32 bytes");
    cifra
        .decrypt(Nonce::from_slice(&selado[..IV_BYTES]), Payload { msg: &selado[IV_BYTES..], aad })
        .map_err(|_| "nao autenticou (chave errada ou adulterado)".to_string())
}

#[derive(Serialize, Deserialize)]
pub struct Envelope {
    pub v: u32,
    pub c: String,
}

#[derive(Serialize, Deserialize)]
struct Corpo<T> {
    n: i64,
    p: T,
}

/// Canal de sinalizacao com uma pessoa: contexto = "<sala>|<idDaPessoa>".
pub struct Canal {
    chave: [u8; 32],
    contexto: String,
    enviados: i64,
    ultimo_recebido: i64,
}

impl Canal {
    pub fn novo(chave: [u8; 32], contexto: String) -> Self {
        Canal { chave, contexto, enviados: 0, ultimo_recebido: -1 }
    }

    pub fn selar(&mut self, direcao: &str, payload: &serde_json::Value) -> Envelope {
        let n = self.enviados;
        self.enviados += 1;
        let corpo = serde_json::to_vec(&Corpo { n, p: payload }).expect("json");
        let aad = format!("{}|{}", self.contexto, direcao);
        Envelope { v: VERSION, c: b64url(&selar(&self.chave, &corpo, aad.as_bytes())) }
    }

    pub fn abrir(&mut self, direcao: &str, env: &Envelope) -> Result<serde_json::Value, String> {
        if env.v != VERSION {
            return Err("envelope invalido".into());
        }
        let aad = format!("{}|{}", self.contexto, direcao);
        let texto = abrir(&self.chave, &from_b64url(&env.c)?, aad.as_bytes())?;
        let corpo: Corpo<serde_json::Value> = serde_json::from_slice(&texto).map_err(|e| e.to_string())?;
        if corpo.n <= self.ultimo_recebido {
            return Err("mensagem repetida (replay)".into());
        }
        self.ultimo_recebido = corpo.n;
        Ok(corpo.p)
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn selar_e_abrir_ida_e_volta() {
        let k = chave_aleatoria();
        let ch = derivar(&k, "sala");
        let s = selar(&ch.midia, b"ola", b"aad");
        assert_eq!(abrir(&ch.midia, &s, b"aad").unwrap(), b"ola");
        assert!(abrir(&ch.midia, &s, b"outro").is_err(), "aad errado nao abre");
        let mut adulterado = s.clone();
        adulterado[20] ^= 1;
        assert!(abrir(&ch.midia, &adulterado, b"aad").is_err());
    }

    #[test]
    fn canal_recusa_replay_e_contexto_trocado() {
        let k = chave_aleatoria();
        let ch = derivar(&k, "sala");
        let mut a = Canal::novo(ch.sinalizacao, "sala|v1".into());
        let mut b = Canal::novo(ch.sinalizacao, "sala|v1".into());
        let mut outro = Canal::novo(ch.sinalizacao, "sala|v2".into());
        let e = a.selar("h2v", &serde_json::json!({"kind": "hello"}));
        assert_eq!(b.abrir("h2v", &e).unwrap()["kind"], "hello");
        assert!(b.abrir("h2v", &e).is_err(), "replay");
        assert!(outro.abrir("h2v", &e).is_err(), "outra pessoa nao abre");
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    /// Vetores gerados pelo `public/crypto.js` e `media-util.js` do navegador:
    /// o Rust tem que chegar nas MESMAS chaves e abrir o que o navegador sela.
    #[test]
    fn compativel_com_o_navegador() {
        let v: serde_json::Value = serde_json::from_str(include_str!("../tests/vetores-js.json")).unwrap();
        let k: [u8; 32] = from_b64url(v["chave"].as_str().unwrap()).unwrap().try_into().unwrap();
        let ch = derivar(&k, v["sala"].as_str().unwrap());
        assert_eq!(hex(&ch.sinalizacao), v["sinalizacao_hex"].as_str().unwrap());
        assert_eq!(hex(&ch.midia), v["midia_hex"].as_str().unwrap());
        let mut canal = Canal::novo(ch.sinalizacao, v["contexto"].as_str().unwrap().into());
        let e0: Envelope = serde_json::from_value(v["envelopes"][0].clone()).unwrap();
        let e1: Envelope = serde_json::from_value(v["envelopes"][1].clone()).unwrap();
        assert_eq!(canal.abrir("v2h", &e0).unwrap()["codecs"][0], "avc1.640034");
        assert_eq!(canal.abrir("v2h", &e1).unwrap()["mode"], "retransmissao");
        use base64::engine::general_purpose::STANDARD;
        let pkt = STANDARD.decode(v["pacote_b64"].as_str().unwrap()).unwrap();
        let (tipo, chave, seq, ts, dur, meta, dados) = crate::pacote::abrir(&ch.midia, &pkt);
        assert_eq!((tipo, chave, seq, ts, dur), (1, true, 42, 1_234_567, 16_666));
        assert!(meta.contains("\"w\":1920"));
        assert_eq!(dados, vec![0, 0, 0, 1, 0x67, 0x42]);
    }

    #[test]
    fn vetor_conhecido_hkdf() {
        // Mesmo calculo do navegador (conferido tambem pelo teste de
        // compatibilidade com o crypto.js no CI).
        let k = [7u8; 32];
        let ch = derivar(&k, "abc");
        assert_ne!(ch.sinalizacao, ch.midia);
        assert_eq!(derivar(&k, "abc").midia, ch.midia);
        assert_ne!(derivar(&k, "abd").midia, ch.midia);
    }
}
