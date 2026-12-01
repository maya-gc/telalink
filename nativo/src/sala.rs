//! Sala (link + PIN), guardada no PC de quem transmite para o link nao mudar a
//! cada vez que o programa abre (mesma ideia da versao web 2.8).
//! Arquivo: <pasta de dados>/nativo-sala.json (so o usuario le).

use crate::cripto;
use rand::Rng;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Serialize, Deserialize)]
pub struct Sala {
    pub id: String,
    pub pin: String,
    /// Chave do link em base64url (vai depois do `#`; nunca passa pelo servidor).
    pub chave: String,
}

pub fn pasta_dados() -> PathBuf {
    if let Ok(p) = std::env::var("TELALINK_DATA_DIR") {
        return PathBuf::from(p);
    }
    if cfg!(windows) {
        if let Ok(a) = std::env::var("APPDATA") {
            return Path::new(&a).join("TelaLink");
        }
    }
    let base = std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| Path::new(&std::env::var("HOME").unwrap_or_else(|_| ".".into())).join(".config"));
    base.join("telalink")
}

pub fn novo_pin() -> String {
    format!("{:06}", rand::thread_rng().gen_range(0..1_000_000))
}

impl Sala {
    pub fn nova() -> Self {
        Sala { id: uuid::Uuid::new_v4().to_string(), pin: novo_pin(), chave: cripto::b64url(&cripto::chave_aleatoria()) }
    }

    pub fn chave_bytes(&self) -> [u8; 32] {
        let v = cripto::from_b64url(&self.chave).unwrap_or_default();
        let mut k = [0u8; 32];
        if v.len() == 32 {
            k.copy_from_slice(&v);
        }
        k
    }

    fn valida(&self) -> bool {
        uuid::Uuid::parse_str(&self.id).is_ok()
            && self.pin.len() == 6
            && self.pin.bytes().all(|b| b.is_ascii_digit())
            && cripto::from_b64url(&self.chave).map(|k| k.len() == 32).unwrap_or(false)
    }

    pub fn carregar_ou_criar(pasta: &Path) -> Self {
        let arq = pasta.join("nativo-sala.json");
        if let Ok(txt) = std::fs::read_to_string(&arq) {
            if let Ok(s) = serde_json::from_str::<Sala>(&txt) {
                if s.valida() {
                    return s;
                }
            }
        }
        let s = Sala::nova();
        s.salvar(pasta);
        s
    }

    pub fn salvar(&self, pasta: &Path) {
        let _ = std::fs::create_dir_all(pasta);
        let arq = pasta.join("nativo-sala.json");
        let tmp = pasta.join("nativo-sala.json.tmp");
        if std::fs::write(&tmp, serde_json::to_vec_pretty(self).unwrap_or_default()).is_ok() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
            }
            let _ = std::fs::rename(&tmp, &arq);
        }
    }

    pub fn link(&self, base: &str) -> String {
        format!("{}/view?room={}#k={}", base.trim_end_matches('/'), self.id, self.chave)
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn sala_nova_e_valida_e_persistente() {
        let dir = std::env::temp_dir().join(format!("tl-sala-{}", uuid::Uuid::new_v4()));
        let a = Sala::carregar_ou_criar(&dir);
        assert!(a.valida());
        let b = Sala::carregar_ou_criar(&dir);
        assert_eq!((a.id.clone(), a.pin.clone(), a.chave.clone()), (b.id, b.pin, b.chave), "mesmo link ao reabrir");
        assert!(a.link("https://x.lhr.life/").starts_with("https://x.lhr.life/view?room="));
        assert!(a.link("https://x").contains("#k="));
        let _ = std::fs::remove_dir_all(dir);
    }
}
