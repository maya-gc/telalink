//! Janela nativa (egui): leve, desenhada pela placa de video, e so redesenha
//! quando algo muda ou 1x por segundo (para os numeros). Sem navegador.
//!
//! As mesmas escolhas da versao web: tela ou janela, qual som (computador,
//! uma saida, so um programa, nenhum) + microfone, volumes, qualidade,
//! quadros/s, banda e tipo de conteudo. Tudo muda AO VIVO, sem derrubar quem
//! assiste, e fica salvo para a proxima vez.

use crate::ajustes::{Ajustes, ModoLink, Seguranca};
use crate::estatisticas::Medidor;
use crate::midia::{self, Controle, Fonte, ItemLista, Opcoes, Preset, Processamento, Som, QUALIDADES};
use crate::App;
use eframe::egui;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

const BANDAS: [(u32, &str); 7] =
    [(0, "Automatica"), (1_500, "1,5 Mbps"), (3_000, "3 Mbps"), (5_000, "5 Mbps"), (8_000, "8 Mbps"), (12_000, "12 Mbps"), (20_000, "20 Mbps")];
const VERDE: egui::Color32 = egui::Color32::from_rgb(80, 200, 120);
const AMARELO: egui::Color32 = egui::Color32::from_rgb(230, 180, 60);
const VERMELHO: egui::Color32 = egui::Color32::from_rgb(230, 70, 70);

#[derive(Default)]
struct Listas {
    telas: Vec<String>,
    janelas: Vec<ItemLista>,
    saidas: Vec<ItemLista>,
    mics: Vec<ItemLista>,
    programas: Vec<ItemLista>,
}

impl Listas {
    fn ler() -> Self {
        Listas { telas: midia::telas(), janelas: midia::janelas(), saidas: midia::saidas_de_som(), mics: midia::microfones(), programas: midia::programas() }
    }
}

struct Janela {
    app: App,
    op: Opcoes,
    listas: Listas,
    listas_em: Instant,
    ctrl: Option<Arc<Controle>>,
    medidor: Medidor,
    uso: (f32, f32),
    ultima_medida: Instant,
    aviso: Option<(String, Instant)>,
    /// Desde quando a imagem enviada esta praticamente toda preta.
    preto_desde: Option<Instant>,
    /// Aba "Configuracoes" aberta.
    config: bool,
    /// Rascunho das Configuracoes (aplica no botao "Salvar").
    rascunho: Ajustes,
    mostrar_token: bool,
}

pub fn rodar(app: App, op: Opcoes) {
    let opcoes = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([500.0, 780.0]).with_min_inner_size([400.0, 520.0]).with_title("TelaLink"),
        vsync: true,
        ..Default::default()
    };
    let r = eframe::run_native(
        "TelaLink",
        opcoes,
        Box::new(move |cc| {
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            Ok(Box::new(Janela {
                app,
                op,
                listas: Listas::ler(),
                listas_em: Instant::now(),
                ctrl: None,
                medidor: Medidor::default(),
                uso: (0.0, 0.0),
                ultima_medida: Instant::now(),
                aviso: None,
                preto_desde: None,
                config: false,
                rascunho: Ajustes::default(),
                mostrar_token: false,
            }))
        }),
    );
    if let Err(e) = r {
        crate::log!("[ERRO] janela: {e}");
    }
}

fn curto(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}...", s.chars().take(n).collect::<String>())
    }
}

fn nome_fonte(f: &Fonte, l: &Listas) -> String {
    match f {
        Fonte::Tela(i) => l.telas.get(*i).cloned().unwrap_or_else(|| "Tela principal".into()),
        Fonte::Janela { titulo, .. } => format!("Janela: {}", curto(titulo, 40)),
    }
}

fn nome_som(s: &Som) -> String {
    match s {
        Som::Nenhum => "Sem som".into(),
        Som::Computador => "Todo o som do computador".into(),
        Som::Dispositivo { nome, .. } => format!("Som de: {}", curto(nome, 36)),
        Som::Programa { nome, .. } => format!("So o programa: {}", curto(nome, 34)),
    }
}

fn nome_qualidade(q: u32) -> &'static str {
    QUALIDADES.iter().find(|(_, v)| *v == q).map(|(n, _)| *n).unwrap_or("Automatica (ate 1080p)")
}

fn nome_banda(b: u32) -> String {
    BANDAS.iter().find(|(v, _)| *v == b).map(|(_, n)| n.to_string()).unwrap_or_else(|| format!("{:.1} Mbps", b as f32 / 1000.0))
}

/// O que mudou, em palavras (para avisar quem assiste e o registro).
fn mudancas(a: &Opcoes, b: &Opcoes, l: &Listas) -> Vec<String> {
    let mut v = Vec::new();
    if a.fonte != b.fonte {
        v.push(format!("mostrando {}", nome_fonte(&b.fonte, l)));
    }
    if a.som != b.som {
        v.push(nome_som(&b.som).to_lowercase());
    }
    if a.microfone != b.microfone {
        v.push(if b.microfone.is_some() { "microfone ligado".into() } else { "microfone desligado".into() });
    }
    if a.altura_max != b.altura_max {
        v.push(format!("qualidade {}", nome_qualidade(b.altura_max)));
    }
    if a.fps != b.fps {
        v.push(format!("{} quadros/s", b.fps));
    }
    if a.banda_max != b.banda_max {
        v.push(format!("banda {}", nome_banda(b.banda_max)));
    }
    if a.detalhe != b.detalhe {
        v.push(if b.detalhe { "priorizando nitidez (texto)".into() } else { "priorizando movimento".into() });
    }
    if a.pausado != b.pausado {
        v.push(if b.pausado { "transmissao pausada".into() } else { "transmissao retomada".into() });
    }
    v
}

/// Todos os ajustes da transmissao (os mesmos antes e durante).
fn controles(ui: &mut egui::Ui, op: &mut Opcoes, l: &Listas) {
    egui::Grid::new("ajustes").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
        ui.label("Mostrar");
        egui::ComboBox::from_id_source("fonte").width(300.0).selected_text(nome_fonte(&op.fonte, l)).show_ui(ui, |ui| {
            for (i, t) in l.telas.iter().enumerate() {
                ui.selectable_value(&mut op.fonte, Fonte::Tela(i), t);
            }
            if !l.janelas.is_empty() {
                ui.separator();
                ui.label(egui::RichText::new("Uma janela so").weak());
            }
            for j in &l.janelas {
                let f = Fonte::Janela { id: j.id.parse().unwrap_or(0), titulo: j.nome.clone() };
                ui.selectable_value(&mut op.fonte, f, curto(&j.nome, 50));
            }
        });
        ui.end_row();

        ui.label("Som");
        egui::ComboBox::from_id_source("som").width(300.0).selected_text(nome_som(&op.som)).show_ui(ui, |ui| {
            ui.selectable_value(&mut op.som, Som::Computador, "Todo o som do computador");
            ui.selectable_value(&mut op.som, Som::Nenhum, "Sem som");
            if !l.programas.is_empty() {
                ui.separator();
                ui.label(egui::RichText::new("So o som de um programa").weak());
            }
            for p in &l.programas {
                let s = Som::Programa { pid: p.pid, nome: p.nome.split(" - ").next().unwrap_or(&p.nome).to_string() };
                ui.selectable_value(&mut op.som, s, curto(&p.nome, 50));
            }
            if !l.saidas.is_empty() {
                ui.separator();
                ui.label(egui::RichText::new("Tudo o que toca em").weak());
            }
            for d in &l.saidas {
                ui.selectable_value(&mut op.som, Som::Dispositivo { id: d.id.clone(), nome: d.nome.clone() }, curto(&d.nome, 50));
            }
        });
        ui.end_row();

        if op.som != Som::Nenhum {
            ui.label("Volume");
            ui.horizontal(|ui| {
                ui.add(egui::Slider::new(&mut op.volume, 0..=200).suffix("%"));
                let rotulo = if op.mudo { "🔇 mudo" } else { "🔊" };
                ui.toggle_value(&mut op.mudo, rotulo).on_hover_text("Silencia o som enviado");
            });
            ui.end_row();
        }

        ui.label("Microfone");
        ui.horizontal(|ui| {
            let mut ligado = op.microfone.is_some();
            if ui.checkbox(&mut ligado, "Somar").changed() {
                op.microfone = ligado.then(String::new);
            }
            if let Some(id) = op.microfone.as_mut() {
                let atual = l.mics.iter().find(|m| &m.id == id).map(|m| curto(&m.nome, 28)).unwrap_or_else(|| "Microfone padrao".into());
                egui::ComboBox::from_id_source("mic").width(200.0).selected_text(atual).show_ui(ui, |ui| {
                    ui.selectable_value(id, String::new(), "Microfone padrao");
                    for m in &l.mics {
                        ui.selectable_value(id, m.id.clone(), curto(&m.nome, 50));
                    }
                });
            }
        });
        ui.end_row();
        if op.microfone.is_some() {
            ui.label("Volume do mic");
            ui.horizontal(|ui| {
                ui.add(egui::Slider::new(&mut op.volume_mic, 0..=200).suffix("%"));
                let rotulo = if op.mic_mudo { "🔇 mudo" } else { "🎤" };
                ui.toggle_value(&mut op.mic_mudo, rotulo).on_hover_text("Silencia o microfone");
            });
            ui.end_row();
        }

        ui.label("Qualidade");
        egui::ComboBox::from_id_source("qualidade").width(300.0).selected_text(nome_qualidade(op.altura_max)).show_ui(ui, |ui| {
            for (n, v) in QUALIDADES {
                ui.selectable_value(&mut op.altura_max, v, n);
            }
        });
        ui.end_row();

        ui.label("Quadros/s");
        ui.horizontal(|ui| {
            ui.selectable_value(&mut op.fps, 30, "30");
            ui.selectable_value(&mut op.fps, 60, "60 (jogos)");
        });
        ui.end_row();

        ui.label("Banda maxima");
        egui::ComboBox::from_id_source("banda").width(300.0).selected_text(nome_banda(op.banda_max)).show_ui(ui, |ui| {
            for (v, n) in BANDAS {
                ui.selectable_value(&mut op.banda_max, v, n);
            }
        });
        ui.end_row();

        ui.label("Conteudo");
        ui.horizontal(|ui| {
            ui.selectable_value(&mut op.detalhe, false, "Movimento").on_hover_text("Jogos, filmes, videos: prioriza fluidez");
            ui.selectable_value(&mut op.detalhe, true, "Detalhes").on_hover_text("Texto, codigo, planilhas: prioriza nitidez");
        });
        ui.end_row();
    });
}

/// Processamento (onde codifica) e preset: ficam nas Configuracoes, mas valem
/// ao vivo como as outras opcoes da transmissao.
fn controles_processamento(ui: &mut egui::Ui, op: &mut Opcoes, gpu: &str) {
    egui::Grid::new("processamento").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
        ui.label("Codificar em");
        egui::ComboBox::from_id_source("proc").width(260.0).selected_text(op.codificador.nome()).show_ui(ui, |ui| {
            for p in [Processamento::Automatico, Processamento::Nvidia, Processamento::Amd, Processamento::Intel, Processamento::Processador] {
                ui.selectable_value(&mut op.codificador, p, p.nome());
            }
        });
        ui.end_row();
        ui.label("Preset");
        egui::ComboBox::from_id_source("preset").width(260.0).selected_text(op.preset.nome()).show_ui(ui, |ui| {
            for p in [Preset::Velocidade, Preset::Equilibrado, Preset::Qualidade, Preset::Maxima] {
                ui.selectable_value(&mut op.preset, p, p.nome());
            }
        });
        ui.end_row();
    });
    if !gpu.is_empty() {
        ui.small(format!("Placa em uso: {gpu}"));
    }
    ui.small(
        "Na placa de video, tudo fica nela: a captura (Windows Graphics Capture) entrega a imagem na memoria da placa, \
         a conversao de cor usa o motor de video da placa e a compressao usa o codificador dedicado (NVENC na NVIDIA). \
         A imagem nunca passa pelo processador. CUDA nao acelera nada disso: a NVENC e um circuito separado dos nucleos CUDA.",
    );
    if op.codificador == Processamento::Processador {
        ui.colored_label(AMARELO, "No processador a imagem fica mais pesada e menos fluida. Use so se a placa der problema.");
    }
}

fn nome_link(m: ModoLink) -> &'static str {
    match m {
        ModoLink::Automatico => "Automatico (Cloudflare; sem ele, SSH)",
        ModoLink::Cloudflare => "Cloudflare rapido (endereco aleatorio)",
        ModoLink::CloudflarePessoal => "Cloudflare pessoal (seu dominio)",
        ModoLink::Ssh => "SSH do Windows (localhost.run, mais lento)",
        ModoLink::SoLocal => "So neste computador / rede local",
    }
}

impl Janela {
    fn avisar(&mut self, t: impl Into<String>) {
        self.aviso = Some((t.into(), Instant::now()));
    }

    fn copiar(&mut self, ctx: &egui::Context, texto: String, aviso: &str) {
        ctx.output_mut(|o| o.copied_text = texto);
        self.avisar(aviso);
    }

    /// Aplica opcoes novas: salva e, ao vivo, ajusta sem parar e avisa quem assiste.
    fn aplicar(&mut self, novo: Opcoes) {
        let antes = std::mem::replace(&mut self.op, novo);
        if antes == self.op {
            return;
        }
        midia::salvar_opcoes(&self.app.hub.pasta, &self.op);
        if let Some(c) = &self.ctrl {
            let o = self.op.clone();
            midia::ajustar(c, move |x| *x = o);
            let m = mudancas(&antes, &self.op, &self.listas);
            if !m.is_empty() {
                let txt = m.join(", ");
                crate::log!("ajuste ao vivo: {txt}");
                self.app.hub.avisar_todos(&txt);
                self.avisar(format!("Ajustado ao vivo: {txt}"));
            }
        }
    }

    fn atualizar_listas(&mut self) {
        self.listas = Listas::ler();
        self.listas_em = Instant::now();
    }
}

impl eframe::App for Janela {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint_after(Duration::from_secs(1));
        if self.ultima_medida.elapsed() >= Duration::from_secs(1) {
            self.uso = self.medidor.medir();
            self.ultima_medida = Instant::now();
        }
        if self.listas_em.elapsed() >= Duration::from_secs(10) {
            self.atualizar_listas();
        }
        let hub = self.app.hub.clone();
        let link = hub.link.lock().unwrap().clone();
        let m = hub.midia.lock().unwrap().clone();

        egui::TopBottomPanel::top("topo").show(ctx, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.heading("TelaLink");
                if self.ctrl.is_some() {
                    let (t, c) = if self.op.pausado { ("❚❚ PAUSADO", AMARELO) } else { ("● AO VIVO", VERMELHO) };
                    ui.label(egui::RichText::new(t).color(c).strong());
                    ui.label(format!("{} assistindo", hub.quantas_pessoas()));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (txt, cor) = match link.estado.as_str() {
                        "pronto" => (format!("● Link pronto ({})", link.provedor), VERDE),
                        "preparando" => ("◌ Preparando link...".to_string(), AMARELO),
                        _ => ("○ So neste computador".to_string(), egui::Color32::GRAY),
                    };
                    ui.colored_label(cor, txt).on_hover_text(&link.erro);
                });
            });
            ui.add_space(4.0);
        });

        egui::TopBottomPanel::bottom("rodape").show(ctx, |ui| {
            let eventos: Vec<String> = hub.eventos.lock().unwrap().iter().rev().take(3).cloned().collect();
            for e in eventos {
                ui.small(e);
            }
            if let Some((t, quando)) = &self.aviso {
                if quando.elapsed() < Duration::from_secs(6) {
                    ui.colored_label(egui::Color32::from_rgb(120, 200, 255), t);
                }
            }
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.horizontal(|ui| {
                if ui.selectable_label(!self.config, egui::RichText::new("📺 Transmissao").strong()).clicked() {
                    self.config = false;
                }
                if ui.selectable_label(self.config, egui::RichText::new("⚙ Configuracoes").strong()).clicked() && !self.config {
                    self.config = true;
                    self.rascunho = hub.ajustes.lock().unwrap().clone();
                }
            });
            ui.separator();
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                if self.config {
                    self.tela_config(ui, &m);
                } else if self.ctrl.is_none() {
                    self.tela_inicial(ui, ctx);
                } else {
                    self.tela_ao_vivo(ui, ctx, &m);
                }
            });
        });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        midia::salvar_opcoes(&self.app.hub.pasta, &self.op);
        if let Some(c) = self.ctrl.take() {
            midia::parar(&self.app.hub, &c);
        }
    }
}

impl Janela {
    fn tela_config(&mut self, ui: &mut egui::Ui, m: &crate::hub::InfoMidia) {
        let hub = self.app.hub.clone();
        // ------------------------------------------------ processamento (vale na hora)
        ui.label(egui::RichText::new("Processamento").strong());
        let mut novo = self.op.clone();
        controles_processamento(ui, &mut novo, &m.gpu);
        self.aplicar(novo);
        ui.add_space(10.0);

        // ------------------------------------------------ link
        let r = &mut self.rascunho;
        ui.label(egui::RichText::new("Link externo").strong());
        egui::ComboBox::from_id_source("link").width(330.0).selected_text(nome_link(r.link)).show_ui(ui, |ui| {
            for x in [ModoLink::Automatico, ModoLink::Cloudflare, ModoLink::CloudflarePessoal, ModoLink::Ssh, ModoLink::SoLocal] {
                ui.selectable_value(&mut r.link, x, nome_link(x));
            }
        });
        if r.link == ModoLink::CloudflarePessoal {
            egui::Grid::new("cfpessoal").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                ui.label("Endereco");
                ui.add(egui::TextEdit::singleline(&mut r.cf_endereco).hint_text("tela.seudominio.com.br").desired_width(260.0));
                ui.end_row();
                ui.label("Token do tunel");
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut r.cf_token).password(!self.mostrar_token).hint_text("eyJ... (painel Zero Trust)").desired_width(200.0),
                    );
                    ui.checkbox(&mut self.mostrar_token, "ver");
                });
                ui.end_row();
            });
            ui.small(
                "No painel Cloudflare Zero Trust: Networks > Tunnels > Criar tunel (cloudflared). Copie o token e, em \"Public Hostname\", \
                 aponte seu endereco para http://localhost:8081. O token fica so neste computador.",
            );
        }
        ui.small("Cloudflare e o mais rapido para quem esta longe; o TelaLink usa o cloudflared OFICIAL (assinatura da Cloudflare conferida).");
        ui.add_space(10.0);

        // ------------------------------------------------ seguranca
        ui.label(egui::RichText::new("Seguranca e criptografia").strong());
        ui.radio_value(&mut r.seguranca, Seguranca::Padrao, "Padrao: conexao direta (P2P) - melhor imagem e menos atraso");
        ui.small("    A imagem vai direto do seu PC para quem assiste (WebRTC, criptografado com DTLS-SRTP), sem passar pelo link. Quem nao conseguir, recebe pela retransmissao.");
        ui.radio_value(&mut r.seguranca, Seguranca::Maxima, "Maxima: so retransmissao com criptografia de ponta a ponta");
        ui.small("    Tudo passa pelo link cifrado com AES-256-GCM e a chave so existe no link que voce envia - nem o tunel ve a imagem. Mais atraso e depende da velocidade do link.");
        if r.seguranca == Seguranca::Padrao {
            ui.horizontal(|ui| {
                ui.label("Conexoes diretas ate");
                ui.add(egui::Slider::new(&mut r.max_direto, 0..=10).suffix(" pessoas"));
            });
            ui.small("    Cada conexao direta usa a sua internet de envio (ex.: 3 pessoas a 8 Mbps = 24 Mbps de upload). As demais vao pela retransmissao.");
        }
        ui.add_space(6.0);
        let mudou = *r != *hub.ajustes.lock().unwrap();
        ui.horizontal(|ui| {
            if ui.add_enabled(mudou, egui::Button::new("💾 Salvar e aplicar")).clicked() {
                let antes = hub.ajustes.lock().unwrap().clone();
                let novo = self.rascunho.clone();
                hub.aplicar_ajustes(novo.clone());
                if antes.muda_link(&novo) {
                    crate::tunel::religar(&hub, self.app.porta);
                    hub.evento("Link externo reiniciado com as novas configuracoes (envie o convite de novo se o endereco mudar).");
                }
                self.avisar("Configuracoes salvas.");
            }
            if mudou && ui.button("Desfazer").clicked() {
                self.rascunho = hub.ajustes.lock().unwrap().clone();
            }
        });
        ui.add_space(10.0);

        // ------------------------------------------------ sala
        ui.label(egui::RichText::new("Sala, PIN e chave").strong());
        ui.horizontal(|ui| {
            if ui.button("↻ Novo PIN").on_hover_text("Quem ja assiste continua").clicked() {
                let p = hub.novo_pin();
                self.avisar(format!("Novo PIN: {p}"));
            }
            let mut trancada = hub.trancada.load(Ordering::Relaxed);
            if ui.checkbox(&mut trancada, "Trancar sala").changed() {
                hub.trancada.store(trancada, Ordering::Relaxed);
            }
            if ui
                .add_enabled(self.ctrl.is_none(), egui::Button::new("Gerar link e chave novos"))
                .on_hover_text("Troca a chave de criptografia: quem tem o link antigo nao entra mais")
                .clicked()
            {
                hub.link_novo();
                self.avisar("Link e chave novos gerados.");
            }
        });
        ui.small(format!(
            "Limites: {} pessoas por sala; {} PINs errados seguidos pausam novas entradas por 5 minutos.",
            crate::hub::MAX_PESSOAS,
            crate::hub::MAX_TENTATIVAS_PIN
        ));
    }

    fn tela_inicial(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let hub = self.app.hub.clone();
        if !midia::suportado() {
            ui.colored_label(egui::Color32::YELLOW, "Transmitir por este sistema chega numa proxima fase (por enquanto: Windows).");
        }
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("O que transmitir").strong());
            if ui.small_button("↻ atualizar listas").on_hover_text("Janelas, programas e dispositivos de som abertos agora").clicked() {
                self.atualizar_listas();
            }
        });
        ui.add_space(4.0);
        let mut novo = self.op.clone();
        controles(ui, &mut novo, &self.listas);
        self.aplicar(novo);
        ui.add_space(10.0);
        let botao = egui::Button::new(egui::RichText::new("▶  Transmitir").size(18.0)).min_size(egui::vec2(ui.available_width(), 44.0));
        if ui.add_enabled(midia::suportado(), botao).clicked() {
            self.op.pausado = false;
            self.ctrl = Some(midia::iniciar(hub.clone(), self.op.clone()));
            crate::log!("transmissao iniciada: {:?}", self.op);
            if let Some(c) = hub.convite() {
                self.copiar(ctx, c, "Convite (link + PIN) copiado: cole no WhatsApp ou e-mail.");
            }
        }
        ui.add_space(8.0);
        self.sala(ui, ctx);
    }

    fn sala(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let hub = self.app.hub.clone();
        let sala = hub.sala();
        ui.separator();
        ui.label(egui::RichText::new("Sala").strong());
        ui.horizontal(|ui| {
            ui.label("PIN:");
            ui.label(egui::RichText::new(&sala.pin).size(24.0).monospace().strong());
            if ui.button("↻ Novo PIN").on_hover_text("Quem ja assiste continua").clicked() {
                let p = hub.novo_pin();
                self.avisar(format!("Novo PIN: {p}"));
            }
        });
        match hub.link_completo() {
            Some(l) => {
                let mut l2 = l.clone();
                ui.add(egui::TextEdit::singleline(&mut l2).desired_width(f32::INFINITY).font(egui::TextStyle::Monospace));
                ui.horizontal(|ui| {
                    if ui.button("Copiar convite (link + PIN)").clicked() {
                        if let Some(c) = hub.convite() {
                            self.copiar(ctx, c, "Convite copiado.");
                        }
                    }
                    if ui.button("So o link").clicked() {
                        self.copiar(ctx, l, "Link copiado.");
                    }
                });
            }
            None => {
                ui.label("Preparando o link externo...");
            }
        }
        ui.horizontal(|ui| {
            let mut trancada = hub.trancada.load(Ordering::Relaxed);
            if ui.checkbox(&mut trancada, "Trancar sala (ninguem novo entra)").changed() {
                hub.trancada.store(trancada, Ordering::Relaxed);
            }
            if self.ctrl.is_none() && ui.small_button("Gerar link novo").on_hover_text("Quem tem o link antigo nao entra mais").clicked() {
                hub.link_novo();
                self.avisar("Link novo gerado.");
            }
        });
    }

    fn tela_ao_vivo(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, m: &crate::hub::InfoMidia) {
        let hub = self.app.hub.clone();
        ui.horizontal(|ui| {
            let largura = (ui.available_width() - 8.0) / 2.0;
            let (txt, dica) =
                if self.op.pausado { ("▶  Continuar", "Volta a mostrar a tela") } else { ("❚❚  Pausar", "Quem assiste ve \"Transmissao pausada\"") };
            if ui.add(egui::Button::new(egui::RichText::new(txt).size(16.0)).min_size(egui::vec2(largura, 36.0))).on_hover_text(dica).clicked() {
                let mut novo = self.op.clone();
                novo.pausado = !novo.pausado;
                self.aplicar(novo);
            }
            if ui.add(egui::Button::new(egui::RichText::new("■  Encerrar").size(16.0)).min_size(egui::vec2(largura, 36.0))).clicked() {
                if let Some(c) = self.ctrl.take() {
                    midia::parar(&hub, &c);
                }
                self.op.pausado = false;
                self.avisar("Transmissao encerrada. O link continua o mesmo para a proxima.");
            }
        });
        if self.ctrl.is_none() {
            return;
        }
        ui.add_space(6.0);
        egui::CollapsingHeader::new(egui::RichText::new("Transmissao (muda ao vivo)").strong()).default_open(true).show(ui, |ui| {
            if ui.small_button("↻ atualizar listas").clicked() {
                self.atualizar_listas();
            }
            let mut novo = self.op.clone();
            controles(ui, &mut novo, &self.listas);
            self.aplicar(novo);
        });

        self.sala(ui, ctx);
        ui.add_space(4.0);
        ui.label(egui::RichText::new("Quem esta assistindo").strong());
        let pessoas: Vec<(String, u64, String)> =
            hub.pessoas.lock().unwrap().iter().map(|(id, p)| (id.clone(), p.desde.elapsed().as_secs(), p.transporte.clone())).collect();
        if pessoas.is_empty() {
            ui.label("Ninguem ainda. Envie o convite.");
        }
        for (i, (id, s, t)) in pessoas.iter().enumerate() {
            ui.horizontal(|ui| {
                let como = match t.as_str() {
                    "retransmissao" => "pela retransmissao (link)",
                    "conectando" | "" => "conectando...",
                    _ => "direta (P2P)",
                };
                ui.label(format!("Pessoa {} - ha {} min - {como}", i + 1, s / 60));
                if ui.small_button("Remover").clicked() {
                    hub.remover(id);
                }
            });
        }

        ui.separator();
        ui.label(egui::RichText::new("Desempenho").strong());
        let onde = if m.na_placa { "placa de video" } else { "processador" };
        ui.label(format!("Codificacao: {} ({onde})", if m.codificador.is_empty() { "-" } else { &m.codificador }));
        if !m.gpu.is_empty() {
            ui.small(format!("Placa: {}", m.gpu));
        }
        if m.largura > 0 {
            ui.label(format!("Enviando: {}x{} · {:.0} quadros/s · {:.1} Mbps", m.largura, m.altura, m.fps, m.kbps as f32 / 1000.0));
        }
        if hub.quantas_pessoas() > 0 && !self.op.pausado {
            let (t, c) =
                if m.engasgos == 0 { ("Ritmo: liso".to_string(), VERDE) } else { (format!("Ritmo: {} engasgo(s) no ultimo minuto", m.engasgos), AMARELO) };
            ui.colored_label(c, t).on_hover_text("Quadros que sairam com mais que o dobro do intervalo normal");
        }
        ui.label(format!("TelaLink usando: {:.1}% do processador · {:.0} MB de memoria", self.uso.0, self.uso.1));
        if !m.som.is_empty() {
            ui.horizontal(|ui| {
                ui.label(format!("Som: {}", m.som));
                if hub.quantas_pessoas() > 0 {
                    ui.add(egui::ProgressBar::new(m.nivel_som.sqrt().min(1.0)).desired_width(80.0)).on_hover_text("Nivel do som que esta saindo");
                }
            });
        }
        // Imagem toda preta por mais de 3 s: explica (em vez de parecer travado).
        let toda_preta = m.preto > 0.97 && !self.op.pausado && hub.quantas_pessoas() > 0;
        self.preto_desde = if toda_preta { self.preto_desde.or(Some(Instant::now())) } else { None };
        if self.preto_desde.map(|t| t.elapsed() > Duration::from_secs(3)).unwrap_or(false) {
            ui.colored_label(
                AMARELO,
                "A imagem esta saindo toda preta. Se for Netflix, Prime Video, Disney+, Max ou outro video protegido, \
                 o proprio servico bloqueia a captura (protecao DRM) - acontece igual na versao web, no Discord e no Meet, \
                 e o TelaLink respeita essa protecao. Videos comuns (YouTube, por exemplo) devem aparecer normalmente.",
            );
        }
        if !m.erro.is_empty() {
            ui.colored_label(egui::Color32::from_rgb(240, 110, 90), format!("Problema: {}", m.erro));
        }
    }
}
