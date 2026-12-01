//! Pacote da retransmissao, identico a `packPacket` de `public/media-util.js`:
//!
//! ```text
//! byte 0  tipo (1 = video, 2 = audio)      } em claro (o servidor precisa
//! byte 1  flags (bit 0 = quadro-chave)     }  para a fila), autenticados (AAD)
//! resto   AES-256-GCM( seq u32 | timestamp i64 us | duracao u32 | metaLen u16 |
//!                      meta JSON | dados ), tudo big-endian
//! ```

use crate::cripto;

pub const VIDEO: u8 = 1;
pub const AUDIO: u8 = 2;
pub const FLAG_CHAVE: u8 = 1;

pub fn conteudo(seq: u32, timestamp_us: i64, duracao_us: u32, meta: Option<&str>, dados: &[u8]) -> Vec<u8> {
    let meta = meta.unwrap_or("").as_bytes();
    let meta_len = meta.len().min(0xffff);
    let mut out = Vec::with_capacity(18 + meta_len + dados.len());
    out.extend_from_slice(&seq.to_be_bytes());
    out.extend_from_slice(&timestamp_us.to_be_bytes());
    out.extend_from_slice(&duracao_us.to_be_bytes());
    out.extend_from_slice(&(meta_len as u16).to_be_bytes());
    out.extend_from_slice(&meta[..meta_len]);
    out.extend_from_slice(dados);
    out
}

#[allow(clippy::too_many_arguments)]
pub fn montar(chave: &[u8; 32], tipo: u8, chave_quadro: bool, seq: u32, timestamp_us: i64, duracao_us: u32, meta: Option<&str>, dados: &[u8]) -> Vec<u8> {
    let cabecalho = [tipo, if chave_quadro { FLAG_CHAVE } else { 0 }];
    let selado = cripto::selar(chave, &conteudo(seq, timestamp_us, duracao_us, meta, dados), &cabecalho);
    let mut out = Vec::with_capacity(2 + selado.len());
    out.extend_from_slice(&cabecalho);
    out.extend_from_slice(&selado);
    out
}

/// Para os testes: abre um pacote montado aqui.
#[cfg(test)]
pub fn abrir(chave: &[u8; 32], pacote: &[u8]) -> (u8, bool, u32, i64, u32, String, Vec<u8>) {
    let plano = cripto::abrir(chave, &pacote[2..], &pacote[..2]).unwrap();
    let seq = u32::from_be_bytes(plano[0..4].try_into().unwrap());
    let ts = i64::from_be_bytes(plano[4..12].try_into().unwrap());
    let dur = u32::from_be_bytes(plano[12..16].try_into().unwrap());
    let ml = u16::from_be_bytes(plano[16..18].try_into().unwrap()) as usize;
    let meta = String::from_utf8(plano[18..18 + ml].to_vec()).unwrap();
    (pacote[0], pacote[1] & 1 == 1, seq, ts, dur, meta, plano[18 + ml..].to_vec())
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn ida_e_volta() {
        let k = [3u8; 32];
        let p = montar(&k, VIDEO, true, 9, 1_234_567, 16_666, Some(r#"{"codec":"avc1.640034","w":1920,"h":1080}"#), b"\x00\x00\x00\x01\x67");
        let (tipo, chave, seq, ts, dur, meta, dados) = abrir(&k, &p);
        assert_eq!((tipo, chave, seq, ts, dur), (VIDEO, true, 9, 1_234_567, 16_666));
        assert!(meta.contains("avc1"));
        assert_eq!(dados, b"\x00\x00\x00\x01\x67");
        let mut adulterado = p.clone();
        adulterado[1] = 0; // tirar a marca de quadro-chave invalida a autenticacao
        assert!(crate::cripto::abrir(&k, &adulterado[2..], &adulterado[..2]).is_err());
    }
}
