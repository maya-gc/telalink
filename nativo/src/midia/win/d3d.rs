//! Dispositivo Direct3D 11 compartilhado por captura, conversao e codificador.

use super::Ctx;
use windows::core::Interface;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Win32::Foundation::{BOOL, HMODULE};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_11_0,
    D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_FLAG,
    D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIDevice, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE};
use windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice;

pub struct D3d {
    pub dev: ID3D11Device,
    pub ctx: ID3D11DeviceContext,
    pub winrt: IDirect3DDevice,
    pub gpu: String,
    pub video: bool,
}

/// A placa de video de verdade com mais memoria propria. Importante em PCs com
/// adaptadores virtuais (Parsec, Meta Quest, area de trabalho remota): o
/// adaptador "padrao" pode ser um deles, sem codificador de video - e tudo
/// cairia no processador, com travadas.
fn melhor_adaptador(fabricante: Option<&str>) -> Option<(IDXGIAdapter, String)> {
    unsafe {
        let f: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut melhor: Option<(IDXGIAdapter, String, usize)> = None;
        let mut todos = Vec::new();
        for i in 0..16 {
            let Ok(a) = f.EnumAdapters1(i) else { break };
            let Ok(d) = a.GetDesc1() else { continue };
            let nome = String::from_utf16_lossy(&d.Description).trim_end_matches('\0').trim().to_string();
            let mb = d.DedicatedVideoMemory / (1024 * 1024);
            todos.push(format!("{nome} ({mb} MB)"));
            if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 || d.DedicatedVideoMemory == 0 {
                continue;
            }
            // Placa escolhida nas Configuracoes (ex.: so Intel); sem ela, a de mais memoria.
            if let Some(f) = fabricante {
                let n = nome.to_lowercase();
                let ok = match f {
                    "amd" => n.contains("amd") || n.contains("radeon"),
                    outro => n.contains(outro),
                };
                if !ok {
                    continue;
                }
            }
            if melhor.as_ref().map(|m| d.DedicatedVideoMemory > m.2).unwrap_or(true) {
                if let Ok(base) = a.cast::<IDXGIAdapter>() {
                    melhor = Some((base, nome, d.DedicatedVideoMemory));
                }
            }
        }
        crate::log!("placas de video: {}", todos.join("; "));
        melhor.map(|(a, n, _)| (a, n))
    }
}

fn criar(
    adaptador: Option<&IDXGIAdapter>,
    tipo: D3D_DRIVER_TYPE,
    flags: D3D11_CREATE_DEVICE_FLAG,
) -> windows::core::Result<(ID3D11Device, ID3D11DeviceContext)> {
    let mut dev = None;
    let mut ctx = None;
    unsafe {
        D3D11CreateDevice(
            adaptador,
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
    pub fn novo(fabricante: Option<&str>) -> Result<Self, String> {
        // 1) a melhor placa de video, com suporte a video (conversao e codificacao
        //    na GPU); 2) a placa padrao com video; 3) placa basica; 4) WARP
        //    (software) - so para nao parar.
        let melhor = melhor_adaptador(fabricante).or_else(|| melhor_adaptador(None));
        let video_flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
        let mut tentativas = Vec::new();
        if let Some((a, nome)) = &melhor {
            crate::log!("placa escolhida: {nome}");
            tentativas.push((Some(a.clone()), D3D_DRIVER_TYPE_UNKNOWN, video_flags, true));
        }
        tentativas.push((None, D3D_DRIVER_TYPE_HARDWARE, video_flags, true));
        tentativas.push((None, D3D_DRIVER_TYPE_HARDWARE, D3D11_CREATE_DEVICE_BGRA_SUPPORT, false));
        tentativas.push((None, D3D_DRIVER_TYPE_WARP, D3D11_CREATE_DEVICE_BGRA_SUPPORT, false));
        let mut ultimo_erro = String::new();
        for (adaptador, tipo, flags, video) in tentativas {
            match criar(adaptador.as_ref(), tipo, flags) {
                Ok((dev, ctx)) => {
                    // Captura, conversao e Media Foundation usam o mesmo dispositivo.
                    if let Ok(mt) = dev.cast::<ID3D11Multithread>() {
                        unsafe {
                            let _ = mt.SetMultithreadProtected(BOOL::from(true));
                        }
                    }
                    let dxgi: IDXGIDevice = dev.cast().ctx("IDXGIDevice")?;
                    // Jogo pesado ocupando 100% da placa: a conversao/codificacao do TelaLink
                    // passa na frente (como o OBS faz). Sem permissao, o Windows ignora.
                    unsafe {
                        let _ = dxgi.SetGPUThreadPriority(7);
                    }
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
