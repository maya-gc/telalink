//! TelaLink nativo - transmite a tela pela placa de video, sem navegador para
//! quem transmite. Quem assiste continua abrindo o link no navegador (ou no
//! celular), com a mesma criptografia de ponta a ponta da versao web.
//!
//! Uso: `telalink`                     abre a janela
//!      `telalink --sem-janela [...]`  so terminal (testes / servidor)
//!      `telalink --teste-local [N]`   mede a transmissao neste PC (N s por cenario)
//! Opcoes: --porta N  --sem-link-externo  --tela N  --altura N (0 = original)
//!         --fps N  --sem-som  --so-software  --segundos N  --pasta-dados DIR
//!         --relatorio ARQUIVO (do --teste-local)

#![cfg_attr(all(windows, feature = "janela", not(debug_assertions)), windows_subsystem = "windows")]

mod cripto;
mod estatisticas;
mod hub;
#[cfg(feature = "janela")]
mod janela;
mod midia;
mod pacote;
mod registro;
mod sala;
mod servidor;
#[cfg(feature = "janela")]
mod teste;
mod tunel;

use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct Args {
    pub sem_janela: bool,
    pub porta: u16,
    pub sem_tunel: bool,
    pub op: midia::Opcoes,
    /// Alguma opcao de midia veio pela linha de comando (senao, usa as salvas).
    pub op_na_linha: bool,
    pub segundos: Option<u64>,
    pub teste_local: Option<u64>,
    pub relatorio: Option<String>,
    /// Pagina com um video para o --teste-local tocar num navegador de teste.
    pub video_teste: Option<String>,
}

fn ler_args() -> Result<Args, String> {
    let mut a = Args {
        sem_janela: !cfg!(feature = "janela"),
        porta: 8081,
        sem_tunel: false,
        op: midia::Opcoes::default(),
        op_na_linha: false,
        segundos: None,
        teste_local: None,
        relatorio: None,
        video_teste: None,
    };
    let mut it = std::env::args().skip(1).peekable();
    while let Some(x) = it.next() {
        let mut num = |nome: &str| -> Result<u64, String> { it.next().and_then(|v| v.parse().ok()).ok_or(format!("{nome} precisa de um numero")) };
        if matches!(x.as_str(), "--sem-som" | "--so-software" | "--tela" | "--altura" | "--fps") {
            a.op_na_linha = true;
        }
        match x.as_str() {
            "--sem-janela" => a.sem_janela = true,
            "--sem-link-externo" => a.sem_tunel = true,
            "--sem-som" => a.op.som = midia::Som::Nenhum,
            "--so-software" => a.op.so_software = true,
            "--porta" => a.porta = num("--porta")? as u16,
            "--tela" => a.op.fonte = midia::Fonte::Tela(num("--tela")?.saturating_sub(1) as usize),
            "--altura" => a.op.altura_max = num("--altura")? as u32,
            "--fps" => a.op.fps = (num("--fps")? as u32).clamp(5, 60),
            "--segundos" => a.segundos = Some(num("--segundos")?),
            "--teste-local" => {
                let n = it.peek().and_then(|v| v.parse::<u64>().ok());
                if n.is_some() {
                    it.next();
                }
                a.teste_local = Some(n.unwrap_or(15).clamp(5, 120));
                a.sem_tunel = true;
            }
            "--relatorio" => a.relatorio = Some(it.next().ok_or("--relatorio precisa de um arquivo")?),
            "--video-teste" => a.video_teste = Some(it.next().ok_or("--video-teste precisa de uma pagina")?),
            "--pasta-dados" => std::env::set_var("TELALINK_DATA_DIR", it.next().ok_or("--pasta-dados precisa de uma pasta")?),
            "--gerar-vetores" => {
                // Para o teste de compatibilidade no CI: o navegador (crypto.js)
                // tem que abrir o que o Rust sela.
                let arq = it.next().ok_or("--gerar-vetores precisa de um arquivo")?;
                gerar_vetores(&arq);
                std::process::exit(0);
            }
            "--versao" | "--version" => {
                println!("TelaLink nativo {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            outro => return Err(format!("opcao desconhecida: {outro}")),
        }
    }
    Ok(a)
}

/// O servidor entrega os pacotes a quem assiste: se ele atrasa (PC cheio com
/// um jogo), chegam em rajadas e a imagem engasga. Sobe um pouco a vez dele.
/// (Antes o programa inteiro rodava abaixo do normal - era uma das causas das
/// travadinhas com o PC ocupado; captura e som usam a prioridade de
/// multimidia do Windows.)
#[cfg(windows)]
fn prioridade_do_servidor() {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL};
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
    }
}

pub struct App {
    pub hub: Arc<hub::Hub>,
    pub porta: u16,
}

fn main() {
    let args = match ler_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    let pasta = sala::pasta_dados();
    registro::iniciar(&pasta);
    log!("TelaLink nativo {} ({}/{}) iniciando", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH);

    let hub = hub::Hub::novo(pasta);

    // Servidor numa thread propria, com um unico nucleo (leve).
    let (tx, rx) = std::sync::mpsc::channel();
    let h2 = hub.clone();
    let porta_pedida = args.porta;
    std::thread::Builder::new()
        .name("servidor".into())
        .spawn(move || {
            #[cfg(windows)]
            prioridade_do_servidor();
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio");
            rt.block_on(servidor::rodar(h2, porta_pedida, tx));
        })
        .expect("thread do servidor");
    let porta = match rx.recv_timeout(Duration::from_secs(10)) {
        Ok(Ok(p)) => p,
        Ok(Err(e)) => falhar(&format!("Nao foi possivel abrir o servidor: {e}. Outra copia do TelaLink ja esta aberta?")),
        Err(_) => falhar("O servidor nao iniciou."),
    };
    log!("servidor local em 127.0.0.1:{porta}");

    let tunel = if args.sem_tunel {
        *hub.link.lock().unwrap() =
            hub::Link { estado: "pronto".into(), base: Some(format!("http://127.0.0.1:{porta}")), provedor: "so neste computador".into(), erro: String::new() };
        None
    } else {
        Some(tunel::iniciar(hub.clone(), porta))
    };

    let app = App { hub: hub.clone(), porta };
    let op = if args.op_na_linha { args.op.clone() } else { midia::carregar_opcoes(&hub.pasta) };
    if let Some(seg) = args.teste_local {
        #[cfg(feature = "janela")]
        {
            let arq = args.relatorio.clone().map(std::path::PathBuf::from).unwrap_or_else(|| hub.pasta.join("teste-local.json"));
            teste::rodar(hub.clone(), seg, arq, args.video_teste.clone().map(std::path::PathBuf::from));
        }
        #[cfg(not(feature = "janela"))]
        let _ = seg;
    } else if args.sem_janela {
        terminal(&app, &args, op);
    } else {
        #[cfg(feature = "janela")]
        janela::rodar(app, op);
    }
    if let Some(t) = tunel {
        t.parar();
    }
    log!("TelaLink encerrado");
}

fn gerar_vetores(arq: &str) {
    let chave: [u8; 32] = std::array::from_fn(|i| (i * 7 + 1) as u8);
    let sala = "3f2a6c1e-9b4d-4e7a-8c21-5d6f7a8b9c0d";
    let ch = cripto::derivar(&chave, sala);
    let mut canal = cripto::Canal::novo(ch.sinalizacao, format!("{sala}|pessoa-1"));
    let e0 = canal.selar("h2v", &serde_json::json!({"kind": "hello", "policy": "relay"}));
    let e1 = canal.selar("h2v", &serde_json::json!({"kind": "settings", "text": "acentuação ok"}));
    let meta = serde_json::json!({"codec": hub::CODEC_H264, "w": 1280, "h": 720}).to_string();
    let video = pacote::montar(&ch.midia, pacote::VIDEO, true, 7, 9_876_543, 33_333, Some(&meta), &[0, 0, 0, 1, 0x65, 0x88]);
    let audio = pacote::montar(&ch.midia, pacote::AUDIO, true, 3, 9_870_000, 20_000, Some(r#"{"sr":48000,"ch":2}"#), &[0xfc, 0xff, 0xfe]);
    use base64::Engine;
    let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    let txt = serde_json::json!({"chave": cripto::b64url(&chave), "sala": sala, "contexto": format!("{sala}|pessoa-1"),
        "envelopes": [e0, e1], "video_b64": b64(&video), "audio_b64": b64(&audio)});
    std::fs::write(arq, serde_json::to_string_pretty(&txt).unwrap()).expect("gravar vetores");
}

fn falhar(msg: &str) -> ! {
    log!("[ERRO] {msg}");
    #[cfg(all(windows, feature = "janela"))]
    unsafe {
        use windows::core::HSTRING;
        use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
        MessageBoxW(windows::Win32::Foundation::HWND::default(), &HSTRING::from(msg), &HSTRING::from("TelaLink"), MB_OK | MB_ICONERROR);
    }
    std::process::exit(1);
}

/// Modo terminal (testes do CI): mostra link e PIN em JSON, transmite e
/// imprime numeros a cada 2 s.
fn terminal(app: &App, args: &Args, op: midia::Opcoes) {
    let inicio = Instant::now();
    while app.hub.link_completo().is_none() && inicio.elapsed() < Duration::from_secs(40) {
        std::thread::sleep(Duration::from_millis(200));
    }
    let sala = app.hub.sala();
    println!("{}", serde_json::json!({"link": app.hub.link_completo(), "pin": sala.pin, "porta": app.porta}));
    let ctrl = midia::iniciar(app.hub.clone(), op);
    let mut medidor = estatisticas::Medidor::default();
    loop {
        std::thread::sleep(Duration::from_secs(2));
        let (cpu, ram) = medidor.medir();
        let m = app.hub.midia.lock().unwrap().clone();
        println!(
            "{}",
            serde_json::json!({"pessoas": app.hub.quantas_pessoas(), "codificador": m.codificador, "na_placa": m.na_placa,
                "largura": m.largura, "altura": m.altura, "fps": m.fps, "kbps": m.kbps, "som": m.som, "erro": m.erro,
                "engasgos": m.engasgos, "cpu": cpu, "ram_mb": ram})
        );
        if args.segundos.is_some_and(|s| inicio.elapsed() >= Duration::from_secs(s)) {
            break;
        }
    }
    midia::parar(&app.hub, &ctrl);
}
