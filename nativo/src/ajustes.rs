//! Configuracoes do programa (aba "Configuracoes"), salvas em
//! nativo-ajustes.json na pasta de dados (como o settings.json da versao web).
//! O token do Cloudflare pessoal fica so neste computador: nunca vai para o
//! registro, para o repositorio ou para quem assiste.

use serde::{Deserialize, Serialize};
use std::path::Path;

/// Como o link externo e aberto.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ModoLink {
    /// Cloudflare (rapido e estavel); sem ele, SSH do Windows (localhost.run).
    #[default]
    Automatico,
    /// Cloudflare rapido (endereco aleatorio *.trycloudflare.com).
    Cloudflare,
    /// Cloudflare PESSOAL: seu dominio fixo (tunel nomeado com token).
    CloudflarePessoal,
    /// SSH do Windows (localhost.run): nao instala nada, mas e mais lento.
    Ssh,
    /// Sem link externo: so quem esta na mesma rede/neste PC.
    SoLocal,
}

/// Seguranca, como na versao web.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Seguranca {
    /// Conexao direta (WebRTC, cifrada por DTLS-SRTP) para ate N pessoas, o
    /// resto pela retransmissao cifrada de ponta a ponta. Melhor qualidade.
    #[default]
    Padrao,
    /// So a retransmissao cifrada de ponta a ponta (AES-256-GCM): nem o
    /// navegador de quem assiste nem o tunel veem a chave da sala.
    Maxima,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Ajustes {
    pub link: ModoLink,
    /// Cloudflare pessoal: endereco (ex.: tela.seudominio.com.br) e token do conector.
    pub cf_endereco: String,
    pub cf_token: String,
    pub seguranca: Seguranca,
    /// Quantas pessoas recebem pela conexao direta (o resto pela retransmissao).
    pub max_direto: u32,
}

impl Default for Ajustes {
    fn default() -> Self {
        Ajustes { link: ModoLink::Automatico, cf_endereco: String::new(), cf_token: String::new(), seguranca: Seguranca::Padrao, max_direto: 3 }
    }
}

impl Ajustes {
    pub fn carregar(pasta: &Path) -> Self {
        let mut a: Ajustes = std::fs::read_to_string(pasta.join("nativo-ajustes.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        a.max_direto = a.max_direto.min(10);
        a.cf_endereco = limpar_endereco(&a.cf_endereco);
        a
    }

    pub fn salvar(&self, pasta: &Path) {
        let _ = std::fs::create_dir_all(pasta);
        if let Ok(t) = serde_json::to_string_pretty(self) {
            let arq = pasta.join("nativo-ajustes.json");
            let _ = std::fs::write(&arq, t);
        }
    }

    /// Mudou algo que exige reabrir o link externo?
    pub fn muda_link(&self, outro: &Ajustes) -> bool {
        self.link != outro.link || (self.link == ModoLink::CloudflarePessoal && (self.cf_endereco != outro.cf_endereco || self.cf_token != outro.cf_token))
    }
}

/// "https://tela.exemplo.com/" -> "tela.exemplo.com" (so o nome).
pub fn limpar_endereco(s: &str) -> String {
    let s = s.trim().trim_start_matches("https://").trim_start_matches("http://");
    s.split('/').next().unwrap_or("").trim().to_ascii_lowercase().chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-')).collect()
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn endereco_limpo() {
        assert_eq!(limpar_endereco(" https://Tela.Exemplo.com.br/sala "), "tela.exemplo.com.br");
        assert_eq!(limpar_endereco("x y;rm"), "xyrm");
    }

    #[test]
    fn padrao_e_salvar() {
        let d = std::env::temp_dir().join(format!("tl-aj-{}", std::process::id()));
        let mut a = Ajustes::default();
        assert_eq!(a.max_direto, 3);
        a.link = ModoLink::CloudflarePessoal;
        a.cf_endereco = "tela.exemplo.com".into();
        a.salvar(&d);
        assert_eq!(Ajustes::carregar(&d), a);
        let _ = std::fs::remove_dir_all(d);
    }
}
