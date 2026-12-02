//! Medicoes da transmissao, para achar travadas: quantos quadros a captura
//! entregou, quantos o codificador recusou (ocupado), o ritmo de saida e a
//! demora de codificar cada quadro. Usado pelo `--teste-local` e na janela.

use serde_json::json;
use std::collections::VecDeque;
use std::time::Instant;

const MAX: usize = 4000;

pub struct Medidas {
    pub inicio: Instant,
    pub capturados: u64,
    pub enviados: u64,
    pub recusados: u64,
    pub repetidos: u64,
    pub saidas: u64,
    pub chaves: u64,
    pub bytes: u64,
    pub maior_quadro: usize,
    pub maior_chave: usize,
    /// Blocos de som (20 ms) enviados e quantos tiveram falta de amostras.
    pub blocos_som: u64,
    /// Quadros-chave pedidos (alguem entrou, pediu, troca de opcao).
    pub chaves_pedidas: u64,
    /// Amostras de som que vieram de verdade do dispositivo/programa (nao silencio inventado).
    pub amostras_som_reais: u64,
    /// Blocos de som enviados com algum som audivel (pico > -50 dB).
    pub blocos_com_som: u64,
    pub pico_som: f32,
    /// (fracao preta, brilho medio) da imagem enviada, 1x por segundo.
    brilhos: Vec<(f32, f32)>,
    /// Ultima miniatura (largura, altura, cinza) da imagem enviada - teste local.
    pub miniatura: Option<(usize, usize, Vec<u8>)>,
    pub faltas_som: u64,
    /// Intervalo entre quadros que SAIRAM do codificador (ms, relogio real).
    intervalos: VecDeque<f32>,
    /// Intervalo entre os horarios de captura dos quadros que sairam (ms).
    intervalos_ts: VecDeque<f32>,
    /// Envio ao codificador -> saida (ms).
    latencias: VecDeque<f32>,
    /// (intervalo de saida, intervalo de captura) de cada quadro, para os engasgos.
    pares: VecDeque<(f32, f32)>,
    pendentes: VecDeque<(i64, Instant)>,
    ultima_saida: Option<(Instant, i64)>,
}

fn empurrar(v: &mut VecDeque<f32>, x: f32) {
    if v.len() >= MAX {
        v.pop_front();
    }
    v.push_back(x);
}

fn resumo(v: &VecDeque<f32>) -> serde_json::Value {
    resumo_de(v.iter().copied().collect())
}

/// media, p50, p95, p99, max e n de uma lista de medidas.
pub fn resumo_de(mut s: Vec<f32>) -> serde_json::Value {
    if s.is_empty() {
        return json!(null);
    }
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let p = |q: f32| s[((s.len() - 1) as f32 * q).round() as usize];
    let media = s.iter().sum::<f32>() / s.len() as f32;
    json!({"media": (media * 10.0).round() / 10.0, "p50": p(0.5), "p95": p(0.95), "p99": p(0.99), "max": s[s.len() - 1], "n": s.len()})
}

impl Medidas {
    pub fn new(agora: Instant) -> Self {
        Medidas {
            inicio: agora,
            capturados: 0,
            enviados: 0,
            recusados: 0,
            repetidos: 0,
            saidas: 0,
            chaves: 0,
            bytes: 0,
            maior_quadro: 0,
            maior_chave: 0,
            blocos_som: 0,
            chaves_pedidas: 0,
            amostras_som_reais: 0,
            blocos_com_som: 0,
            pico_som: 0.0,
            brilhos: Vec::new(),
            miniatura: None,
            faltas_som: 0,
            intervalos: VecDeque::new(),
            intervalos_ts: VecDeque::new(),
            latencias: VecDeque::new(),
            pares: VecDeque::new(),
            pendentes: VecDeque::new(),
            ultima_saida: None,
        }
    }

    pub fn capturou(&mut self) {
        self.capturados += 1;
    }

    pub fn enviou(&mut self, ts_us: i64, repetido: bool) {
        self.enviados += 1;
        if repetido {
            self.repetidos += 1;
        }
        if self.pendentes.len() > 64 {
            self.pendentes.pop_front();
        }
        self.pendentes.push_back((ts_us, Instant::now()));
    }

    pub fn brilho(&mut self, preto: f32, media: f32) {
        if self.brilhos.len() < 3600 {
            self.brilhos.push((preto, media));
        }
    }

    pub fn recusou(&mut self) {
        self.recusados += 1;
    }

    pub fn saiu(&mut self, ts_us: i64, tamanho: usize, chave: bool) {
        let agora = Instant::now();
        self.saidas += 1;
        self.bytes += tamanho as u64;
        self.maior_quadro = self.maior_quadro.max(tamanho);
        if chave {
            self.chaves += 1;
            self.maior_chave = self.maior_chave.max(tamanho);
        }
        if let Some((t, ts)) = self.ultima_saida {
            let (saida, captura) = (agora.duration_since(t).as_secs_f32() * 1000.0, (ts_us - ts) as f32 / 1000.0);
            empurrar(&mut self.intervalos, saida);
            empurrar(&mut self.intervalos_ts, captura);
            if self.pares.len() >= MAX {
                self.pares.pop_front();
            }
            self.pares.push_back((saida, captura));
        }
        self.ultima_saida = Some((agora, ts_us));
        while let Some(&(t, quando)) = self.pendentes.front() {
            if t > ts_us {
                break;
            }
            self.pendentes.pop_front();
            if t == ts_us {
                empurrar(&mut self.latencias, agora.duration_since(quando).as_secs_f32() * 1000.0);
            }
        }
    }

    /// Engasgos causados pela transmissao: um quadro perdido no caminho (o
    /// conteudo pulou mais que 2 quadros, mas a tela estava mudando - pausas
    /// de tela parada, de ~1 s, nao contam) ou um quadro que saiu atrasado
    /// mais de 1 quadro em relacao ao ritmo da captura.
    pub fn engasgos(&self, fps: u32) -> usize {
        // Ritmo normal = mediana do que a captura entregou (um video de 24 q/s numa
        // transmissao de 60 q/s tem ritmo de 41,7 ms, e isso nao e engasgo).
        let mut v: Vec<f32> = self.pares.iter().map(|p| p.1).filter(|&x| x < 300.0).collect();
        let quadro = if v.len() >= 10 {
            v.sort_by(|a, b| a.partial_cmp(b).unwrap());
            v[v.len() / 2].max(1000.0 / fps.max(1) as f32)
        } else {
            1000.0 / fps.max(1) as f32
        };
        self.pares.iter().filter(|&&(saida, captura)| (captura > 2.0 * quadro + 1.0 && captura < 300.0) || saida - captura > quadro + 4.0).count()
    }

    pub fn relatorio(&self, fps: u32) -> serde_json::Value {
        let s = self.inicio.elapsed().as_secs_f32().max(0.001);
        json!({
            "segundos": (s * 10.0).round() / 10.0,
            "fps_pedido": fps,
            "capturados_por_s": ((self.capturados as f32 / s) * 10.0).round() / 10.0,
            "saidas_por_s": ((self.saidas as f32 / s) * 10.0).round() / 10.0,
            "recusados_pelo_codificador": self.recusados,
            "repeticoes_tela_parada": self.repetidos,
            "quadros_chave": self.chaves,
            "quadros_chave_pedidos": self.chaves_pedidas,
            "kbps": ((self.bytes as f32 * 8.0 / 1000.0 / s) as u32),
            "maior_quadro_kb": self.maior_quadro / 1024,
            "maior_quadro_chave_kb": self.maior_chave / 1024,
            "intervalo_saida_ms": resumo(&self.intervalos),
            "intervalo_captura_ms": resumo(&self.intervalos_ts),
            "latencia_codificacao_ms": resumo(&self.latencias),
            "engasgos": self.engasgos(fps),
            "som_blocos_por_s": ((self.blocos_som as f32 / s) * 10.0).round() / 10.0,
            "som_faltas": self.faltas_som,
            "som_amostras_reais_por_s": (self.amostras_som_reais as f32 / s) as u32,
            "som_blocos_audiveis_por_s": ((self.blocos_com_som as f32 / s) * 10.0).round() / 10.0,
            "som_pico": (self.pico_som * 1000.0).round() / 1000.0,
            "imagem_preta_pct": resumo_de(self.brilhos.iter().map(|b| b.0 * 100.0).collect()),
            "imagem_brilho_medio": resumo_de(self.brilhos.iter().map(|b| b.1).collect()),
        })
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn mede_ritmo_e_latencia() {
        let mut m = Medidas::new(Instant::now());
        for i in 0..10 {
            m.capturou();
            m.enviou(i * 33_333, false);
            m.saiu(i * 33_333, 1000, i == 0);
        }
        m.recusou();
        let r = m.relatorio(30);
        assert_eq!(r["recusados_pelo_codificador"], 1);
        assert_eq!(r["quadros_chave"], 1);
        assert_eq!(r["latencia_codificacao_ms"]["n"], 10);
        assert!((r["intervalo_captura_ms"]["p50"].as_f64().unwrap() - 33.333).abs() < 0.01);
    }
}
