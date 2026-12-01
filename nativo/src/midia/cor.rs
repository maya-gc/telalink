//! Conversao BGRA -> NV12 (BT.709, faixa de TV 16-235) com redimensionamento,
//! para o caminho de reserva (quando nao ha conversao na placa de video).
//! NV12: plano Y (w*h) seguido de U e V intercalados (w*h/2).

/// `passo`: bytes por linha da imagem de origem (pode ser maior que w*4).
pub fn bgra_para_nv12(src: &[u8], sw: u32, sh: u32, passo: usize, dst: &mut [u8], dw: u32, dh: u32) {
    let (sw, sh, dw, dh) = (sw as usize, sh as usize, dw as usize, dh as usize);
    if sw == 0 || sh == 0 || dw < 2 || dh < 2 || dst.len() < dw * dh * 3 / 2 {
        return;
    }
    // Mapeia cada coluna/linha do destino para a origem (ponto mais proximo).
    let mapa_x: Vec<usize> = (0..dw).map(|x| ((x * 2 + 1) * sw / (dw * 2)).min(sw - 1) * 4).collect();
    let mapa_y: Vec<usize> = (0..dh).map(|y| ((y * 2 + 1) * sh / (dh * 2)).min(sh - 1) * passo).collect();
    let (plano_y, plano_uv) = dst.split_at_mut(dw * dh);
    for (y, linha_y) in plano_y.chunks_exact_mut(dw).enumerate().take(dh) {
        let base = mapa_y[y];
        for (x, saida) in linha_y.iter_mut().enumerate() {
            let p = base + mapa_x[x];
            let (b, g, r) = (src[p] as i32, src[p + 1] as i32, src[p + 2] as i32);
            *saida = ((47 * r + 157 * g + 16 * b + 4096 + 128) >> 8).clamp(16, 235) as u8;
        }
    }
    for y in 0..dh / 2 {
        let (l0, l1) = (mapa_y[y * 2], mapa_y[y * 2 + 1]);
        let linha = &mut plano_uv[y * dw..y * dw + dw];
        for x in 0..dw / 2 {
            let (c0, c1) = (mapa_x[x * 2], mapa_x[x * 2 + 1]);
            let (mut r, mut g, mut b) = (0i32, 0i32, 0i32);
            for p in [l0 + c0, l0 + c1, l1 + c0, l1 + c1] {
                b += src[p] as i32;
                g += src[p + 1] as i32;
                r += src[p + 2] as i32;
            }
            let (r, g, b) = (r / 4, g / 4, b / 4);
            linha[x * 2] = ((-26 * r - 86 * g + 112 * b + 32768 + 128) >> 8).clamp(16, 240) as u8;
            linha[x * 2 + 1] = ((112 * r - 102 * g - 10 * b + 32768 + 128) >> 8).clamp(16, 240) as u8;
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn cor(r: u8, g: u8, b: u8, w: u32, h: u32) -> Vec<u8> {
        (0..w * h).flat_map(|_| [b, g, r, 255]).collect()
    }

    #[test]
    fn cores_basicas_bt709() {
        let (w, h) = (4u32, 4u32);
        let mut out = vec![0u8; (w * h * 3 / 2) as usize];
        bgra_para_nv12(&cor(0, 0, 0, w, h), w, h, (w * 4) as usize, &mut out, w, h);
        assert_eq!((out[0], out[16], out[17]), (16, 128, 128), "preto");
        bgra_para_nv12(&cor(255, 255, 255, w, h), w, h, (w * 4) as usize, &mut out, w, h);
        assert_eq!((out[0], out[16], out[17]), (235, 128, 128), "branco");
        bgra_para_nv12(&cor(255, 0, 0, w, h), w, h, (w * 4) as usize, &mut out, w, h);
        let (y, u, v) = (out[0] as i32, out[16] as i32, out[17] as i32);
        assert!((y - 63).abs() <= 1 && (u - 102).abs() <= 1 && (v - 240).abs() <= 1, "vermelho: {y} {u} {v}");
    }

    #[test]
    fn reduz_mantendo_metades() {
        // Metade esquerda preta, direita branca; reduz 8x4 -> 4x2.
        let (sw, sh) = (8u32, 4u32);
        let src: Vec<u8> = (0..sh).flat_map(|_| (0..sw).flat_map(|x| if x < 4 { [0, 0, 0, 255] } else { [255, 255, 255, 255] })).collect();
        let mut out = vec![0u8; 4 * 2 * 3 / 2];
        bgra_para_nv12(&src, sw, sh, (sw * 4) as usize, &mut out, 4, 2);
        assert_eq!(&out[0..4], &[16, 16, 235, 235]);
    }

    #[test]
    fn passo_maior_que_a_linha() {
        let (w, h, passo) = (2u32, 2u32, 16usize);
        let mut src = vec![0u8; passo * 2];
        for y in 0..2 {
            for x in 0..2 {
                src[y * passo + x * 4..y * passo + x * 4 + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
        let mut out = vec![0u8; 6];
        bgra_para_nv12(&src, w, h, passo, &mut out, w, h);
        assert_eq!(&out[0..4], &[235; 4]);
    }
}
