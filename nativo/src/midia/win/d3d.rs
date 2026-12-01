//! Dispositivo Direct3D 11 compartilhado por captura, conversao e codificador.

use super::Ctx;
use windows::core::Interface;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Win32::Foundation::{BOOL, HMODULE};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_FLAG,
    D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice;

pub struct D3d {
    pub dev: ID3D11Device,
    pub ctx: ID3D11DeviceContext,
    pub winrt: IDirect3DDevice,
    pub gpu: String,
    pub video: bool,
}

fn criar(tipo: D3D_DRIVER_TYPE, flags: D3D11_CREATE_DEVICE_FLAG) -> windows::core::Result<(ID3D11Device, ID3D11DeviceContext)> {
    let mut dev = None;
    let mut ctx = None;
    unsafe {
        D3D11CreateDevice(
            None,
            tipo,
            HMODULE::default(),
            flags,
            Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_0]),
            D3D11_SDK_VERSION,
            Some(&mut dev),
            None,
            Some(&mut ctx),
        )?;
    }
    Ok((dev.unwrap(), ctx.unwrap()))
}

impl D3d {
    pub fn novo() -> Result<Self, String> {
        // 1) placa de video com suporte a video (conversao e codificacao na GPU);
        // 2) placa de video basica; 3) WARP (software) - so para nao parar.
        let tentativas = [
            (D3D_DRIVER_TYPE_HARDWARE, D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT, true),
            (D3D_DRIVER_TYPE_HARDWARE, D3D11_CREATE_DEVICE_BGRA_SUPPORT, false),
            (D3D_DRIVER_TYPE_WARP, D3D11_CREATE_DEVICE_BGRA_SUPPORT, false),
        ];
        let mut ultimo_erro = String::new();
        for (tipo, flags, video) in tentativas {
            match criar(tipo, flags) {
                Ok((dev, ctx)) => {
                    // Captura, conversao e Media Foundation usam o mesmo dispositivo.
                    if let Ok(mt) = dev.cast::<ID3D11Multithread>() {
                        unsafe {
                            let _ = mt.SetMultithreadProtected(BOOL::from(true));
                        }
                    }
                    let dxgi: IDXGIDevice = dev.cast().ctx("IDXGIDevice")?;
                    let gpu = unsafe { dxgi.GetAdapter().and_then(|a| a.GetDesc()) }
                        .map(|d| String::from_utf16_lossy(&d.Description).trim_end_matches('\0').trim().to_string())
                        .unwrap_or_default();
                    let insp = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }.ctx("CreateDirect3D11DeviceFromDXGIDevice")?;
                    let winrt: IDirect3DDevice = insp.cast().ctx("IDirect3DDevice")?;
                    crate::log!("GPU: {gpu} (video: {video})");
                    return Ok(D3d { dev, ctx, winrt, gpu, video });
                }
                Err(e) => ultimo_erro = e.to_string(),
            }
        }
        Err(format!("Direct3D 11 indisponivel: {ultimo_erro}"))
    }
}
