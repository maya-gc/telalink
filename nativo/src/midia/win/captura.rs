//! Captura pelo Windows Graphics Capture (a mesma API do OBS e do Discord):
//! a imagem fica na placa de video, sem copias para a memoria. Serve para uma
//! tela inteira ou para uma janela so.
//!
//! Sem travadas: o Windows AVISA quando ha quadro novo (FrameArrived -> evento),
//! em vez de o programa ficar perguntando num relogio fixo; e cada quadro leva
//! o HORARIO EM QUE FOI CAPTURADO (SystemRelativeTime), nao o horario em que
//! chegou ao codificador - quem assiste exibe no ritmo certo.

use super::d3d::D3d;
use super::{agora_us, Ctx};
use windows::core::Interface;
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject};
use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;

pub enum Alvo {
    Monitor(HMONITOR),
    Janela(HWND),
}

pub struct Quadro {
    _quadro: Direct3D11CaptureFrame,
    pub tex: ID3D11Texture2D,
    pub w: u32,
    pub h: u32,
    /// Horario da captura no relogio comum (`agora_us`).
    pub ts_us: i64,
}

pub struct Captura {
    pool: Direct3D11CaptureFramePool,
    sessao: GraphicsCaptureSession,
    tamanho: SizeInt32,
    winrt: IDirect3DDevice,
    evento: HANDLE,
    /// Desliga o aviso de quadro novo (o tipo do registro varia entre versoes do Windows SDK).
    remover_aviso: Option<Box<dyn FnOnce()>>,
}

const FORMATO: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;
const BUFFERS: i32 = 3;

/// Relogio do Windows (QPC) em microssegundos - o mesmo de SystemRelativeTime.
fn qpc_us() -> i64 {
    let (mut c, mut f) = (0i64, 0i64);
    unsafe {
        let _ = QueryPerformanceCounter(&mut c);
        let _ = QueryPerformanceFrequency(&mut f);
    }
    if f <= 0 {
        return 0;
    }
    ((c as i128 * 1_000_000) / f as i128) as i64
}

impl Captura {
    pub fn nova(d3d: &D3d, alvo: Alvo) -> Result<Self, String> {
        if !GraphicsCaptureSession::IsSupported().unwrap_or(false) {
            return Err("este Windows nao tem captura de tela moderna (precisa do Windows 10 1903 ou mais novo)".into());
        }
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().ctx("IGraphicsCaptureItemInterop")?;
        let item: GraphicsCaptureItem = match alvo {
            Alvo::Monitor(m) => unsafe { interop.CreateForMonitor(m) }.ctx("CreateForMonitor")?,
            Alvo::Janela(h) => unsafe { interop.CreateForWindow(h) }.map_err(|e| format!("nao deu para capturar essa janela ({e})"))?,
        };
        let tamanho = item.Size().ctx("Size")?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&d3d.winrt, FORMATO, BUFFERS, tamanho).ctx("CreateFreeThreaded")?;
        let evento = unsafe { CreateEventW(None, false, false, windows::core::PCWSTR::null()) }.ctx("CreateEventW")?;
        let e = evento.0 as isize;
        let remover_aviso: Option<Box<dyn FnOnce()>> = pool
            .FrameArrived(&TypedEventHandler::new(move |_, _| {
                unsafe {
                    let _ = SetEvent(HANDLE(e as *mut _));
                }
                Ok(())
            }))
            .ok()
            .map(|r| {
                let p = pool.clone();
                Box::new(move || {
                    let _ = p.RemoveFrameArrived(r);
                }) as Box<dyn FnOnce()>
            });
        let sessao = pool.CreateCaptureSession(&item).ctx("CreateCaptureSession")?;
        let _ = sessao.SetIsBorderRequired(false); // Windows 11: sem a borda amarela
        let _ = sessao.SetIsCursorCaptureEnabled(true);
        sessao.StartCapture().ctx("StartCapture")?;
        crate::log!("captura iniciada: {}x{} (aviso de quadro novo: {})", tamanho.Width, tamanho.Height, remover_aviso.is_some());
        Ok(Captura { pool, sessao, tamanho, winrt: d3d.winrt.clone(), evento, remover_aviso })
    }

    /// Espera ate `ms` por um quadro novo. true = chegou (ou nao da para saber).
    pub fn esperar(&self, ms: u32) -> bool {
        if self.remover_aviso.is_none() {
            std::thread::sleep(std::time::Duration::from_millis(ms.min(4) as u64));
            return true;
        }
        unsafe { WaitForSingleObject(self.evento, ms) == WAIT_OBJECT_0 }
    }

    /// O quadro mais recente (descarta os intermediarios), ou None se nada mudou.
    pub fn proximo(&mut self) -> Result<Option<Quadro>, String> {
        let mut ultimo = None;
        while let Ok(q) = self.pool.TryGetNextFrame() {
            ultimo = Some(q);
        }
        let Some(q) = ultimo else { return Ok(None) };
        let cs = q.ContentSize().ctx("ContentSize")?;
        if cs.Width <= 0 || cs.Height <= 0 {
            return Ok(None);
        }
        if cs.Width != self.tamanho.Width || cs.Height != self.tamanho.Height {
            // Tela/janela mudou de tamanho: refaz a fila de quadros no tamanho novo.
            self.tamanho = cs;
            drop(q);
            self.pool.Recreate(&self.winrt, FORMATO, BUFFERS, cs).ctx("Recreate")?;
            return Ok(None);
        }
        // Horario da captura -> relogio comum (com protecao contra valores absurdos).
        let agora = agora_us();
        let ts_us = match q.SystemRelativeTime() {
            Ok(t) => {
                let idade = qpc_us() - t.Duration / 10;
                if (0..500_000).contains(&idade) {
                    agora - idade
                } else {
                    agora
                }
            }
            Err(_) => agora,
        };
        let superficie = q.Surface().ctx("Surface")?;
        let acesso: IDirect3DDxgiInterfaceAccess = superficie.cast().ctx("IDirect3DDxgiInterfaceAccess")?;
        let tex: ID3D11Texture2D = unsafe { acesso.GetInterface() }.ctx("GetInterface")?;
        Ok(Some(Quadro { _quadro: q, tex, w: cs.Width as u32, h: cs.Height as u32, ts_us }))
    }
}

impl Drop for Captura {
    fn drop(&mut self) {
        if let Some(f) = self.remover_aviso.take() {
            f();
        }
        let _ = self.sessao.Close();
        let _ = self.pool.Close();
        unsafe {
            let _ = CloseHandle(self.evento);
        }
    }
}
