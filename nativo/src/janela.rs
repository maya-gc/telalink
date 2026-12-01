//! Janela nativa (egui): leve, desenhada pela placa de video, e so redesenha
//! quando algo muda ou 1x por segundo (para os numeros). Sem navegador.

use crate::estatisticas::Medidor;
use crate::midia::{self, Controle, Opcoes};
use crate::App;
use eframe::egui;
use std::sync::Arc;
use std::time::{Duration, Instant};

const QUALIDADES: [(&str, u32); 4] = [("Automatica (ate 1080p)", 1080), ("Maxima (original da tela)", 0), ("1440p", 1440), ("720p (economica)", 720)];

struct Janela {
    app: App,
    op: Opcoes,
    telas: Vec<String>,
    ctrl: Option<Arc<Controle>>,
    medidor: Medidor,
    uso: (f32, f32),
    ultima_medida: Instant,
    aviso: Option<(String, Instant)>,
    qualidade: usize,
}

pub fn rodar(app: App, op: Opcoes) {
    let opcoes = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([460.0, 640.0]).with_min_inner_size([380.0, 480.0]).with_title("TelaLink"),
        vsync: true,
        ..Default::default()
    };
    let telas = midia::telas();
    let r = eframe::run_native(
        "TelaLink",
        opcoes,
        Box::new(move |cc| {
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            Ok(Box::new(Janela {
                app,
                op,
                telas,
                ctrl: None,
                medidor: Medidor::default(),
                uso: (0.0, 0.0),
                ultima_medida: Instant::now(),
                aviso: None,
                qualidade: 0,
            }))
        }),
    );
    if let Err(e) = r {
        crate::log!("[ERRO] janela: {e}");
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
}

impl eframe::App for Janela {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint_after(Duration::from_secs(1));
        if self.ultima_medida.elapsed() >= Duration::from_secs(1) {
            self.uso = self.medidor.medir();
            self.ultima_medida = Instant::now();
        }
        let hub = self.app.hub.clone();
        let link = hub.link.lock().unwrap().clone();
        let m = hub.midia.lock().unwrap().clone();

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("TelaLink");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (txt, cor) = match link.estado.as_str() {
                        "pronto" => (format!("● Link pronto ({})", link.provedor), egui::Color32::from_rgb(80, 200, 120)),
                        "preparando" => ("◌ Preparando link...".to_string(), egui::Color32::from_rgb(230, 180, 60)),
                        _ => ("○ So neste computador".to_string(), egui::Color32::GRAY),
                    };
                    ui.colored_label(cor, txt).on_hover_text(&link.erro);
                });
            });
            ui.separator();

            if self.ctrl.is_none() {
                ui.label("O que voce quer mostrar?");
                if !midia::suportado() {
                    ui.colored_label(egui::Color32::YELLOW, "Transmitir por este sistema chega numa proxima fase (por enquanto: Windows).");
                }
                egui::ComboBox::from_label("Tela").selected_text(self.telas.get(self.op.tela).cloned().unwrap_or_else(|| "Tela principal".into())).show_ui(
                    ui,
                    |ui| {
                        for (i, t) in self.telas.iter().enumerate() {
                            ui.selectable_value(&mut self.op.tela, i, t);
                        }
                    },
                );
                egui::ComboBox::from_label("Qualidade").selected_text(QUALIDADES[self.qualidade].0).show_ui(ui, |ui| {
                    for (i, (n, _)) in QUALIDADES.iter().enumerate() {
                        ui.selectable_value(&mut self.qualidade, i, *n);
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Quadros por segundo:");
                    ui.selectable_value(&mut self.op.fps, 30, "30");
                    ui.selectable_value(&mut self.op.fps, 60, "60");
                });
                ui.checkbox(&mut self.op.som, "Enviar o som do computador");
                ui.add_space(8.0);
                let botao = egui::Button::new(egui::RichText::new("▶  Transmitir minha tela").size(18.0)).min_size(egui::vec2(ui.available_width(), 44.0));
                if ui.add_enabled(midia::suportado(), botao).clicked() {
                    self.op.altura_max = QUALIDADES[self.qualidade].1;
                    self.ctrl = Some(midia::iniciar(hub.clone(), self.op.clone()));
                    if let Some(c) = hub.convite() {
                        self.copiar(ctx, c, "Convite (link + PIN) copiado: cole no WhatsApp ou e-mail.");
                    }
                }
                ui.add_space(6.0);
                if ui.small_button("Gerar link novo").on_hover_text("Quem tem o link antigo nao entra mais").clicked() {
                    hub.link_novo();
                    self.avisar("Link novo gerado.");
                }
            } else {
                // ------------------------------------------------ ao vivo
                let sala = hub.sala();
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("● AO VIVO").color(egui::Color32::from_rgb(230, 70, 70)).strong());
                    ui.label(format!("{} assistindo", hub.quantas_pessoas()));
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("PIN:");
                    ui.label(egui::RichText::new(&sala.pin).size(26.0).monospace().strong());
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
                            if ui.button("Copiar convite").clicked() {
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
                ui.add_space(6.0);
                let mut trancada = hub.trancada.load(std::sync::atomic::Ordering::Relaxed);
                if ui.checkbox(&mut trancada, "Trancar sala (ninguem novo entra)").changed() {
                    hub.trancada.store(trancada, std::sync::atomic::Ordering::Relaxed);
                }
                ui.separator();
                ui.label(egui::RichText::new("Quem esta assistindo").strong());
                let pessoas: Vec<(String, String, u64)> =
                    hub.pessoas.lock().unwrap().iter().map(|(id, p)| (id.clone(), p.ip.clone(), p.desde.elapsed().as_secs())).collect();
                if pessoas.is_empty() {
                    ui.label("Ninguem ainda. Envie o convite.");
                }
                for (i, (id, _ip, s)) in pessoas.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(format!("Pessoa {} - ha {} min", i + 1, s / 60));
                        if ui.small_button("Remover").clicked() {
                            hub.remover(id);
                        }
                    });
                }
                ui.separator();
                ui.label(egui::RichText::new("Desempenho").strong());
                let onde = if m.na_placa { "placa de video" } else { "processador" };
                ui.label(format!("Codificacao: {} ({onde})", if m.codificador.is_empty() { "-" } else { &m.codificador }));
                if m.largura > 0 {
                    ui.label(format!("Enviando: {}x{} · {:.0} quadros/s · {:.1} Mbps", m.largura, m.altura, m.fps, m.kbps as f32 / 1000.0));
                }
                ui.label(format!("TelaLink usando: {:.1}% do processador · {:.0} MB de memoria", self.uso.0, self.uso.1));
                if !m.som.is_empty() {
                    ui.label(format!("Som: {}", m.som));
                }
                if !m.erro.is_empty() {
                    ui.colored_label(egui::Color32::from_rgb(240, 110, 90), format!("Problema: {}", m.erro));
                }
                ui.add_space(8.0);
                if ui.add(egui::Button::new("■  Encerrar transmissao").min_size(egui::vec2(ui.available_width(), 36.0))).clicked() {
                    if let Some(c) = self.ctrl.take() {
                        midia::parar(&hub, &c);
                    }
                    self.avisar("Transmissao encerrada. O link continua o mesmo para a proxima.");
                }
            }

            ui.separator();
            let eventos: Vec<String> = hub.eventos.lock().unwrap().iter().rev().take(4).cloned().collect();
            for e in eventos {
                ui.small(e);
            }
            if let Some((t, quando)) = &self.aviso {
                if quando.elapsed() < Duration::from_secs(6) {
                    ui.colored_label(egui::Color32::from_rgb(120, 200, 255), t);
                }
            }
        });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(c) = self.ctrl.take() {
            midia::parar(&self.app.hub, &c);
        }
    }
}
