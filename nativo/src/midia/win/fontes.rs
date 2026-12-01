//! Listas para escolher na janela: janelas abertas, programas (para "so o som
//! deste programa") e dispositivos de som (saidas e microfones).

use super::super::ItemLista;
use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM, TRUE};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Media::Audio::{eCapture, eRender, IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ};
use windows::Win32::System::Threading::{GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindow, GetWindowLongW, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, GWL_EXSTYLE, GW_OWNER,
    WS_EX_TOOLWINDOW,
};

fn titulo(h: HWND) -> String {
    unsafe {
        let n = GetWindowTextLengthW(h);
        if n <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; n as usize + 1];
        let k = GetWindowTextW(h, &mut buf);
        String::from_utf16_lossy(&buf[..k.max(0) as usize])
    }
}

pub fn nome_do_processo(pid: u32) -> String {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return format!("processo {pid}") };
        let mut buf = [0u16; 520];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n).is_ok();
        let _ = CloseHandle(h);
        if !ok {
            return format!("processo {pid}");
        }
        let caminho = String::from_utf16_lossy(&buf[..n as usize]);
        caminho.rsplit('\\').next().unwrap_or(&caminho).to_string()
    }
}

/// Janelas de verdade (visiveis, com titulo, nao ferramentas, nao escondidas
/// pelo Windows), sem as do proprio TelaLink.
pub fn janelas() -> Vec<ItemLista> {
    unsafe extern "system" fn cb(h: HWND, dados: LPARAM) -> BOOL {
        let v = &mut *(dados.0 as *mut Vec<HWND>);
        v.push(h);
        TRUE
    }
    let mut todas: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut todas as *mut _ as isize));
    }
    let eu = unsafe { GetCurrentProcessId() };
    let mut out = Vec::new();
    for h in todas {
        unsafe {
            if !IsWindowVisible(h).as_bool() || GetWindow(h, GW_OWNER).map(|o| !o.is_invalid()).unwrap_or(false) {
                continue;
            }
            if (GetWindowLongW(h, GWL_EXSTYLE) as u32) & WS_EX_TOOLWINDOW.0 != 0 {
                continue;
            }
            let mut escondida = 0u32;
            let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut escondida as *mut u32 as *mut _, 4);
            if escondida != 0 {
                continue;
            }
            let t = titulo(h);
            if t.trim().is_empty() || t == "Program Manager" {
                continue;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(h, Some(&mut pid));
            if pid == eu {
                continue;
            }
            let minimizada = if IsIconic(h).as_bool() { " (minimizada)" } else { "" };
            out.push(ItemLista { nome: format!("{t}{minimizada}"), id: (h.0 as isize).to_string(), pid });
        }
    }
    out
}

/// Programas com janela aberta (um por processo), com o nome do executavel.
pub fn programas() -> Vec<ItemLista> {
    let mut vistos = std::collections::HashSet::new();
    let mut out = Vec::new();
    for j in janelas() {
        if vistos.insert(j.pid) {
            let exe = nome_do_processo(j.pid);
            out.push(ItemLista { nome: format!("{exe} - {}", j.nome.chars().take(50).collect::<String>()), id: j.pid.to_string(), pid: j.pid });
        }
    }
    out.sort_by(|a, b| a.nome.to_lowercase().cmp(&b.nome.to_lowercase()));
    out
}

/// Dispositivos de som ativos: saidas (`entrada = false`) ou microfones.
pub fn dispositivos_som(entrada: bool) -> Vec<ItemLista> {
    use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
    let mut out = Vec::new();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let Ok(en) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else { return out };
        let Ok(lista) = en.EnumAudioEndpoints(if entrada { eCapture } else { eRender }, DEVICE_STATE_ACTIVE) else { return out };
        let n = lista.GetCount().unwrap_or(0);
        for i in 0..n {
            let Ok(d) = lista.Item(i) else { continue };
            let id = match d.GetId() {
                Ok(p) => {
                    let s = p.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(p.0 as *const _));
                    s
                }
                Err(_) => continue,
            };
            let nome = d
                .OpenPropertyStore(STGM_READ)
                .and_then(|ps| ps.GetValue(&PKEY_Device_FriendlyName))
                .map(|v| v.to_string())
                .unwrap_or_else(|_| "Dispositivo de som".into());
            out.push(ItemLista { nome, id, pid: 0 });
        }
    }
    out
}
