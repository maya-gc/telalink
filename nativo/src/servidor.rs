//! Servidor embutido: entrega a pagina de quem assiste (dentro do executavel) e
//! fala o mesmo protocolo WebSocket da versao web, para o `viewer.js` de sempre.
//! Escuta so em 127.0.0.1: de fora, so chega quem vem pelo tunel.

use crate::cripto::Envelope;
use crate::hub::{Hub, Saida};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use futures_util::{SinkExt, StreamExt};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

macro_rules! arquivo {
    ($rota:expr, $tipo:expr, $nome:expr) => {
        ($rota, $tipo, include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../public/", $nome)) as &[u8])
    };
}

/// Pagina de quem assiste, embutida (mesmos arquivos da versao web).
static ARQUIVOS: &[(&str, &str, &[u8])] = &[
    arquivo!("/viewer.html", "text/html; charset=utf-8", "viewer.html"),
    arquivo!("/viewer.js", "text/javascript; charset=utf-8", "viewer.js"),
    arquivo!("/common.js", "text/javascript; charset=utf-8", "common.js"),
    arquivo!("/crypto.js", "text/javascript; charset=utf-8", "crypto.js"),
    arquivo!("/relay.js", "text/javascript; charset=utf-8", "relay.js"),
    arquivo!("/media-util.js", "text/javascript; charset=utf-8", "media-util.js"),
    arquivo!("/style.css", "text/css; charset=utf-8", "style.css"),
    arquivo!("/favicon.svg", "image/svg+xml", "favicon.svg"),
];

const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; \
media-src 'self' blob:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";

fn com_cabecalhos(mut r: Response) -> Response {
    let h = r.headers_mut();
    for (k, v) in [
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("x-frame-options", "DENY"),
        ("cache-control", "no-store"),
        ("content-security-policy", CSP),
        ("cross-origin-opener-policy", "same-origin"),
        ("cross-origin-resource-policy", "same-origin"),
        ("permissions-policy", "camera=(), microphone=(), geolocation=(), usb=(), payment=(), fullscreen=(self), picture-in-picture=(self)"),
    ] {
        h.insert(k, HeaderValue::from_static(v));
    }
    r
}

pub async fn rodar(hub: Arc<Hub>, porta: u16, pronto: std::sync::mpsc::Sender<Result<u16, String>>) {
    let app = Router::new()
        .route("/", get(raiz))
        .route("/health", get(|| async { com_cabecalhos(([(header::CONTENT_TYPE, "application/json")], "{\"ok\":true}").into_response()) }))
        .fallback(estatico)
        .with_state(hub);
    let ouvinte = match tokio::net::TcpListener::bind(("127.0.0.1", porta)).await {
        Ok(l) => l,
        Err(e) => {
            let _ = pronto.send(Err(format!("porta {porta} indisponivel: {e}")));
            return;
        }
    };
    let porta_real = ouvinte.local_addr().map(|a| a.port()).unwrap_or(porta);
    let _ = pronto.send(Ok(porta_real));
    if let Err(e) = axum::serve(ouvinte, app.into_make_service_with_connect_info::<SocketAddr>()).await {
        crate::log!("[ERRO] servidor parou: {e}");
    }
}

async fn estatico(uri: Uri) -> Response {
    let caminho = match uri.path() {
        "/view" | "/viewer" => "/viewer.html",
        p => p,
    };
    match ARQUIVOS.iter().find(|(r, _, _)| *r == caminho) {
        Some((_, tipo, dados)) => com_cabecalhos(([(header::CONTENT_TYPE, *tipo)], *dados).into_response()),
        None => com_cabecalhos((StatusCode::NOT_FOUND, "Nao encontrado").into_response()),
    }
}

/// IP de quem conecta: pelo tunel (que conecta de 127.0.0.1), vem nos cabecalhos.
fn ip_de(addr: &SocketAddr, h: &HeaderMap) -> String {
    if addr.ip().is_loopback() {
        if let Some(v) = h.get("cf-connecting-ip").and_then(|v| v.to_str().ok()) {
            return v.trim().to_string();
        }
        if let Some(v) = h.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
            if let Some(ultimo) = v.split(',').map(str::trim).filter(|s| !s.is_empty()).last() {
                return ultimo.to_string();
            }
        }
    }
    addr.ip().to_string()
}

/// Origem igual ao endereco pedido (impede outro site de abrir o WebSocket).
fn origem_ok(h: &HeaderMap) -> bool {
    let Some(origem) = h.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else { return true };
    let host = h.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    let sem_esquema = origem.split("://").nth(1).unwrap_or("").trim_end_matches('/').to_ascii_lowercase();
    !host.is_empty() && sem_esquema == host
}

async fn raiz(State(hub): State<Arc<Hub>>, ConnectInfo(addr): ConnectInfo<SocketAddr>, h: HeaderMap, ws: Option<WebSocketUpgrade>) -> Response {
    let Some(ws) = ws else {
        let txt = "TelaLink: abra o link completo que voce recebeu (com /view?room=...).";
        return com_cabecalhos(([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], txt).into_response());
    };
    if !origem_ok(&h) {
        return (StatusCode::FORBIDDEN, "Origem nao permitida").into_response();
    }
    let ip = ip_de(&addr, &h);
    ws.max_message_size(64 * 1024).on_upgrade(move |s| conexao(s, hub, ip))
}

async fn conexao(socket: WebSocket, hub: Arc<Hub>, ip: String) {
    let (mut envio, mut recebe) = socket.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<Saida>();
    let fila = Arc::new(AtomicUsize::new(0));
    let fila_e = fila.clone();
    let escritor = tokio::spawn(async move {
        let mut ping = tokio::time::interval(Duration::from_secs(25));
        loop {
            tokio::select! {
                m = rx.recv() => match m {
                    Some(Saida::Texto(t)) => if envio.send(Message::Text(t)).await.is_err() { break },
                    Some(Saida::Binario(b)) => {
                        let n = b.len();
                        let r = envio.send(Message::Binary(b.to_vec())).await;
                        fila_e.fetch_sub(n, Ordering::Relaxed);
                        if r.is_err() { break }
                    }
                    Some(Saida::Fechar) | None => { let _ = envio.send(Message::Close(None)).await; break }
                },
                _ = ping.tick() => if envio.send(Message::Ping(Vec::new())).await.is_err() { break },
            }
        }
    });

    let mut id: Option<String> = None;
    let limite = tokio::time::sleep(Duration::from_secs(60)); // quem nao entra numa sala e desconectado
    tokio::pin!(limite);
    let (mut fichas, mut ultimo) = (300.0f64, Instant::now()); // ate 30 mensagens/s (rajada de 300)
    loop {
        tokio::select! {
            _ = &mut limite, if id.is_none() => break,
            m = recebe.next() => {
                let Some(Ok(m)) = m else { break };
                match m {
                    Message::Text(t) => {
                        fichas = (fichas + ultimo.elapsed().as_secs_f64() * 30.0).min(300.0);
                        ultimo = Instant::now();
                        if fichas < 1.0 { continue }
                        fichas -= 1.0;
                        tratar(&hub, &mut id, &t, &tx, &fila, &ip);
                    }
                    Message::Binary(_) => break, // quem assiste nunca envia midia
                    Message::Close(_) => break,
                    _ => {}
                }
            }
        }
    }
    if let Some(i) = &id {
        hub.sair(i);
    }
    let _ = tx.send(Saida::Fechar);
    let _ = escritor.await;
}

fn tratar(hub: &Hub, id: &mut Option<String>, texto: &str, tx: &mpsc::UnboundedSender<Saida>, fila: &Arc<AtomicUsize>, ip: &str) {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(texto) else { return };
    match (v["type"].as_str(), id.as_deref()) {
        (Some("viewer-join"), None) => {
            let sala = v["roomId"].as_str().unwrap_or("");
            let pin = v["pin"].as_str().unwrap_or("");
            match hub.conferir_entrada(sala, pin, ip) {
                Ok(()) => {
                    let novo = uuid::Uuid::new_v4().to_string();
                    hub.entrar(&novo, tx.clone(), fila.clone(), ip.to_string());
                    *id = Some(novo);
                }
                Err(motivo) => {
                    let _ = tx.send(Saida::Texto(serde_json::json!({"type": "error", "reason": motivo}).to_string()));
                }
            }
        }
        (Some("signal"), Some(i)) => {
            if let Ok(env) = serde_json::from_value::<Envelope>(v["data"].clone()) {
                hub.sinal(i, &env);
            }
        }
        (Some("relay-subscribe"), Some(i)) => hub.quer_retransmissao(i, true),
        (Some("relay-unsubscribe"), Some(i)) => hub.quer_retransmissao(i, false),
        (Some("relay-need-key"), Some(i)) => hub.precisa_chave(i),
        (Some("relay-report"), Some(i)) => {
            if let Some(qd) = v["qd"].as_f64().filter(|x| x.is_finite() && *x >= 0.0) {
                hub.atraso(i, qd as u32);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn origem() {
        let mut h = HeaderMap::new();
        h.insert(header::HOST, "abc.lhr.life".parse().unwrap());
        assert!(origem_ok(&h), "sem Origin (apps) passa");
        h.insert(header::ORIGIN, "https://abc.lhr.life".parse().unwrap());
        assert!(origem_ok(&h));
        h.insert(header::ORIGIN, "https://site-do-atacante.com".parse().unwrap());
        assert!(!origem_ok(&h));
    }

    #[test]
    fn ip_pelo_tunel() {
        let local: SocketAddr = "127.0.0.1:5000".parse().unwrap();
        let mut h = HeaderMap::new();
        h.insert("x-forwarded-for", "9.9.9.9, 8.8.8.8".parse().unwrap());
        assert_eq!(ip_de(&local, &h), "8.8.8.8");
        let fora: SocketAddr = "10.0.0.5:5000".parse().unwrap();
        assert_eq!(ip_de(&fora, &h), "10.0.0.5", "cabecalho so vale vindo do tunel local");
    }

    #[test]
    fn pagina_embutida_tem_tudo_que_o_viewer_importa() {
        let js = String::from_utf8_lossy(ARQUIVOS.iter().find(|a| a.0 == "/viewer.js").unwrap().2).to_string();
        for imp in ["./common.js", "./crypto.js", "./relay.js", "./media-util.js"] {
            assert!(js.contains(imp));
            let rota = imp.trim_start_matches('.');
            assert!(ARQUIVOS.iter().any(|a| a.0 == rota), "{rota} embutido");
        }
    }
}
