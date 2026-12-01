//! Som do computador (WASAPI loopback: o que sai nas caixas/fones) codificado
//! em Opus a 48 kHz estereo, em blocos de 20 ms - o mesmo formato que a pagina
//! de quem assiste ja toca.

use super::{agora_us, Ctx};
use crate::hub::Hub;
use crate::midia::Controle;
use std::sync::atomic::Ordering;
use std::time::Duration;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};

const TAXA: u32 = 48_000;
const CANAIS: usize = 2;
const BLOCO: usize = 960; // 20 ms

pub fn laco_som(hub: &Hub, c: &Controle) -> Result<(), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ctx("MMDeviceEnumerator")?;
        let disp = en.GetDefaultAudioEndpoint(eRender, eConsole).ctx("GetDefaultAudioEndpoint")?;
        let cliente: IAudioClient = disp.Activate(CLSCTX_ALL, None).ctx("Activate IAudioClient")?;
        // Pede 48 kHz estereo em ponto flutuante; o Windows converte se a placa usar outro formato.
        let formato = WAVEFORMATEX {
            wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
            nChannels: CANAIS as u16,
            nSamplesPerSec: TAXA,
            nAvgBytesPerSec: TAXA * 8,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        cliente
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                2_000_000, // 200 ms de folga
                0,
                &formato,
                None,
            )
            .ctx("IAudioClient::Initialize")?;
        let captura: IAudioCaptureClient = cliente.GetService().ctx("IAudioCaptureClient")?;
        cliente.Start().ctx("Start")?;
        hub.midia.lock().unwrap().som = "som do computador".into();

        let mut cod = opus::Encoder::new(TAXA, opus::Channels::Stereo, opus::Application::Audio).map_err(|e| format!("Opus: {e}"))?;
        let _ = cod.set_bitrate(opus::Bitrate::Bits(128_000));
        let mut acumulado: Vec<f32> = Vec::with_capacity(TAXA as usize * CANAIS);
        let mut saida = vec![0u8; 4000];

        let r = (|| -> Result<(), String> {
            while c.rodando.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(10));
                loop {
                    let n = captura.GetNextPacketSize().ctx("GetNextPacketSize")?;
                    if n == 0 {
                        break;
                    }
                    let mut p = std::ptr::null_mut();
                    let mut quadros = 0u32;
                    let mut flags = 0u32;
                    captura.GetBuffer(&mut p, &mut quadros, &mut flags, None, None).ctx("GetBuffer")?;
                    let amostras = quadros as usize * CANAIS;
                    if flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || p.is_null() {
                        acumulado.extend(std::iter::repeat(0.0).take(amostras));
                    } else {
                        acumulado.extend_from_slice(std::slice::from_raw_parts(p as *const f32, amostras));
                    }
                    captura.ReleaseBuffer(quadros).ctx("ReleaseBuffer")?;
                }
                // Ninguem assistindo: descarta (nao gasta processador codificando).
                if hub.quantas_pessoas() == 0 {
                    acumulado.clear();
                    continue;
                }
                let agora = agora_us();
                let total_quadros = acumulado.len() / CANAIS;
                let blocos = total_quadros / BLOCO;
                for k in 0..blocos {
                    let bloco = &acumulado[k * BLOCO * CANAIS..(k + 1) * BLOCO * CANAIS];
                    let n = cod.encode_float(bloco, &mut saida).map_err(|e| format!("Opus: {e}"))?;
                    // Horario do inicio deste bloco (o fim do acumulado e "agora").
                    let ts = agora - ((total_quadros - k * BLOCO) as i64 * 1_000_000 / TAXA as i64);
                    hub.enviar_audio(&saida[..n], ts, 20_000, TAXA, CANAIS as u32);
                }
                acumulado.drain(..blocos * BLOCO * CANAIS);
            }
            Ok(())
        })();
        let _ = cliente.Stop();
        r
    }
}
