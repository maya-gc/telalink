//! Conexao DIRETA (WebRTC), como a versao web no modo "Seguranca padrao":
//! a imagem vai do seu PC direto para quem assiste (P2P, criptografada pelo
//! proprio WebRTC: DTLS-SRTP), sem passar pelo link/tunel. Isso tira o tunel
//! do caminho do video - era o gargalo (todo mundo pela retransmissao).
//!
//! - UM codificador para todos (NVENC): as mesmas amostras H.264/Opus vao para
//!   cada conexao (TrackLocalStaticSample com varias ligacoes);
//! - perda de pacote: reenvio (NACK); imagem quebrada: quadro-chave (PLI/FIR);
//! - banda: o navegador informa quanto aguenta (REMB) e o codificador se ajusta
//!   ao pior entre os diretos.
//! A sinalizacao (oferta, resposta, caminhos de rede) vai pelo canal cifrado
//! de sempre; quem nao consegue conexao direta cai na retransmissao sozinho.

use bytes::Bytes;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use webrtc::api::interceptor_registry::{configure_nack, configure_rtcp_reports};
use webrtc::api::media_engine::{MediaEngine, MIME_TYPE_H264, MIME_TYPE_OPUS};
use webrtc::api::{APIBuilder, API};
use webrtc::ice_transport::ice_candidate::{RTCIceCandidate, RTCIceCandidateInit};
use webrtc::ice_transport::ice_server::RTCIceServer;
use webrtc::interceptor::registry::Registry;
use webrtc::media::Sample;
use webrtc::peer_connection::configuration::RTCConfiguration;
use webrtc::peer_connection::peer_connection_state::RTCPeerConnectionState;
use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;
use webrtc::peer_connection::RTCPeerConnection;
use webrtc::rtcp::payload_feedbacks::full_intra_request::FullIntraRequest;
use webrtc::rtcp::payload_feedbacks::picture_loss_indication::PictureLossIndication;
use webrtc::rtcp::payload_feedbacks::receiver_estimated_maximum_bitrate::ReceiverEstimatedMaximumBitrate;
use webrtc::rtp_transceiver::rtp_codec::{RTCRtpCodecCapability, RTCRtpCodecParameters, RTPCodecType};
use webrtc::rtp_transceiver::RTCPFeedback;
use webrtc::track::track_local::track_local_static_sample::TrackLocalStaticSample;
use webrtc::track::track_local::TrackLocal;

/// Servidores publicos para descobrir o endereco externo (os mesmos da versao web).
pub const STUN: [&str; 2] = ["stun:stun.cloudflare.com:3478", "stun:stun.l.google.com:19302"];

pub fn ice_servers_json() -> Value {
    json!([{ "urls": STUN }])
}

/// O que a conexao direta precisa pedir ao resto do programa.
pub trait Ponte: Send + Sync {
    /// Envia uma mensagem de sinalizacao (cifrada pelo canal) a quem assiste.
    fn sinal(&self, id: &str, msg: Value);
    /// Pede um quadro-chave (alguem conectou ou a imagem quebrou).
    fn quadro_chave(&self);
    /// A conexao direta conectou (true) ou caiu de vez (false).
    fn estado(&self, id: &str, conectado: bool);
    fn log(&self, texto: String);
}

enum Midia {
    Video(Bytes, Duration),
    Audio(Bytes, Duration),
}

struct Par {
    pc: Arc<RTCPeerConnection>,
    /// REMB mais recente deste navegador (kbps, quando).
    remb: Arc<Mutex<Option<(u32, Instant)>>>,
}

pub struct Direto {
    rt: tokio::runtime::Runtime,
    api: API,
    video: Arc<TrackLocalStaticSample>,
    audio: Arc<TrackLocalStaticSample>,
    pares: Mutex<HashMap<String, Par>>,
    tx: mpsc::UnboundedSender<Midia>,
    ponte: Arc<dyn Ponte>,
    ultimo_video_us: Mutex<Option<i64>>,
}

fn feedback() -> Vec<RTCPFeedback> {
    let f = |t: &str, p: &str| RTCPFeedback { typ: t.into(), parameter: p.into() };
    // Sem "transport-cc": assim o Chrome informa a banda por REMB, que o
    // TelaLink usa para ajustar o codificador.
    vec![f("goog-remb", ""), f("ccm", "fir"), f("nack", ""), f("nack", "pli")]
}

fn montar_api() -> Result<API, String> {
    let mut m = MediaEngine::default();
    // H.264 (o que a NVENC produz). "High restrito" (sem quadros B) e o basico.
    for (pt, fmtp) in [
        (102u8, "level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=640c1f"),
        (125u8, "level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42e01f"),
    ] {
        m.register_codec(
            RTCRtpCodecParameters {
                capability: RTCRtpCodecCapability {
                    mime_type: MIME_TYPE_H264.to_owned(),
                    clock_rate: 90_000,
                    channels: 0,
                    sdp_fmtp_line: fmtp.into(),
                    rtcp_feedback: feedback(),
                },
                payload_type: pt,
                ..Default::default()
            },
            RTPCodecType::Video,
        )
        .map_err(|e| format!("H.264: {e}"))?;
    }
    m.register_codec(
        RTCRtpCodecParameters {
            capability: RTCRtpCodecCapability {
                mime_type: MIME_TYPE_OPUS.to_owned(),
                clock_rate: 48_000,
                channels: 2,
                sdp_fmtp_line: "minptime=10;useinbandfec=1;stereo=1;sprop-stereo=1;maxaveragebitrate=128000".into(),
                rtcp_feedback: vec![],
            },
            payload_type: 111,
            ..Default::default()
        },
        RTPCodecType::Audio,
    )
    .map_err(|e| format!("Opus: {e}"))?;
    let mut registry = Registry::new();
    registry = configure_nack(registry, &mut m);
    registry = configure_rtcp_reports(registry);
    Ok(APIBuilder::new().with_media_engine(m).with_interceptor_registry(registry).build())
}

impl Direto {
    pub fn novo(ponte: Arc<dyn Ponte>) -> Result<Arc<Self>, String> {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("direto").enable_all().build().map_err(|e| e.to_string())?;
        let api = montar_api()?;
        let video = Arc::new(TrackLocalStaticSample::new(
            RTCRtpCodecCapability { mime_type: MIME_TYPE_H264.to_owned(), clock_rate: 90_000, ..Default::default() },
            "video".to_owned(),
            "telalink".to_owned(),
        ));
        let audio = Arc::new(TrackLocalStaticSample::new(
            RTCRtpCodecCapability { mime_type: MIME_TYPE_OPUS.to_owned(), clock_rate: 48_000, channels: 2, ..Default::default() },
            "audio".to_owned(),
            "telalink".to_owned(),
        ));
        let (tx, mut rx) = mpsc::unbounded_channel::<Midia>();
        let (v2, a2) = (video.clone(), audio.clone());
        rt.spawn(async move {
            while let Some(m) = rx.recv().await {
                let r = match m {
                    Midia::Video(data, duration) => v2.write_sample(&Sample { data, duration, ..Default::default() }).await,
                    Midia::Audio(data, duration) => a2.write_sample(&Sample { data, duration, ..Default::default() }).await,
                };
                let _ = r; // sem ninguem ligado o envio so e ignorado
            }
        });
        Ok(Arc::new(Direto { rt, api, video, audio, pares: Mutex::new(HashMap::new()), tx, ponte, ultimo_video_us: Mutex::new(None) }))
    }

    pub fn quantos(&self) -> usize {
        self.pares.lock().unwrap().len()
    }

    pub fn tem(&self, id: &str) -> bool {
        self.pares.lock().unwrap().contains_key(id)
    }

    /// Quadro H.264 (Annex B) para todos os diretos. `ts_us`: horario da captura.
    pub fn enviar_video(&self, dados: &[u8], ts_us: i64, dur_padrao_us: u32) {
        if self.pares.lock().unwrap().is_empty() {
            return;
        }
        // Duracao = distancia real ate o quadro anterior (o relogio RTP segue a captura).
        let mut u = self.ultimo_video_us.lock().unwrap();
        let dur = match *u {
            Some(a) if ts_us > a && ts_us - a < 1_000_000 => (ts_us - a) as u64,
            _ => dur_padrao_us as u64,
        };
        *u = Some(ts_us);
        let _ = self.tx.send(Midia::Video(Bytes::copy_from_slice(dados), Duration::from_micros(dur)));
    }

    pub fn enviar_audio(&self, dados: &[u8], dur_us: u32) {
        if self.pares.lock().unwrap().is_empty() {
            return;
        }
        let _ = self.tx.send(Midia::Audio(Bytes::copy_from_slice(dados), Duration::from_micros(dur_us as u64)));
    }

    /// Menor banda informada pelos navegadores diretos (kbps), dos ultimos 5 s.
    pub fn banda_kbps(&self) -> Option<u32> {
        let p = self.pares.lock().unwrap();
        p.values().filter_map(|x| *x.remb.lock().unwrap()).filter(|(_, t)| t.elapsed() < Duration::from_secs(5)).map(|(k, _)| k).min()
    }

    /// Cria a conexao direta para quem acabou de entrar e manda a oferta.
    pub fn oferecer(self: &Arc<Self>, id: &str) {
        let eu = self.clone();
        let id = id.to_string();
        self.rt.spawn(async move {
            if let Err(e) = eu.oferecer_async(&id).await {
                eu.ponte.log(format!("[AVISO] conexao direta ({id}): {e}"));
                eu.fechar(&id);
                eu.ponte.sinal(&id, json!({"kind": "no-direct"}));
            }
        });
    }

    async fn oferecer_async(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let cfg = RTCConfiguration {
            ice_servers: vec![RTCIceServer { urls: STUN.iter().map(|s| s.to_string()).collect(), ..Default::default() }],
            ..Default::default()
        };
        let pc = Arc::new(self.api.new_peer_connection(cfg).await.map_err(|e| e.to_string())?);
        let remb: Arc<Mutex<Option<(u32, Instant)>>> = Arc::new(Mutex::new(None));
        self.pares.lock().unwrap().insert(id.to_string(), Par { pc: pc.clone(), remb: remb.clone() });

        let sv = pc.add_track(self.video.clone() as Arc<dyn TrackLocal + Send + Sync>).await.map_err(|e| e.to_string())?;
        let sa = pc.add_track(self.audio.clone() as Arc<dyn TrackLocal + Send + Sync>).await.map_err(|e| e.to_string())?;
        // RTCP de quem assiste: quadro-chave e banda.
        let ponte = self.ponte.clone();
        tokio::spawn(async move {
            while let Ok((pacotes, _)) = sv.read_rtcp().await {
                for p in pacotes {
                    let a = p.as_any();
                    if a.downcast_ref::<PictureLossIndication>().is_some() || a.downcast_ref::<FullIntraRequest>().is_some() {
                        ponte.quadro_chave();
                    } else if let Some(r) = a.downcast_ref::<ReceiverEstimatedMaximumBitrate>() {
                        *remb.lock().unwrap() = Some(((r.bitrate / 1000.0) as u32, Instant::now()));
                    }
                }
            }
        });
        tokio::spawn(async move { while sa.read_rtcp().await.is_ok() {} });

        let (ponte, idc) = (self.ponte.clone(), id.to_string());
        pc.on_ice_candidate(Box::new(move |c: Option<RTCIceCandidate>| {
            let (ponte, idc) = (ponte.clone(), idc.clone());
            Box::pin(async move {
                let Some(c) = c else { return };
                if let Ok(j) = c.to_json() {
                    ponte.sinal(&idc, json!({"kind": "ice", "candidate": {"candidate": j.candidate, "sdpMid": j.sdp_mid, "sdpMLineIndex": j.sdp_mline_index}}));
                }
            })
        }));
        let (eu, ide) = (Arc::downgrade(self), id.to_string());
        pc.on_peer_connection_state_change(Box::new(move |s: RTCPeerConnectionState| {
            let (eu, ide) = (eu.clone(), ide.clone());
            Box::pin(async move {
                let Some(eu) = eu.upgrade() else { return };
                match s {
                    RTCPeerConnectionState::Connected => {
                        eu.ponte.log(format!("conexao direta ligada ({ide})"));
                        eu.ponte.estado(&ide, true);
                        eu.ponte.quadro_chave();
                    }
                    RTCPeerConnectionState::Failed | RTCPeerConnectionState::Closed => {
                        if eu.tem(&ide) {
                            eu.ponte.log(format!("conexao direta terminou ({ide}): {s}"));
                            eu.fechar(&ide);
                            eu.ponte.estado(&ide, false);
                        }
                    }
                    _ => {}
                }
            })
        }));

        let oferta = pc.create_offer(None).await.map_err(|e| e.to_string())?;
        pc.set_local_description(oferta).await.map_err(|e| e.to_string())?;
        let local = pc.local_description().await.ok_or("sem descricao local")?;
        self.ponte.sinal(id, json!({"kind": "sdp", "sdp": {"type": "offer", "sdp": local.sdp}}));
        Ok(())
    }

    /// Resposta / caminho de rede vindos de quem assiste.
    pub fn sinal_de(self: &Arc<Self>, id: &str, v: &Value) {
        let Some(pc) = self.pares.lock().unwrap().get(id).map(|p| p.pc.clone()) else { return };
        let eu = self.clone();
        let id = id.to_string();
        let v = v.clone();
        self.rt.spawn(async move {
            let r: Result<(), String> = async {
                match v["kind"].as_str() {
                    Some("sdp") if v["sdp"]["type"] == "answer" => {
                        let sdp = v["sdp"]["sdp"].as_str().ok_or("resposta sem sdp")?.to_string();
                        let d = RTCSessionDescription::answer(sdp).map_err(|e| e.to_string())?;
                        pc.set_remote_description(d).await.map_err(|e| e.to_string())
                    }
                    Some("ice") => {
                        let c = &v["candidate"];
                        let cand = c["candidate"].as_str().unwrap_or("").to_string();
                        if cand.is_empty() {
                            return Ok(()); // fim dos caminhos
                        }
                        let init = RTCIceCandidateInit {
                            candidate: cand,
                            sdp_mid: c["sdpMid"].as_str().map(String::from),
                            sdp_mline_index: c["sdpMLineIndex"].as_u64().map(|x| x as u16),
                            username_fragment: c["usernameFragment"].as_str().map(String::from),
                        };
                        pc.add_ice_candidate(init).await.map_err(|e| e.to_string())
                    }
                    _ => Ok(()),
                }
            }
            .await;
            if let Err(e) = r {
                eu.ponte.log(format!("[AVISO] sinal da conexao direta ({id}): {e}"));
            }
        });
    }

    pub fn fechar(&self, id: &str) {
        if let Some(p) = self.pares.lock().unwrap().remove(id) {
            self.rt.spawn(async move {
                let _ = p.pc.close().await;
            });
        }
    }

    pub fn fechar_todos(&self) {
        let ids: Vec<String> = self.pares.lock().unwrap().keys().cloned().collect();
        for id in ids {
            self.fechar(&id);
        }
    }
}
