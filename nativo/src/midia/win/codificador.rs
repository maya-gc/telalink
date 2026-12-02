//! Codificador H.264 do Windows (Media Foundation):
//!   - `hardware`: o da placa de video - NVIDIA NVENC, AMD AMF ou Intel Quick
//!     Sync. Recebe a textura NV12 direto da GPU (sem copia para a memoria) e
//!     usa quase nada do processador. Esses codificadores sao "assincronos":
//!     pedem quadro (NeedInput) e avisam quando ha saida (HaveOutput).
//!   - `software`: o codificador do proprio Windows, pelo processador (reserva).
//! Configuracao para transmissao ao vivo: baixa latencia, banda constante,
//! sem quadros B. Quadro-chave SO quando alguem entra ou pede (um quadro-chave
//! e 10x maior que os outros: com um a cada poucos segundos, quem tem internet
//! justa via uma travadinha a cada um deles).
//!
//! Nenhum quadro se perde: tudo o que sai do codificador vai para uma fila
//! interna e so sai dela por `coletar` (antes, a saida que chegava enquanto um
//! quadro era enviado era descartada - imagem engasgando na placa de video).

use super::d3d::D3d;
use super::Ctx;
use std::collections::VecDeque;
use std::mem::ManuallyDrop;
use std::time::{Duration, Instant};
use windows::core::{Interface, GUID, VARIANT};
use windows::Win32::Foundation::BOOL;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;

pub enum Entrada<'a> {
    Textura(&'a ID3D11Texture2D),
    Memoria(&'a [u8]),
}

pub struct Saida {
    pub dados: Vec<u8>,
    pub chave: bool,
    pub ts_us: i64,
}

pub struct Codificador {
    mft: IMFTransform,
    ativador: Option<IMFActivate>,
    eventos: Option<IMFMediaEventGenerator>,
    codec: Option<ICodecAPI>,
    _gerente: Option<IMFDXGIDeviceManager>,
    pub nome: String,
    pub na_placa: bool,
    w: u32,
    h: u32,
    fps: u32,
    creditos: u32,
    fornece_amostras: bool,
    tam_saida: u32,
    cabecalho: Vec<u8>,
    fila: VecDeque<Saida>,
}

fn tipo_video(subtipo: &GUID, w: u32, h: u32, fps: u32) -> Result<IMFMediaType, String> {
    unsafe {
        let t = MFCreateMediaType().ctx("MFCreateMediaType")?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).ctx("MAJOR_TYPE")?;
        t.SetGUID(&MF_MT_SUBTYPE, subtipo).ctx("SUBTYPE")?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, ((w as u64) << 32) | h as u64).ctx("FRAME_SIZE")?;
        t.SetUINT64(&MF_MT_FRAME_RATE, ((fps as u64) << 32) | 1).ctx("FRAME_RATE")?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1).ctx("PIXEL_ASPECT_RATIO")?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32).ctx("INTERLACE_MODE")?;
        Ok(t)
    }
}

fn definir(c: &ICodecAPI, chave: &GUID, v: VARIANT) -> bool {
    unsafe { c.SetValue(chave, &v).is_ok() }
}

/// Quadro-chave automatico no maximo a cada 60 s; os outros so quando alguem pede.
const GOP_SEGUNDOS: u32 = 60;

/// Ajustes para transmissao ao vivo. Devolve quais o codificador aceitou (registro).
fn ajustes_de_codec(c: &ICodecAPI, fps: u32, kbps: u32, qualidade: u32) -> String {
    let r = [
        ("CBR", definir(c, &CODECAPI_AVEncCommonRateControlMode, VARIANT::from(eAVEncCommonRateControlMode_CBR.0 as u32))),
        ("banda", definir(c, &CODECAPI_AVEncCommonMeanBitRate, VARIANT::from(kbps * 1000))),
        ("baixa latencia", definir(c, &CODECAPI_AVLowLatencyMode, VARIANT::from(true))),
        ("GOP", definir(c, &CODECAPI_AVEncMPVGOPSize, VARIANT::from(GOP_SEGUNDOS * fps))),
        ("sem B", definir(c, &CODECAPI_AVEncMPVDefaultBPictureCount, VARIANT::from(0u32))),
        // Preset escolhido (0 = mais rapido .. 100 = mais capricho).
        ("qualidade", definir(c, &CODECAPI_AVEncCommonQualityVsSpeed, VARIANT::from(qualidade.min(100)))),
    ];
    r.iter().map(|(n, ok)| format!("{n}={}", if *ok { "ok" } else { "recusado" })).collect::<Vec<_>>().join(" ")
}

impl Codificador {
    /// Tenta cada codificador de placa de video instalado, do melhor para o pior.
    pub fn hardware(d3d: &D3d, w: u32, h: u32, fps: u32, kbps: u32, qualidade: u32, fabricante: Option<&str>) -> Result<Self, String> {
        let ativadores = enumerar(MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER)?;
        if ativadores.is_empty() {
            return Err("nenhum codificador H.264 de placa de video".into());
        }
        let mut erros = Vec::new();
        for a in ativadores {
            let nome = nome_de(&a);
            if let Some(f) = fabricante {
                if !nome.to_lowercase().contains(f) {
                    erros.push(format!("{nome}: nao e da placa escolhida"));
                    continue;
                }
            }
            match Self::configurar(Some(a.clone()), nome.clone(), Some(d3d), w, h, fps, kbps, qualidade) {
                Ok(c) => return Ok(c),
                Err(e) => {
                    unsafe {
                        let _ = a.ShutdownObject();
                    }
                    erros.push(format!("{nome}: {e}"));
                }
            }
        }
        Err(erros.join("; "))
    }

    /// Codificador por software do Windows (Microsoft H.264 Encoder).
    pub fn software(w: u32, h: u32, fps: u32, kbps: u32, qualidade: u32) -> Result<Self, String> {
        let ativadores = enumerar(MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_LOCALMFT | MFT_ENUM_FLAG_SORTANDFILTER)?;
        let mut erros = Vec::new();
        for a in ativadores {
            let nome = nome_de(&a);
            match Self::configurar(Some(a.clone()), nome.clone(), None, w, h, fps, kbps, qualidade) {
                Ok(c) => return Ok(c),
                Err(e) => erros.push(format!("{nome}: {e}")),
            }
        }
        Err(format!("nenhum codificador H.264 por software funcionou ({})", erros.join("; ")))
    }

    #[allow(clippy::too_many_arguments)]
    fn configurar(ativador: Option<IMFActivate>, nome: String, d3d: Option<&D3d>, w: u32, h: u32, fps: u32, kbps: u32, qualidade: u32) -> Result<Self, String> {
        unsafe {
            let mft: IMFTransform = ativador.as_ref().ok_or("sem ativador")?.ActivateObject().ctx("ActivateObject")?;
            let attrs = mft.GetAttributes().ok();
            let mut assincrono = false;
            if let Some(a) = &attrs {
                assincrono = a.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) == 1;
                if assincrono {
                    a.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1).ctx("ASYNC_UNLOCK")?;
                }
                let _ = a.SetUINT32(&MF_LOW_LATENCY, 1);
            }

            // Placa de video: entrega o mesmo dispositivo D3D11 (textura direto, sem copia).
            let mut gerente = None;
            if let Some(d3d) = d3d {
                let mut token = 0u32;
                MFCreateDXGIDeviceManager(&mut token, &mut gerente).ctx("MFCreateDXGIDeviceManager")?;
                let g = gerente.as_ref().ok_or("sem gerente DXGI")?;
                g.ResetDevice(&d3d.dev, token).ctx("ResetDevice")?;
                mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, g.as_raw() as usize).ctx("SET_D3D_MANAGER")?;
            }

            // Alguns codificadores (o do Windows, por exemplo) so aceitam o
            // intervalo de quadros-chave ANTES dos formatos; outros, depois. Vai nos dois.
            if let Ok(c) = mft.cast::<ICodecAPI>() {
                let ok = ajustes_de_codec(&c, fps, kbps, qualidade);
                crate::log!("ajustes do codificador (antes dos formatos): {ok}");
            }

            // Saida primeiro (regra dos codificadores), depois a entrada NV12.
            let saida = tipo_video(&MFVideoFormat_H264, w, h, fps)?;
            saida.SetUINT32(&MF_MT_AVG_BITRATE, kbps * 1000).ctx("AVG_BITRATE")?;
            // Intervalo maximo de quadros-chave tambem pelo formato (MF_MT_MAX_KEYFRAME_SPACING).
            let _ = saida.SetUINT32(&MF_MT_MAX_KEYFRAME_SPACING, GOP_SEGUNDOS * fps);
            let mut perfil_ok = false;
            for perfil in [eAVEncH264VProfile_High, eAVEncH264VProfile_Main, eAVEncH264VProfile_Base] {
                let _ = saida.SetUINT32(&MF_MT_MPEG2_PROFILE, perfil.0 as u32);
                if mft.SetOutputType(0, &saida, 0).is_ok() {
                    perfil_ok = true;
                    break;
                }
            }
            if !perfil_ok {
                return Err("nao aceitou H.264 nesse tamanho".into());
            }
            let entrada = tipo_video(&MFVideoFormat_NV12, w, h, fps)?;
            if mft.SetInputType(0, &entrada, 0).is_err() {
                // Alguns pedem que o tipo venha da lista deles.
                let mut ok = false;
                for i in 0..32 {
                    let Ok(t) = mft.GetInputAvailableType(0, i) else { break };
                    if t.GetGUID(&MF_MT_SUBTYPE).ok() == Some(MFVideoFormat_NV12) {
                        let _ = t.SetUINT64(&MF_MT_FRAME_SIZE, ((w as u64) << 32) | h as u64);
                        let _ = t.SetUINT64(&MF_MT_FRAME_RATE, ((fps as u64) << 32) | 1);
                        ok = mft.SetInputType(0, &t, 0).is_ok();
                        break;
                    }
                }
                if !ok {
                    return Err(format!("nao aceitou NV12 {w}x{h}"));
                }
            }

            let codec: Option<ICodecAPI> = mft.cast().ok();
            if let Some(c) = &codec {
                let ok = ajustes_de_codec(c, fps, kbps, qualidade);
                crate::log!("ajustes do codificador (depois dos formatos): {ok}");
            }

            let info = mft.GetOutputStreamInfo(0).ctx("GetOutputStreamInfo")?;
            let fornece = info.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32 != 0;

            // Avisos de inicio: alguns codificadores nao precisam e respondem erro; nao e fatal.
            for (msg, nome) in [(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, "BEGIN_STREAMING"), (MFT_MESSAGE_NOTIFY_START_OF_STREAM, "START_OF_STREAM")] {
                if let Err(e) = mft.ProcessMessage(msg, 0) {
                    crate::log!("[AVISO] {nome}: {e}");
                }
            }

            let eventos = if assincrono { Some(mft.cast::<IMFMediaEventGenerator>().ctx("IMFMediaEventGenerator")?) } else { None };
            crate::log!("codificador: {nome} (assincrono: {assincrono}, fornece amostras: {fornece})");
            Ok(Codificador {
                mft,
                ativador,
                eventos,
                codec,
                _gerente: gerente,
                na_placa: d3d.is_some(),
                nome,
                w,
                h,
                fps,
                creditos: 0,
                fornece_amostras: fornece,
                tam_saida: info.cbSize.max(w * h * 3 / 2),
                cabecalho: Vec::new(),
                fila: VecDeque::new(),
            })
        }
    }

    pub fn definir_banda(&self, kbps: u32) {
        if let Some(c) = &self.codec {
            definir(c, &CODECAPI_AVEncCommonMeanBitRate, VARIANT::from(kbps * 1000));
        }
    }

    /// Envia um quadro. Se o codificador da placa ainda esta ocupado, espera
    /// ate `espera_ms` por ele (em vez de jogar o quadro fora). Devolve false
    /// se mesmo assim nao deu.
    pub fn enviar(&mut self, e: Entrada, ts_us: i64, chave: bool, espera_ms: u64) -> Result<bool, String> {
        if self.eventos.is_some() {
            let ate = Instant::now() + Duration::from_millis(espera_ms);
            loop {
                self.bombear_eventos()?;
                if self.creditos > 0 || Instant::now() >= ate {
                    break;
                }
                std::thread::sleep(Duration::from_micros(500));
            }
            if self.creditos == 0 {
                return Ok(false);
            }
        }
        unsafe {
            let buffer = match e {
                Entrada::Textura(t) => {
                    let b = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, t, 0, BOOL::from(false)).ctx("MFCreateDXGISurfaceBuffer")?;
                    if let Ok(b2) = b.cast::<IMF2DBuffer>() {
                        if let Ok(n) = b2.GetContiguousLength() {
                            let _ = b.SetCurrentLength(n);
                        }
                    }
                    b
                }
                Entrada::Memoria(dados) => {
                    let b = MFCreateMemoryBuffer(dados.len() as u32).ctx("MFCreateMemoryBuffer")?;
                    let mut p = std::ptr::null_mut();
                    b.Lock(&mut p, None, None).ctx("Lock")?;
                    std::ptr::copy_nonoverlapping(dados.as_ptr(), p, dados.len());
                    b.Unlock().ctx("Unlock")?;
                    b.SetCurrentLength(dados.len() as u32).ctx("SetCurrentLength")?;
                    b
                }
            };
            let amostra = MFCreateSample().ctx("MFCreateSample")?;
            amostra.AddBuffer(&buffer).ctx("AddBuffer")?;
            amostra.SetSampleTime(ts_us * 10).ctx("SetSampleTime")?;
            amostra.SetSampleDuration(10_000_000 / self.fps.max(1) as i64).ctx("SetSampleDuration")?;
            if chave {
                if let Some(c) = &self.codec {
                    definir(c, &CODECAPI_AVEncVideoForceKeyFrame, VARIANT::from(1u32));
                }
            }
            let mut r = self.mft.ProcessInput(0, &amostra, 0);
            if self.eventos.is_none() && matches!(&r, Err(e) if e.code() == MF_E_NOTACCEPTING) {
                // Codificador por software com saida pendente: recolhe e tenta de novo.
                self.drenar_sincrono()?;
                r = self.mft.ProcessInput(0, &amostra, 0);
            }
            match r {
                Ok(()) => {
                    if self.eventos.is_some() {
                        self.creditos -= 1;
                    }
                    Ok(true)
                }
                Err(e) if e.code() == MF_E_NOTACCEPTING => Ok(false),
                Err(e) => Err(format!("ProcessInput: {e}")),
            }
        }
    }

    /// Recolhe o que ja saiu (espera ate `espera_ms` pelo primeiro resultado).
    pub fn coletar(&mut self, espera_ms: u64, f: &mut dyn FnMut(Saida)) -> Result<(), String> {
        let ate = Instant::now() + Duration::from_millis(espera_ms);
        loop {
            if self.eventos.is_some() {
                self.bombear_eventos()?;
            } else {
                self.drenar_sincrono()?;
            }
            if !self.fila.is_empty() || Instant::now() >= ate {
                break;
            }
            std::thread::sleep(Duration::from_micros(500));
        }
        while let Some(s) = self.fila.pop_front() {
            f(s);
        }
        Ok(())
    }

    fn bombear_eventos(&mut self) -> Result<usize, String> {
        let mut saidas = 0;
        let Some(ev) = self.eventos.clone() else { return Ok(0) };
        loop {
            let evento = match unsafe { ev.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                Ok(e) => e,
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(saidas),
                Err(e) => return Err(format!("GetEvent: {e}")),
            };
            let tipo = unsafe { evento.GetType() }.ctx("GetType")?;
            if tipo == METransformNeedInput.0 as u32 {
                self.creditos += 1;
            } else if tipo == METransformHaveOutput.0 as u32 {
                if let Some(s) = self.uma_saida()? {
                    saidas += 1;
                    self.fila.push_back(s);
                }
            }
        }
    }

    fn drenar_sincrono(&mut self) -> Result<usize, String> {
        let mut n = 0;
        while let Some(s) = self.uma_saida()? {
            n += 1;
            self.fila.push_back(s);
        }
        Ok(n)
    }

    fn uma_saida(&mut self) -> Result<Option<Saida>, String> {
        unsafe {
            let propria = if self.fornece_amostras {
                None
            } else {
                let s = MFCreateSample().ctx("MFCreateSample")?;
                s.AddBuffer(&MFCreateMemoryBuffer(self.tam_saida).ctx("MFCreateMemoryBuffer")?).ctx("AddBuffer")?;
                Some(s)
            };
            let mut buf = [MFT_OUTPUT_DATA_BUFFER { dwStreamID: 0, pSample: ManuallyDrop::new(propria), dwStatus: 0, pEvents: ManuallyDrop::new(None) }];
            let mut status = 0u32;
            let r = self.mft.ProcessOutput(0, &mut buf, &mut status);
            let amostra = ManuallyDrop::take(&mut buf[0].pSample);
            ManuallyDrop::drop(&mut buf[0].pEvents);
            match r {
                Ok(()) => {}
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    // O codificador mudou o formato de saida: aceita o novo e segue.
                    if let Ok(t) = self.mft.GetOutputAvailableType(0, 0) {
                        let _ = self.mft.SetOutputType(0, &t, 0);
                    }
                    self.cabecalho.clear();
                    return Ok(None);
                }
                Err(e) => return Err(format!("ProcessOutput: {e}")),
            }
            let Some(amostra) = amostra else { return Ok(None) };
            let ts_us = amostra.GetSampleTime().unwrap_or(0) / 10;
            let mut chave = amostra.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) == 1;
            let b = amostra.ConvertToContiguousBuffer().ctx("ConvertToContiguousBuffer")?;
            let mut p = std::ptr::null_mut();
            let mut len = 0u32;
            b.Lock(&mut p, None, Some(&mut len)).ctx("Lock")?;
            let mut dados = std::slice::from_raw_parts(p, len as usize).to_vec();
            b.Unlock().ctx("Unlock")?;

            let nals = tipos_nal(&dados);
            chave |= nals.contains(&5);
            if chave && !nals.contains(&7) {
                // Quem assiste precisa de SPS/PPS junto do quadro-chave.
                if self.cabecalho.is_empty() {
                    self.cabecalho = self.sequencia().unwrap_or_default();
                }
                if !self.cabecalho.is_empty() {
                    let mut com = self.cabecalho.clone();
                    com.extend_from_slice(&dados);
                    dados = com;
                }
            }
            Ok(Some(Saida { dados, chave, ts_us }))
        }
    }

    fn sequencia(&self) -> Option<Vec<u8>> {
        unsafe {
            let t = self.mft.GetOutputCurrentType(0).ok()?;
            let mut p = std::ptr::null_mut();
            let mut n = 0u32;
            t.GetAllocatedBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut p, &mut n).ok()?;
            let v = std::slice::from_raw_parts(p, n as usize).to_vec();
            CoTaskMemFree(Some(p as *const _));
            Some(v)
        }
    }
}

impl Drop for Codificador {
    fn drop(&mut self) {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            if let Some(a) = &self.ativador {
                let _ = a.ShutdownObject();
            }
        }
        let _ = (self.w, self.h);
    }
}

/// Tipos das unidades NAL num fluxo Annex B (00 00 01 / 00 00 00 01).
pub fn tipos_nal(d: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 3 < d.len() {
        if d[i] == 0 && d[i + 1] == 0 && d[i + 2] == 1 {
            out.push(d[i + 3] & 0x1f);
            i += 3;
        } else {
            i += 1;
        }
    }
    out
}

fn enumerar(flags: MFT_ENUM_FLAG) -> Result<Vec<IMFActivate>, String> {
    unsafe {
        let entrada = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_NV12 };
        let saida = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_H264 };
        let mut lista: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut n = 0u32;
        MFTEnumEx(MFT_CATEGORY_VIDEO_ENCODER, flags, Some(&entrada), Some(&saida), &mut lista, &mut n).ctx("MFTEnumEx")?;
        let mut out = Vec::new();
        if !lista.is_null() {
            for i in 0..n as usize {
                if let Some(a) = (*lista.add(i)).take() {
                    out.push(a);
                }
            }
            CoTaskMemFree(Some(lista as *const _));
        }
        crate::log!("codificadores H.264 encontrados ({:#x}): {}", flags.0, out.iter().map(nome_de).collect::<Vec<_>>().join(", "));
        Ok(out)
    }
}

fn nome_de(a: &IMFActivate) -> String {
    unsafe {
        let mut p = windows::core::PWSTR::null();
        let mut n = 0u32;
        if a.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut p, &mut n).is_ok() && !p.is_null() {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const _));
            return s;
        }
        "codificador H.264".into()
    }
}
