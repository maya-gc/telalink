//! Conversao da imagem capturada (BGRA) para NV12, o formato dos codificadores.
//!   - ConversorGpu: D3D11 Video Processor - converte e reduz NA PLACA DE VIDEO,
//!     sem passar pela memoria do PC (o caminho leve).
//!   - LeitorCpu: copia para a memoria (reserva, quando a GPU nao tem video).

use super::d3d::D3d;
use super::Ctx;
pub use crate::midia::cor::bgra_para_nv12;
use std::mem::ManuallyDrop;
use windows::core::Interface;
use windows::Win32::Foundation::{BOOL, RECT};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC};

fn textura(d3d: &D3d, w: u32, h: u32, formato: DXGI_FORMAT, bind: u32, uso: D3D11_USAGE, cpu: u32) -> Result<ID3D11Texture2D, String> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: formato,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: uso,
        BindFlags: bind,
        CPUAccessFlags: cpu,
        MiscFlags: 0,
    };
    let mut t = None;
    unsafe { d3d.dev.CreateTexture2D(&desc, None, Some(&mut t)) }.ctx("CreateTexture2D")?;
    t.ok_or_else(|| "CreateTexture2D sem textura".to_string())
}

/// Textura BGRA com uma imagem pronta (o cartao "pausado"), para o caminho da GPU.
pub fn textura_com(d3d: &D3d, w: u32, h: u32, bgra: &[u8]) -> Result<ID3D11Texture2D, String> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: 0,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let dados = D3D11_SUBRESOURCE_DATA { pSysMem: bgra.as_ptr() as *const _, SysMemPitch: w * 4, SysMemSlicePitch: 0 };
    let mut t = None;
    unsafe { d3d.dev.CreateTexture2D(&desc, Some(&dados), Some(&mut t)) }.ctx("CreateTexture2D (cartao)")?;
    t.ok_or_else(|| "CreateTexture2D sem textura".to_string())
}

pub struct ConversorGpu {
    src: (u32, u32),
    vctx: ID3D11VideoContext,
    vp: ID3D11VideoProcessor,
    entrada: ID3D11Texture2D,
    entrada_vista: ID3D11VideoProcessorInputView,
    saidas: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
}

impl ConversorGpu {
    pub fn novo(d3d: &D3d, src: (u32, u32), dst: (u32, u32), n: usize) -> Result<Self, String> {
        if !d3d.video {
            return Err("placa de video sem processamento de video".into());
        }
        let vdev: ID3D11VideoDevice = d3d.dev.cast().ctx("ID3D11VideoDevice")?;
        let vctx: ID3D11VideoContext = d3d.ctx.cast().ctx("ID3D11VideoContext")?;
        let taxa = DXGI_RATIONAL { Numerator: 60, Denominator: 1 };
        let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: taxa,
            InputWidth: src.0,
            InputHeight: src.1,
            OutputFrameRate: taxa,
            OutputWidth: dst.0,
            OutputHeight: dst.1,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        };
        let en = unsafe { vdev.CreateVideoProcessorEnumerator(&desc) }.ctx("CreateVideoProcessorEnumerator")?;
        let vp = unsafe { vdev.CreateVideoProcessor(&en, 0) }.ctx("CreateVideoProcessor")?;

        // Copia do quadro capturado (o do Windows volta para a fila na hora).
        let bind = (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32;
        let entrada = textura(d3d, src.0, src.1, DXGI_FORMAT_B8G8R8A8_UNORM, bind, D3D11_USAGE_DEFAULT, 0)?;
        let vdesc_in = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: 0 } },
        };
        let mut entrada_vista = None;
        unsafe { vdev.CreateVideoProcessorInputView(&entrada, &en, &vdesc_in, Some(&mut entrada_vista)) }.ctx("CreateVideoProcessorInputView")?;

        let vdesc_out = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 } },
        };
        let mut saidas = Vec::with_capacity(n);
        for _ in 0..n {
            let t = textura(d3d, dst.0, dst.1, DXGI_FORMAT_NV12, D3D11_BIND_RENDER_TARGET.0 as u32, D3D11_USAGE_DEFAULT, 0)?;
            let mut v = None;
            unsafe { vdev.CreateVideoProcessorOutputView(&t, &en, &vdesc_out, Some(&mut v)) }.ctx("CreateVideoProcessorOutputView")?;
            saidas.push((t, v.ok_or("sem output view")?));
        }

        unsafe {
            // Cores: entrada RGB 0-255; saida YCbCr BT.709 16-235 (o padrao de video).
            vctx.VideoProcessorSetStreamColorSpace(&vp, 0, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 });
            vctx.VideoProcessorSetOutputColorSpace(&vp, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0b100 | (1 << 4) });
            let r_in = RECT { left: 0, top: 0, right: src.0 as i32, bottom: src.1 as i32 };
            let r_out = RECT { left: 0, top: 0, right: dst.0 as i32, bottom: dst.1 as i32 };
            vctx.VideoProcessorSetStreamSourceRect(&vp, 0, BOOL::from(true), Some(&r_in));
            vctx.VideoProcessorSetStreamDestRect(&vp, 0, BOOL::from(true), Some(&r_out));
            vctx.VideoProcessorSetOutputTargetRect(&vp, BOOL::from(true), Some(&r_out));
            vctx.VideoProcessorSetStreamFrameFormat(&vp, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            vctx.VideoProcessorSetStreamAutoProcessingMode(&vp, 0, BOOL::from(false));
        }
        Ok(ConversorGpu { src, vctx, vp, entrada, entrada_vista: entrada_vista.ok_or("sem input view")?, saidas })
    }

    pub fn converter(&mut self, d3d: &D3d, capturada: &ID3D11Texture2D, i: usize) -> Result<(), String> {
        unsafe {
            // A textura capturada pode ser maior que o conteudo: copia so o conteudo.
            let caixa = D3D11_BOX { left: 0, top: 0, front: 0, right: self.src.0, bottom: self.src.1, back: 1 };
            d3d.ctx.CopySubresourceRegion(&self.entrada, 0, 0, 0, 0, capturada, 0, Some(&caixa));
            let mut fluxo = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: BOOL::from(true),
                pInputSurface: ManuallyDrop::new(Some(self.entrada_vista.clone())),
                ..Default::default()
            };
            let r = self.vctx.VideoProcessorBlt(&self.vp, &self.saidas[i].1, 0, std::slice::from_ref(&fluxo));
            ManuallyDrop::drop(&mut fluxo.pInputSurface);
            r.ctx("VideoProcessorBlt")
        }
    }

    pub fn textura(&self, i: usize) -> &ID3D11Texture2D {
        &self.saidas[i].0
    }
}

/// Reserva: le a imagem para a memoria (textura de leitura).
pub struct LeitorCpu {
    leitura: ID3D11Texture2D,
    w: u32,
    h: u32,
    buf: Vec<u8>,
}

impl LeitorCpu {
    pub fn novo(d3d: &D3d, src: (u32, u32)) -> Result<Self, String> {
        let leitura = textura(d3d, src.0, src.1, DXGI_FORMAT_B8G8R8A8_UNORM, 0, D3D11_USAGE_STAGING, D3D11_CPU_ACCESS_READ.0 as u32)?;
        Ok(LeitorCpu { leitura, w: src.0, h: src.1, buf: vec![0; (src.0 * src.1 * 4) as usize] })
    }

    pub fn passo(&self) -> usize {
        (self.w * 4) as usize
    }

    pub fn ler(&mut self, d3d: &D3d, capturada: &ID3D11Texture2D) -> Result<&[u8], String> {
        unsafe {
            // A textura capturada pode ser maior que o conteudo: copia so o conteudo.
            let caixa = D3D11_BOX { left: 0, top: 0, front: 0, right: self.w, bottom: self.h, back: 1 };
            d3d.ctx.CopySubresourceRegion(&self.leitura, 0, 0, 0, 0, capturada, 0, Some(&caixa));
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            d3d.ctx.Map(&self.leitura, 0, D3D11_MAP_READ, 0, Some(&mut m)).ctx("Map")?;
            let linha = (self.w * 4) as usize;
            let src = std::slice::from_raw_parts(m.pData as *const u8, m.RowPitch as usize * self.h as usize);
            for y in 0..self.h as usize {
                self.buf[y * linha..(y + 1) * linha].copy_from_slice(&src[y * m.RowPitch as usize..y * m.RowPitch as usize + linha]);
            }
            d3d.ctx.Unmap(&self.leitura, 0);
        }
        Ok(&self.buf)
    }
}

/// Quanto da imagem enviada esta preta (0..1) e o brilho medio (0..255), a
/// partir do plano Y de uma imagem NV12. Olha 1 a cada 4 pixels (rapido).
pub fn medir_preto(y: &[u8], w: usize, h: usize, passo: usize) -> (f32, f32) {
    let (mut pretos, mut soma, mut n) = (0u64, 0u64, 0u64);
    for lin in (0..h).step_by(4) {
        let Some(l) = y.get(lin * passo..lin * passo + w) else { break };
        for &v in l.iter().step_by(4) {
            pretos += (v < 24) as u64; // preto em faixa limitada = 16
            soma += v as u64;
            n += 1;
        }
    }
    if n == 0 {
        return (0.0, 0.0);
    }
    (pretos as f32 / n as f32, soma as f32 / n as f32)
}

/// Miniatura em tons de cinza (1/8 do tamanho) do plano Y - so no teste local.
pub fn miniatura(y: &[u8], w: usize, h: usize, passo: usize) -> (usize, usize, Vec<u8>) {
    let (mw, mh) = (w / 8, h / 8);
    let mut v = Vec::with_capacity(mw * mh);
    for lin in 0..mh {
        for col in 0..mw {
            v.push(y.get(lin * 8 * passo + col * 8).copied().unwrap_or(0));
        }
    }
    (mw, mh, v)
}

/// Diagnostico de "tela preta" no caminho da GPU: copia a imagem ja reduzida
/// (NV12) para a memoria e so le no segundo seguinte - a placa nunca espera.
pub struct Brilho {
    leitura: ID3D11Texture2D,
    w: u32,
    h: u32,
    copiada: bool,
    pub ultima_miniatura: Option<(usize, usize, Vec<u8>)>,
}

impl Brilho {
    pub fn novo(d3d: &D3d, w: u32, h: u32) -> Result<Self, String> {
        let leitura = textura(d3d, w, h, DXGI_FORMAT_NV12, 0, D3D11_USAGE_STAGING, D3D11_CPU_ACCESS_READ.0 as u32)?;
        Ok(Brilho { leitura, w, h, copiada: false, ultima_miniatura: None })
    }

    /// Le a copia anterior (se houver) e copia `atual` para a proxima leitura.
    pub fn medir(&mut self, d3d: &D3d, atual: &ID3D11Texture2D) -> Option<(f32, f32)> {
        let mut r = None;
        unsafe {
            if self.copiada {
                let mut m = D3D11_MAPPED_SUBRESOURCE::default();
                if d3d.ctx.Map(&self.leitura, 0, D3D11_MAP_READ, 0, Some(&mut m)).is_ok() {
                    let y = std::slice::from_raw_parts(m.pData as *const u8, m.RowPitch as usize * self.h as usize);
                    r = Some(medir_preto(y, self.w as usize, self.h as usize, m.RowPitch as usize));
                    if crate::midia::DIAGNOSTICO.load(std::sync::atomic::Ordering::Relaxed) {
                        self.ultima_miniatura = Some(miniatura(y, self.w as usize, self.h as usize, m.RowPitch as usize));
                    }
                    d3d.ctx.Unmap(&self.leitura, 0);
                }
            }
            d3d.ctx.CopyResource(&self.leitura, atual);
        }
        self.copiada = true;
        r
    }
}
