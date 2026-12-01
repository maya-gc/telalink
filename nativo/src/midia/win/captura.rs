//! Captura da tela pelo Windows Graphics Capture (a mesma API do OBS e do
//! Discord): a imagem fica na placa de video, sem copias para a memoria.
//! Tela parada = nenhum quadro novo = nada a fazer.

use super::d3d::D3d;
use super::Ctx;
use windows::core::Interface;
use windows::Graphics::Capture::{Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;

pub struct Quadro {
    _quadro: Direct3D11CaptureFrame,
    pub tex: ID3D11Texture2D,
    pub w: u32,
    pub h: u32,
}

pub struct Captura {
    pool: Direct3D11CaptureFramePool,
    sessao: GraphicsCaptureSession,
    tamanho: SizeInt32,
    winrt: IDirect3DDevice,
}

const FORMATO: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;

impl Captura {
    pub fn nova(d3d: &D3d, monitor: HMONITOR) -> Result<Self, String> {
        if !GraphicsCaptureSession::IsSupported().unwrap_or(false) {
            return Err("este Windows nao tem captura de tela moderna (precisa do Windows 10 1903 ou mais novo)".into());
        }
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().ctx("IGraphicsCaptureItemInterop")?;
        let item: GraphicsCaptureItem = unsafe { interop.CreateForMonitor(monitor) }.ctx("CreateForMonitor")?;
        let tamanho = item.Size().ctx("Size")?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&d3d.winrt, FORMATO, 2, tamanho).ctx("CreateFreeThreaded")?;
        let sessao = pool.CreateCaptureSession(&item).ctx("CreateCaptureSession")?;
        let _ = sessao.SetIsBorderRequired(false); // Windows 11: sem a borda amarela
        let _ = sessao.SetIsCursorCaptureEnabled(true);
        sessao.StartCapture().ctx("StartCapture")?;
        crate::log!("captura iniciada: {}x{}", tamanho.Width, tamanho.Height);
        Ok(Captura { pool, sessao, tamanho, winrt: d3d.winrt.clone() })
    }

    /// O quadro mais recente (descarta os intermediarios), ou None se a tela nao mudou.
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
            // Resolucao da tela mudou: refaz a fila de quadros no tamanho novo.
            self.tamanho = cs;
            drop(q);
            self.pool.Recreate(&self.winrt, FORMATO, 2, cs).ctx("Recreate")?;
            return Ok(None);
        }
        let superficie = q.Surface().ctx("Surface")?;
        let acesso: IDirect3DDxgiInterfaceAccess = superficie.cast().ctx("IDirect3DDxgiInterfaceAccess")?;
        let tex: ID3D11Texture2D = unsafe { acesso.GetInterface() }.ctx("GetInterface")?;
        Ok(Some(Quadro { _quadro: q, tex, w: cs.Width as u32, h: cs.Height as u32 }))
    }
}

impl Drop for Captura {
    fn drop(&mut self) {
        let _ = self.sessao.Close();
        let _ = self.pool.Close();
    }
}
