//! Som (WASAPI) codificado em Opus a 48 kHz estereo, blocos de 20 ms - o
//! mesmo formato que a pagina de quem assiste ja toca. Fontes:
//!   - todo o som do computador (saida padrao) ou de uma saida escolhida;
//!   - so o som de um programa (e dos filhos dele), como no Discord
//!     (Windows 10 2004+ / Windows 11: "process loopback");
//!   - microfone, somado ao resto (ou sozinho).
//! Mistura por relogio: sai um bloco a cada 20 ms mesmo quando nada toca
//! (silencio), entao o microfone nunca "some" quando o computador fica quieto.
//! Volume e mudo mudam ao vivo; trocar a fonte reabre so o som.

use super::{agora_us, Ctx};
use crate::hub::Hub;
use crate::midia::{Controle, Som};
use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use windows::core::{implement, IUnknown, Interface, HRESULT, HSTRING};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject};

const TAXA: u32 = 48_000;
const CANAIS: usize = 2;
const BLOCO: usize = 960; // 20 ms
/// Folga entre capturar e misturar (absorve a irregularidade dos dispositivos).
const FOLGA_QUADROS: u64 = TAXA as u64 * 40 / 1000;
/// Acima disso numa fonte, descarta o mais antigo (relogios diferentes).
const MAX_FILA: usize = TAXA as usize * CANAIS / 5; // 200 ms

/// Uma captura aberta (saida em loopback, programa ou microfone).
struct Entrada {
    cliente: IAudioClient,
    captura: IAudioCaptureClient,
    fila: VecDeque<f32>,
    /// Aviso de "chegou som" (obrigatorio no som por programa).
    evento: Option<HANDLE>,
    /// Quadros de som entregues de verdade pelo Windows (diagnostico).
    reais: u64,
}

fn formato() -> WAVEFORMATEX {
    WAVEFORMATEX {
        wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
        nChannels: CANAIS as u16,
        nSamplesPerSec: TAXA,
        nAvgBytesPerSec: TAXA * 8,
        nBlockAlign: 8,
        wBitsPerSample: 32,
        cbSize: 0,
    }
}

impl Entrada {
    /// `com_evento`: modo por aviso do Windows. O som por programa ("process
    /// loopback") SO entrega amostras assim - lido so por consulta, ele fica
    /// mudo para sempre (era o som sumindo ao escolher "so o programa").
    fn abrir(cliente: IAudioClient, loopback: bool, com_evento: bool) -> Result<Self, String> {
        unsafe {
            // Pede 48 kHz estereo em ponto flutuante; o Windows converte se o aparelho usar outro formato.
            let mut flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            if loopback {
                flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
            }
            if com_evento {
                flags |= AUDCLNT_STREAMFLAGS_EVENTCALLBACK;
            }
            cliente.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, &formato(), None).ctx("IAudioClient::Initialize")?;
            let evento = if com_evento {
                let e = CreateEventW(None, false, false, windows::core::PCWSTR::null()).ctx("CreateEventW")?;
                cliente.SetEventHandle(e).ctx("SetEventHandle")?;
                Some(e)
            } else {
                None
            };
            let captura: IAudioCaptureClient = cliente.GetService().ctx("IAudioCaptureClient")?;
            cliente.Start().ctx("Start")?;
            Ok(Entrada { cliente, captura, fila: VecDeque::with_capacity(MAX_FILA * 2), evento, reais: 0 })
        }
    }

    /// Le tudo o que chegou.
    fn ler(&mut self) -> Result<(), String> {
        unsafe {
            loop {
                let n = self.captura.GetNextPacketSize().ctx("GetNextPacketSize")?;
                if n == 0 {
                    break;
                }
                let mut p = std::ptr::null_mut();
                let mut quadros = 0u32;
                let mut flags = 0u32;
                self.captura.GetBuffer(&mut p, &mut quadros, &mut flags, None, None).ctx("GetBuffer")?;
                let amostras = quadros as usize * CANAIS;
                self.reais += quadros as u64;
                if flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || p.is_null() {
                    self.fila.extend(std::iter::repeat(0.0).take(amostras));
                } else {
                    self.fila.extend(std::slice::from_raw_parts(p as *const f32, amostras));
                }
                self.captura.ReleaseBuffer(quadros).ctx("ReleaseBuffer")?;
            }
        }
        if self.fila.len() > MAX_FILA {
            let excesso = self.fila.len() - MAX_FILA / 2;
            self.fila.drain(..excesso - excesso % CANAIS);
        }
        Ok(())
    }

    /// Soma `saida.len()` amostras desta fonte em `saida` (com ganho). Devolve
    /// false se faltou (completa com silencio).
    fn misturar(&mut self, saida: &mut [f32], ganho: f32) -> bool {
        let n = saida.len().min(self.fila.len());
        for (s, x) in saida.iter_mut().zip(self.fila.drain(..n)) {
            *s += x * ganho;
        }
        n == saida.len()
    }
}

impl Drop for Entrada {
    fn drop(&mut self) {
        unsafe {
            let _ = self.cliente.Stop();
            if let Some(e) = self.evento.take() {
                let _ = CloseHandle(e);
            }
        }
    }
}

fn enumerador() -> Result<IMMDeviceEnumerator, String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ctx("MMDeviceEnumerator")
    }
}

fn dispositivo(en: &IMMDeviceEnumerator, id: Option<&str>, fluxo: EDataFlow) -> Result<IMMDevice, String> {
    unsafe {
        match id {
            Some(id) if !id.is_empty() => en.GetDevice(&HSTRING::from(id)).map_err(|_| "o dispositivo de som escolhido nao esta mais conectado".to_string()),
            _ => en.GetDefaultAudioEndpoint(fluxo, eConsole).ctx("GetDefaultAudioEndpoint"),
        }
    }
}

// ------------------------------------------------------------------ programa
#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Pronto(isize);

impl IActivateAudioInterfaceCompletionHandler_Impl for Pronto_Impl {
    fn ActivateCompleted(&self, _op: Option<&IActivateAudioInterfaceAsyncOperation>) -> windows::core::Result<()> {
        unsafe {
            let _ = SetEvent(HANDLE(self.0 as *mut _));
        }
        Ok(())
    }
}

/// Mesmo formato de memoria do PROPVARIANT com VT_BLOB (64 bits), montado a mao
/// para nao depender de como cada versao do `windows` expoe o PROPVARIANT.
#[repr(C)]
struct VariantBlob {
    vt: u16,
    r1: u16,
    r2: u16,
    r3: u16,
    tamanho: u32,
    _alinhamento: u32,
    dados: *const u8,
}

/// Captura so o som de um processo (e dos filhos), sem o resto do computador.
fn cliente_do_programa(pid: u32) -> Result<IAudioClient, String> {
    unsafe {
        let params = AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: pid,
                    ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
                },
            },
        };
        let blob = VariantBlob {
            vt: 65, // VT_BLOB
            r1: 0,
            r2: 0,
            r3: 0,
            tamanho: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
            _alinhamento: 0,
            dados: &params as *const _ as *const u8,
        };
        let evento = CreateEventW(None, true, false, windows::core::PCWSTR::null()).ctx("CreateEventW")?;
        let pronto: IActivateAudioInterfaceCompletionHandler = Pronto(evento.0 as isize).into();
        let r = (|| {
            let op =
                ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, &IAudioClient::IID, Some(&blob as *const VariantBlob as *const _), &pronto)
                    .map_err(|e| format!("este Windows nao separa o som por programa (precisa do Windows 10 2004 ou mais novo): {e}"))?;
            if WaitForSingleObject(evento, 5000) != WAIT_OBJECT_0 {
                return Err("o Windows nao respondeu ao pedido do som do programa".to_string());
            }
            let mut hr = HRESULT(0);
            let mut iface: Option<IUnknown> = None;
            op.GetActivateResult(&mut hr, &mut iface).ctx("GetActivateResult")?;
            hr.ok().ctx("som do programa")?;
            iface.ok_or("som do programa: sem interface".to_string())?.cast::<IAudioClient>().ctx("IAudioClient")
        })();
        let _ = CloseHandle(evento);
        r
    }
}

// ------------------------------------------------------------------ laco
fn abrir_principal(en: &IMMDeviceEnumerator, som: &Som) -> Result<Option<(Entrada, String)>, String> {
    unsafe {
        Ok(match som {
            Som::Nenhum => None,
            Som::Computador => {
                let d = dispositivo(en, None, eRender)?;
                Some((Entrada::abrir(d.Activate(CLSCTX_ALL, None).ctx("Activate IAudioClient")?, true, false)?, "todo o som do computador".into()))
            }
            Som::Dispositivo { id, nome } => {
                let d = dispositivo(en, Some(id), eRender)?;
                Some((Entrada::abrir(d.Activate(CLSCTX_ALL, None).ctx("Activate IAudioClient")?, true, false)?, format!("som de {nome}")))
            }
            Som::Programa { pid, nome } => Some((Entrada::abrir(cliente_do_programa(*pid)?, true, true)?, format!("so o som de {nome}"))),
        })
    }
}

pub fn laco_som(hub: &Hub, c: &Controle) -> Result<(), String> {
    let op = c.opcoes();
    let versao = c.versao();
    let en = enumerador()?;
    let mut principal = abrir_principal(&en, &op.som)?;
    let mut mic = match &op.microfone {
        Some(id) => {
            let d = dispositivo(&en, Some(id), eCapture)?;
            Some(Entrada::abrir(unsafe { d.Activate(CLSCTX_ALL, None) }.ctx("Activate microfone")?, false, false)?)
        }
        None => None,
    };
    let descricao = match (&principal, &mic) {
        (None, None) => "sem som".to_string(),
        (Some((_, d)), None) => d.clone(),
        (None, Some(_)) => "so o microfone".to_string(),
        (Some((_, d)), Some(_)) => format!("{d} + microfone"),
    };
    hub.midia.lock().unwrap().som = descricao;
    if principal.is_none() && mic.is_none() {
        // Nada a enviar: so espera mudar a opcao.
        while c.rodando.load(Ordering::Relaxed) && c.versao() == versao {
            std::thread::sleep(Duration::from_millis(100));
        }
        return Ok(());
    }

    let mut cod = opus::Encoder::new(TAXA, opus::Channels::Stereo, opus::Application::Audio).map_err(|e| format!("Opus: {e}"))?;
    let _ = cod.set_bitrate(opus::Bitrate::Bits(128_000));
    let mut saida = vec![0u8; 4000];
    let mut bloco = vec![0f32; BLOCO * CANAIS];
    let inicio = Instant::now();
    let t0 = agora_us();
    let mut produzidos: u64 = 0; // quadros (amostras por canal) ja misturados
    let ganhos_de = |o: &crate::midia::Opcoes| {
        let g = |vol: u32, mudo: bool| if mudo || o.pausado { 0.0 } else { vol.min(200) as f32 / 100.0 };
        (g(o.volume, o.mudo), g(o.volume_mic, o.mic_mudo))
    };
    let mut ganhos = ganhos_de(&op);
    let mut versao_vista = versao;
    let mut reais_contados = 0u64;
    let mut nivel = 0f32;

    while c.rodando.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(10));
        // Fonte mudou: reabre o som (o video nao para).
        if c.versao() != versao_vista {
            versao_vista = c.versao();
            let o = c.opcoes();
            if o.som != op.som || o.microfone != op.microfone {
                return Ok(());
            }
            ganhos = ganhos_de(&o);
        }
        if let Some((e, _)) = principal.as_mut() {
            e.ler()?;
        }
        if let Some(e) = mic.as_mut() {
            e.ler()?;
        }
        let reais = principal.as_ref().map(|(e, _)| e.reais).unwrap_or(0) + mic.as_ref().map(|e| e.reais).unwrap_or(0);
        if reais != reais_contados {
            c.medidas.lock().unwrap().amostras_som_reais += reais - reais_contados;
            reais_contados = reais;
        }
        let alguem = hub.quantas_pessoas() > 0;
        let devidos = (inicio.elapsed().as_micros() as u64 * TAXA as u64 / 1_000_000).saturating_sub(FOLGA_QUADROS);
        while produzidos + BLOCO as u64 <= devidos {
            bloco.iter_mut().for_each(|x| *x = 0.0);
            let mut faltou = false;
            if let Some((e, _)) = principal.as_mut() {
                faltou |= !e.misturar(&mut bloco, ganhos.0);
            }
            if let Some(e) = mic.as_mut() {
                faltou |= !e.misturar(&mut bloco, ganhos.1);
            }
            let ts = t0 + (produzidos * 1_000_000 / TAXA as u64) as i64;
            produzidos += BLOCO as u64;
            // Ninguem assistindo: nao gasta processador codificando.
            if !alguem {
                continue;
            }
            let mut pico = 0f32;
            bloco.iter_mut().for_each(|x| {
                *x = x.clamp(-1.0, 1.0);
                pico = pico.max(x.abs());
            });
            let n = cod.encode_float(&bloco, &mut saida).map_err(|e| format!("Opus: {e}"))?;
            hub.enviar_audio(&saida[..n], ts, 20_000, TAXA, CANAIS as u32);
            nivel = (nivel * 0.95).max(pico);
            if produzidos % (BLOCO as u64 * 10) == 0 {
                hub.midia.lock().unwrap().nivel_som = nivel; // 5x por segundo, para o medidor da janela
            }
            let mut m = c.medidas.lock().unwrap();
            m.blocos_som += 1;
            m.pico_som = m.pico_som.max(pico);
            if pico > 0.003 {
                m.blocos_com_som += 1; // acima de -50 dB
            }
            // Loopback sem nada tocando nao entrega amostras: isso nao e falta.
            if faltou && principal.is_none() {
                m.faltas_som += 1;
            }
        }
    }
    Ok(())
}
