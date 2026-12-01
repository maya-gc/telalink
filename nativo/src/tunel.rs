//! Link externo: abre um tunel de SAIDA e devolve um https publico que aponta
//! para a porta local do TelaLink (nada fica exposto na rede de casa).
//!   1. cloudflared, se estiver ao lado do executavel (.runtime\cloudflared.exe
//!      ou cloudflared.exe) - o mesmo que a versao web baixa;
//!   2. senao, o SSH que ja vem no Windows 10/11 (localhost.run).
//! Reinicia sozinho se cair.

use crate::hub::{Hub, Link};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Provedor {
    Cloudflare,
    Ssh,
}

/// Acha o primeiro https://... de um provedor conhecido numa linha de saida.
pub fn extrair_url(linha: &str, p: Provedor) -> Option<String> {
    let mut resto = linha;
    while let Some(i) = resto.find("https://") {
        let cand: String = resto[i..].chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '/' | '.' | '-')).collect();
        let host = cand.trim_start_matches("https://").split('/').next().unwrap_or("").to_ascii_lowercase();
        let ok = match p {
            Provedor::Cloudflare => host.ends_with(".trycloudflare.com"),
            Provedor::Ssh => host.ends_with(".lhr.life") || host.ends_with(".localhost.run"),
        };
        let sub = host.split('.').next().unwrap_or("");
        if ok && !sub.is_empty() && sub != "api" && sub != "admin" && sub != "www" {
            return Some(format!("https://{host}"));
        }
        resto = &resto[i + 8..];
    }
    None
}

fn pasta_do_exe() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_else(|| PathBuf::from("."))
}

pub fn achar_cloudflared() -> Option<PathBuf> {
    let nome = if cfg!(windows) { "cloudflared.exe" } else { "cloudflared" };
    let d = pasta_do_exe();
    [d.join(".runtime").join(nome), d.join(nome)].into_iter().find(|p| p.is_file())
}

pub fn achar_ssh() -> Option<PathBuf> {
    if cfg!(windows) {
        let sys = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let p = Path::new(&sys).join("System32").join("OpenSSH").join("ssh.exe");
        if p.is_file() {
            return Some(p);
        }
    }
    for dir in std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect::<Vec<_>>()).unwrap_or_default() {
        let p = dir.join(if cfg!(windows) { "ssh.exe" } else { "ssh" });
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn argumentos(p: Provedor, porta: u16, pasta: &Path) -> Vec<String> {
    match p {
        Provedor::Cloudflare => {
            // Configuracao vazia: o tunel rapido nao e afetado por uma configuracao pessoal.
            let cfg = pasta.join("cloudflared-telalink.yml");
            if !cfg.exists() {
                let _ = std::fs::write(&cfg, "# TelaLink: configuracao vazia\n{}\n");
            }
            vec!["tunnel".into(), "--no-autoupdate".into(), "--config".into(), cfg.display().to_string(), "--url".into(), format!("http://127.0.0.1:{porta}")]
        }
        Provedor::Ssh => vec![
            "-T".into(),
            "-F".into(),
            "none".into(),
            // Nao oferece as chaves SSH pessoais ao servidor do tunel (privacidade).
            "-o".into(),
            "PubkeyAuthentication=no".into(),
            "-o".into(),
            "IdentitiesOnly=yes".into(),
            "-o".into(),
            "IdentityAgent=none".into(),
            "-o".into(),
            "PasswordAuthentication=no".into(),
            "-o".into(),
            "StrictHostKeyChecking=accept-new".into(),
            "-o".into(),
            format!("UserKnownHostsFile={}", pasta.join("known_hosts").display()),
            "-o".into(),
            "ServerAliveInterval=20".into(),
            "-o".into(),
            "ServerAliveCountMax=3".into(),
            "-o".into(),
            "ExitOnForwardFailure=yes".into(),
            "-R".into(),
            format!("80:127.0.0.1:{porta}"),
            "nokey@localhost.run".into(),
        ],
    }
}

pub struct Tunel {
    parar: Arc<AtomicBool>,
    filho: Arc<Mutex<Option<Child>>>,
}

impl Tunel {
    pub fn parar(&self) {
        self.parar.store(true, Ordering::Relaxed);
        if let Some(mut c) = self.filho.lock().unwrap().take() {
            let _ = c.kill();
        }
    }
}

fn definir(hub: &Hub, estado: &str, base: Option<String>, provedor: &str, erro: &str) {
    *hub.link.lock().unwrap() = Link { estado: estado.into(), base, provedor: provedor.into(), erro: erro.into() };
}

pub fn iniciar(hub: Arc<Hub>, porta: u16) -> Tunel {
    let parar = Arc::new(AtomicBool::new(false));
    let filho: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
    let (p2, f2) = (parar.clone(), filho.clone());
    std::thread::Builder::new()
        .name("tunel".into())
        .spawn(move || {
            let mut tentativas = 0u32;
            let ultimo_url: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
            while !p2.load(Ordering::Relaxed) {
                let (prov, bin) = match (achar_cloudflared(), achar_ssh()) {
                    (Some(c), _) => (Provedor::Cloudflare, c),
                    (None, Some(s)) => (Provedor::Ssh, s),
                    (None, None) => {
                        definir(&hub, "erro", None, "", "nenhum metodo de link externo (SSH do Windows ausente)");
                        return;
                    }
                };
                let nome = if prov == Provedor::Cloudflare { "Cloudflare" } else { "SSH (localhost.run)" };
                definir(&hub, "preparando", None, nome, "");
                let mut cmd = Command::new(&bin);
                cmd.args(argumentos(prov, porta, &hub.pasta)).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: sem janela preta extra
                }
                let mut child = match cmd.spawn() {
                    Ok(c) => c,
                    Err(e) => {
                        definir(&hub, "erro", None, nome, &format!("nao abriu {}: {e}", bin.display()));
                        return;
                    }
                };
                let saidas = [
                    child.stdout.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
                    child.stderr.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
                ];
                *f2.lock().unwrap() = Some(child);
                for s in saidas.into_iter().flatten() {
                    let h = hub.clone();
                    let nome = nome.to_string();
                    let ultimo = ultimo_url.clone();
                    std::thread::spawn(move || {
                        for linha in BufReader::new(s).lines().map_while(Result::ok) {
                            if let Some(url) = extrair_url(&linha, prov) {
                                let anterior = ultimo.lock().unwrap().replace(url.clone());
                                if anterior.as_deref() == Some(url.as_str()) && h.link.lock().unwrap().estado == "pronto" {
                                    continue;
                                }
                                let mudou = anterior.is_some_and(|b| b != url);
                                definir(&h, "pronto", Some(url.clone()), &nome, "");
                                h.evento(format!("Link externo pronto via {nome}."));
                                if mudou {
                                    h.evento("ATENCAO: o endereco do link mudou. Envie o convite de novo.");
                                }
                            }
                        }
                    });
                }
                // Espera o tunel terminar.
                loop {
                    std::thread::sleep(Duration::from_millis(500));
                    if p2.load(Ordering::Relaxed) {
                        return;
                    }
                    let mut g = f2.lock().unwrap();
                    match g.as_mut().map(|c| c.try_wait()) {
                        Some(Ok(Some(st))) => {
                            crate::log!("tunel {nome} terminou ({st})");
                            *g = None;
                            break;
                        }
                        Some(Ok(None)) => {}
                        _ => break,
                    }
                }
                tentativas += 1;
                definir(&hub, "preparando", None, nome, "reconectando o link externo...");
                std::thread::sleep(Duration::from_secs((3 * tentativas.min(10)) as u64));
            }
        })
        .expect("thread do tunel");
    Tunel { parar, filho }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn urls() {
        assert_eq!(extrair_url("INF |  https://abc-def.trycloudflare.com  |", Provedor::Cloudflare).as_deref(), Some("https://abc-def.trycloudflare.com"));
        assert_eq!(
            extrair_url("abc123.lhr.life tunneled with tls termination, https://abc123.lhr.life", Provedor::Ssh).as_deref(),
            Some("https://abc123.lhr.life")
        );
        assert_eq!(extrair_url("see https://admin.localhost.run/ for docs", Provedor::Ssh), None);
        assert_eq!(extrair_url("https://www.cloudflare.com/terms", Provedor::Cloudflare), None);
        assert_eq!(extrair_url("https://evil.com/x.trycloudflare.com", Provedor::Cloudflare), None);
    }
}
