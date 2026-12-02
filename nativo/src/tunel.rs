//! Link externo: abre um tunel de SAIDA e devolve um https publico que aponta
//! para a porta local do TelaLink (nada fica exposto na rede de casa).
//! Modos (aba Configuracoes), como na versao web:
//!   - Automatico: Cloudflare (rapido e estavel); sem ele, SSH do Windows;
//!   - Cloudflare rapido: endereco aleatorio *.trycloudflare.com;
//!   - Cloudflare PESSOAL: seu dominio fixo (tunel nomeado + token);
//!   - SSH (localhost.run): nao instala nada, mas e lento para video;
//!   - So local.
//! O cloudflared usado e sempre o OFICIAL: o que a versao web ja baixou, o
//! instalado no Windows, ou baixado agora do GitHub da Cloudflare - e so
//! aceito com a assinatura digital da Cloudflare, Inc. valida (e o SHA-256
//! publicado, no download). Reinicia sozinho se cair.

use crate::ajustes::ModoLink;
use crate::hub::{Hub, Link};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Provedor {
    Cloudflare,
    CloudflarePessoal,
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
            Provedor::CloudflarePessoal => false,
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

/// Lugares onde um cloudflared oficial costuma estar (na ordem de preferencia).
fn candidatos_cloudflared() -> Vec<PathBuf> {
    let nome = if cfg!(windows) { "cloudflared.exe" } else { "cloudflared" };
    let var = |v: &str| std::env::var_os(v).map(PathBuf::from);
    let mut c = Vec::new();
    if let Some(p) = var("CLOUDFLARED_PATH") {
        c.push(p);
    }
    let d = pasta_do_exe();
    c.push(d.join(nome));
    c.push(d.join(".runtime").join(nome));
    if let Some(l) = var("LOCALAPPDATA") {
        c.push(l.join("TelaLink").join(nome));
    }
    // O que a versao web baixou (pasta telalink\.runtime ao lado desta).
    for anc in d.ancestors().take(5) {
        c.push(anc.join("telalink").join(".runtime").join(nome));
        c.push(anc.join(".runtime").join(nome));
    }
    for dir in std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect::<Vec<_>>()).unwrap_or_default() {
        c.push(dir.join(nome));
    }
    for base in [var("ProgramFiles(x86)"), var("ProgramFiles")].into_iter().flatten() {
        c.push(base.join("cloudflared").join(nome));
    }
    if let Some(l) = var("LOCALAPPDATA") {
        c.push(l.join("Microsoft").join("WinGet").join("Links").join(nome));
    }
    let mut vistos = std::collections::HashSet::new();
    c.into_iter().filter(|p| p.is_file() && vistos.insert(p.to_string_lossy().to_lowercase())).collect()
}

fn powershell() -> Command {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let mut cmd = Command::new(Path::new(&root).join("System32").join("WindowsPowerShell").join("v1.0").join("powershell.exe"));
    // PSModulePath herdado do PowerShell 7 quebra o modulo de assinaturas.
    cmd.env_remove("PSModulePath").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

/// PowerShell com o script codificado (sem montar comando com texto externo:
/// caminhos vao por variavel de ambiente).
fn rodar_ps(script: &str, envs: &[(&str, &str)], limite: Duration) -> Result<String, String> {
    use base64::Engine;
    let utf16: Vec<u8> = script.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    let mut cmd = powershell();
    cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand", &base64::engine::general_purpose::STANDARD.encode(utf16)]);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let mut filho = cmd.spawn().map_err(|e| format!("powershell: {e}"))?;
    let inicio = Instant::now();
    loop {
        match filho.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if inicio.elapsed() > limite => {
                let _ = filho.kill();
                return Err("tempo esgotado".into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(200)),
            Err(e) => return Err(e.to_string()),
        }
    }
    let saida = filho.wait_with_output().map_err(|e| e.to_string())?;
    let out = String::from_utf8_lossy(&saida.stdout).to_string();
    if !saida.status.success() {
        let err = String::from_utf8_lossy(&saida.stderr);
        return Err(err.lines().find(|l| !l.trim().is_empty()).unwrap_or("falhou").chars().take(200).collect());
    }
    Ok(out)
}

/// Assinatura digital valida da Cloudflare, Inc.? (Windows: Authenticode.)
fn assinado_pela_cloudflare(p: &Path) -> bool {
    if !cfg!(windows) {
        return true;
    }
    let script = "$ErrorActionPreference='Stop'; Import-Module Microsoft.PowerShell.Security; $s=Get-AuthenticodeSignature -LiteralPath $env:TL_FILE; [Console]::Out.Write(\"TL|$($s.Status)|$($s.SignerCertificate.Subject)\")";
    match rodar_ps(script, &[("TL_FILE", &p.to_string_lossy())], Duration::from_secs(30)) {
        Ok(o) => {
            let partes: Vec<&str> = o.trim().splitn(3, '|').collect();
            let ok = partes.len() == 3
                && partes[0] == "TL"
                && partes[1] == "Valid"
                && (partes[2].contains("O=\"Cloudflare, Inc.") || partes[2].contains("O=Cloudflare, Inc."));
            if !ok {
                crate::log!("[AVISO] cloudflared recusado (assinatura): {} -> {}", p.display(), o.trim());
            }
            ok
        }
        Err(e) => {
            crate::log!("[AVISO] nao foi possivel conferir a assinatura de {}: {e}", p.display());
            false
        }
    }
}

/// Baixa o cloudflared oficial (GitHub da Cloudflare): so aceita com o SHA-256
/// publicado E a assinatura da Cloudflare, Inc. Igual ao baixar-cloudflared.js da versao web.
fn baixar_cloudflared(destino: &Path) -> Result<String, String> {
    let script = r#"$ErrorActionPreference='Stop'; $ProgressPreference='SilentlyContinue'
try { [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12 } catch {}
$rel = Invoke-RestMethod -Uri 'https://api.github.com/repos/cloudflare/cloudflared/releases/latest' -Headers @{ 'User-Agent'='TelaLink'; 'Accept'='application/vnd.github+json' } -TimeoutSec 30
$a = $rel.assets | Where-Object { $_.name -eq 'cloudflared-windows-amd64.exe' } | Select-Object -First 1
if (-not $a) { throw 'arquivo cloudflared-windows-amd64.exe nao encontrado na versao' }
if ($a.browser_download_url -notmatch '^https://github\.com/cloudflare/cloudflared/releases/download/') { throw 'endereco de download inesperado' }
$sha = $null
if ($a.digest -match '^sha256:([0-9a-fA-F]{64})$') { $sha = $Matches[1].ToLower() } elseif ($rel.body -match 'cloudflared-windows-amd64\.exe\s*:\s*([0-9a-fA-F]{64})') { $sha = $Matches[1].ToLower() }
if (-not $sha) { throw 'a versao nao publica o SHA-256: download recusado' }
New-Item -ItemType Directory -Force -Path (Split-Path -Parent $env:TL_DEST) | Out-Null
$tmp = $env:TL_DEST + '.baixando'
Invoke-WebRequest -Uri $a.browser_download_url -OutFile $tmp -UseBasicParsing -TimeoutSec 300
$got = (Get-FileHash -LiteralPath $tmp -Algorithm SHA256).Hash.ToLower()
if ($got -ne $sha) { Remove-Item -LiteralPath $tmp -Force; throw "SHA-256 nao confere: download recusado" }
$s = Get-AuthenticodeSignature -LiteralPath $tmp
if ($s.Status -ne 'Valid' -or $s.SignerCertificate.Subject -notmatch 'O="?Cloudflare, Inc') { Remove-Item -LiteralPath $tmp -Force; throw 'assinatura digital da Cloudflare invalida: download recusado' }
Move-Item -LiteralPath $tmp -Destination $env:TL_DEST -Force
[Console]::Out.Write('OK|' + $rel.tag_name)"#;
    let o = rodar_ps(script, &[("TL_DEST", &destino.to_string_lossy())], Duration::from_secs(400))?;
    Ok(o.trim().trim_start_matches("OK|").to_string())
}

/// cloudflared oficial pronto para usar (confere a assinatura uma vez por
/// arquivo; baixa uma vez por abertura se nao houver nenhum).
pub fn achar_cloudflared(hub: &Hub) -> Option<PathBuf> {
    static VERIFICADO: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();
    static TENTOU_BAIXAR: AtomicBool = AtomicBool::new(false);
    let v = VERIFICADO.get_or_init(|| Mutex::new(None));
    if let Some(p) = v.lock().unwrap().clone().filter(|p| p.is_file()) {
        return Some(p);
    }
    for p in candidatos_cloudflared() {
        if assinado_pela_cloudflare(&p) {
            crate::log!("cloudflared oficial: {}", p.display());
            *v.lock().unwrap() = Some(p.clone());
            return Some(p);
        }
    }
    if !cfg!(windows) || TENTOU_BAIXAR.swap(true, Ordering::Relaxed) {
        return None;
    }
    let destino = PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into())).join("TelaLink").join("cloudflared.exe");
    definir(hub, "preparando", None, "Cloudflare", "baixando o cloudflared oficial da Cloudflare...");
    hub.evento("Baixando o cloudflared oficial (link Cloudflare, mais rapido que o SSH)...");
    match baixar_cloudflared(&destino) {
        Ok(versao) => {
            hub.evento(format!("cloudflared {versao} baixado e conferido (SHA-256 + assinatura da Cloudflare)."));
            *v.lock().unwrap() = Some(destino.clone());
            Some(destino)
        }
        Err(e) => {
            hub.evento(format!("Nao deu para baixar o cloudflared: {e}"));
            None
        }
    }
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

fn argumentos(p: Provedor, porta: u16, pasta: &Path, http2: bool) -> Vec<String> {
    // Configuracao vazia: o tunel do TelaLink nao e afetado por uma configuracao pessoal.
    let cfg = pasta.join("cloudflared-telalink.yml");
    if matches!(p, Provedor::Cloudflare | Provedor::CloudflarePessoal) && !cfg.exists() {
        let _ = std::fs::write(&cfg, "# TelaLink: configuracao vazia\n{}\n");
    }
    let mut base: Vec<String> = vec!["tunnel".into(), "--no-autoupdate".into(), "--config".into(), cfg.display().to_string()];
    if http2 {
        // Rede que bloqueia QUIC (UDP): a Cloudflare aceita tambem HTTP/2 (TCP).
        base.extend(["--protocol".into(), "http2".into()]);
    }
    match p {
        Provedor::Cloudflare => {
            base.extend(["--url".into(), format!("http://127.0.0.1:{porta}")]);
            base
        }
        // O token vai pela variavel TUNNEL_TOKEN (nao aparece na lista de processos).
        Provedor::CloudflarePessoal => {
            base.push("run".into());
            base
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

/// Linha do cloudflared que diz que o tunel nomeado (pessoal) conectou.
fn pessoal_pronto(linha: &str) -> bool {
    let l = linha.to_ascii_lowercase();
    l.contains("registered tunnel connection") || (l.contains("connection") && l.contains("registered"))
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
                let aj = hub.ajustes.lock().unwrap().clone();
                if aj.link == ModoLink::SoLocal {
                    definir(&hub, "pronto", Some(format!("http://127.0.0.1:{porta}")), "so neste computador", "");
                    return;
                }
                let cf = match aj.link {
                    ModoLink::Automatico | ModoLink::Cloudflare | ModoLink::CloudflarePessoal => achar_cloudflared(&hub),
                    _ => None,
                };
                let (prov, bin) = match (aj.link, cf, achar_ssh()) {
                    (ModoLink::CloudflarePessoal, Some(c), _) => {
                        if aj.cf_endereco.is_empty() || aj.cf_token.trim().is_empty() {
                            definir(&hub, "erro", None, "Cloudflare pessoal", "falta o endereco ou o token (Configuracoes > Link)");
                            return;
                        }
                        (Provedor::CloudflarePessoal, c)
                    }
                    (ModoLink::CloudflarePessoal, None, _) | (ModoLink::Cloudflare, None, _) => {
                        definir(&hub, "erro", None, "Cloudflare", "cloudflared oficial nao encontrado nem baixado (veja o registro)");
                        return;
                    }
                    (ModoLink::Automatico | ModoLink::Cloudflare, Some(c), _) => (Provedor::Cloudflare, c),
                    (_, _, Some(s)) => (Provedor::Ssh, s),
                    (_, _, None) => {
                        definir(&hub, "erro", None, "", "nenhum metodo de link externo (SSH do Windows ausente)");
                        return;
                    }
                };
                let nome = match prov {
                    Provedor::Cloudflare => "Cloudflare",
                    Provedor::CloudflarePessoal => "Cloudflare pessoal",
                    Provedor::Ssh => "SSH (localhost.run)",
                };
                definir(&hub, "preparando", None, nome, "");
                // A partir da 2a tentativa sem link, o cloudflared tenta por HTTP/2.
                let http2 = prov != Provedor::Ssh && tentativas % 2 == 1;
                let mut cmd = Command::new(&bin);
                cmd.args(argumentos(prov, porta, &hub.pasta, http2)).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
                if prov == Provedor::CloudflarePessoal {
                    cmd.env("TUNNEL_TOKEN", aj.cf_token.trim());
                }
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
                let inicio = Instant::now();
                for s in saidas.into_iter().flatten() {
                    let h = hub.clone();
                    let nome = nome.to_string();
                    let ultimo = ultimo_url.clone();
                    let endereco = aj.cf_endereco.clone();
                    std::thread::spawn(move || {
                        for linha in BufReader::new(s).lines().map_while(Result::ok) {
                            let url = match prov {
                                Provedor::CloudflarePessoal => pessoal_pronto(&linha).then(|| format!("https://{endereco}")),
                                p => extrair_url(&linha, p),
                            };
                            if let Some(url) = url {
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
                // Espera o tunel terminar (ou nao ficar pronto em 30 s).
                loop {
                    std::thread::sleep(Duration::from_millis(500));
                    if p2.load(Ordering::Relaxed) {
                        return;
                    }
                    let pronto = hub.link.lock().unwrap().estado == "pronto";
                    let mut g = f2.lock().unwrap();
                    if !pronto && inicio.elapsed() > Duration::from_secs(30) {
                        crate::log!("tunel {nome}: sem link em 30 s, tentando de novo");
                        if let Some(c) = g.as_mut() {
                            let _ = c.kill();
                        }
                    }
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
                std::thread::sleep(Duration::from_secs((2 * tentativas.min(10)) as u64));
            }
        })
        .expect("thread do tunel");
    Tunel { parar, filho }
}

/// O link atual (para trocar ao mudar as Configuracoes).
static ATUAL: Mutex<Option<Tunel>> = Mutex::new(None);

/// Liga (ou religa) o link externo conforme as Configuracoes.
pub fn religar(hub: &Arc<Hub>, porta: u16) {
    let mut a = ATUAL.lock().unwrap();
    if let Some(t) = a.take() {
        t.parar();
    }
    *a = Some(iniciar(hub.clone(), porta));
}

pub fn desligar() {
    if let Some(t) = ATUAL.lock().unwrap().take() {
        t.parar();
    }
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
