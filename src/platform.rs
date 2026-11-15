//! OS-specific shell integration. UI/business modules pass Path rather than command text.
use std::{path::Path, process::Command};

/// Own-window fullscreen client calculation and bounded transition diagnostics.
pub(crate) struct NativeWindowMetrics {
    #[cfg(windows)]
    hwnd: Option<isize>,
    #[cfg(windows)]
    state: Box<FullscreenState>,
    #[cfg(windows)]
    installed: bool,
}
impl NativeWindowMetrics {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        #[cfg(windows)]
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            let hwnd=cc.window_handle().ok().and_then(|h| match h.as_raw() {
                RawWindowHandle::Win32(h)=>Some(h.hwnd.get()), _=>None,
            });
            let state=Box::new(FullscreenState::default());
            let installed=hwnd.is_some_and(|h|unsafe {windows::Win32::UI::Shell::SetWindowSubclass(
                windows::Win32::Foundation::HWND(h as *mut _),Some(fullscreen_client_proc),0x474c4653,
                state.as_ref() as *const FullscreenState as usize).as_bool()});
            Self {hwnd,state,installed}
        }
        #[cfg(not(windows))]
        {let _=cc;Self {}}
    }
    pub fn set_fullscreen(&self,enabled:bool) {
        #[cfg(windows)]
        if !self.state.enabled.swap(enabled,std::sync::atomic::Ordering::Relaxed) && enabled {
            self.state.rects.lock().unwrap().clear();
        }
        #[cfg(not(windows))] let _=enabled;
    }
    pub fn diagnostic(&self)->serde_json::Value {
        #[cfg(windows)]
        {
            use windows::Win32::{Foundation::{HWND,RECT,POINT},Graphics::Gdi::*,UI::WindowsAndMessaging::*};
            if let Some(raw)=self.hwnd {unsafe {
                let h=HWND(raw as *mut _);let mut r=RECT::default();let mut c=RECT::default();let mut origin=POINT::default();
                let mut m=MONITORINFO {cbSize:std::mem::size_of::<MONITORINFO>() as u32,..Default::default()};
                if GetWindowRect(h,&mut r).is_ok() && GetClientRect(h,&mut c).is_ok() && ClientToScreen(h,&mut origin).as_bool() && GetMonitorInfoW(MonitorFromWindow(h,MONITOR_DEFAULTTONEAREST),&mut m).as_bool() {
                    return serde_json::json!({"window":[r.left,r.top,r.right,r.bottom],"client":[origin.x,origin.y,origin.x+c.right,origin.y+c.bottom],"monitor":[m.rcMonitor.left,m.rcMonitor.top,m.rcMonitor.right,m.rcMonitor.bottom],"work":[m.rcWork.left,m.rcWork.top,m.rcWork.right,m.rcWork.bottom],"hook_installed":self.installed,"maximized":IsZoomed(h).as_bool(),"transition_rects":*self.state.rects.lock().unwrap(),"style":GetWindowLongW(h,GWL_STYLE) as u32,"exstyle":GetWindowLongW(h,GWL_EXSTYLE) as u32});
                }
            }}
        }
        serde_json::Value::Null
    }
}
#[cfg(windows)]
#[derive(Default)]
struct FullscreenState {
    enabled:std::sync::atomic::AtomicBool,
    rects:std::sync::Mutex<Vec<[i32;4]>>,
}
#[cfg(windows)]
unsafe extern "system" fn fullscreen_client_proc(hwnd:windows::Win32::Foundation::HWND,msg:u32,w:windows::Win32::Foundation::WPARAM,l:windows::Win32::Foundation::LPARAM,_id:usize,data:usize)->windows::Win32::Foundation::LRESULT {
    use windows::Win32::{Foundation::{LRESULT,RECT},UI::{WindowsAndMessaging::*,Shell::DefSubclassProc}};
    let state=unsafe {&*(data as *const FullscreenState)};
    let enabled=state.enabled.load(std::sync::atomic::Ordering::Relaxed);
    // No SW_RESTORE/ShowWindow: keep the maximized surface visible throughout.
    // Fullscreen owns the full proposed client rect, so winit must not replace
    // it with rcWork or apply the normal undecorated-shadow 1px compensation.
    if enabled && msg==WM_NCCALCSIZE && w.0!=0 {return LRESULT(0);}
    let result=unsafe {DefSubclassProc(hwnd,msg,w,l)};
    if enabled && msg==WM_WINDOWPOSCHANGED {
        let mut r=RECT::default();
        if unsafe {GetWindowRect(hwnd,&mut r)}.is_ok() {let mut rows=state.rects.lock().unwrap();if rows.len()<64 {rows.push([r.left,r.top,r.right,r.bottom]);}}
    }
    result
}
#[cfg(windows)]
impl Drop for NativeWindowMetrics {
    fn drop(&mut self) {if self.installed {if let Some(h)=self.hwnd {unsafe {let _=windows::Win32::UI::Shell::RemoveWindowSubclass(windows::Win32::Foundation::HWND(h as *mut _),Some(fullscreen_client_proc),0x474c4653);}}}}
}

pub fn open_folder(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    let mut command = Command::new("explorer.exe");
    #[cfg(target_os = "macos")]
    let mut command = Command::new("open");
    #[cfg(not(any(windows, target_os = "macos")))]
    return Err(media_browser::ui_text!(msg_ab0c6e1819ec).into());
    #[cfg(any(windows, target_os = "macos"))]
    {
        command
            .arg(shell_path(path))
            .spawn()
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}
pub fn reveal_file(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        Command::new("explorer.exe")
            .arg("/select,")
            .arg(shell_path(path))
            .spawn()
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg("-R")
            .arg(path)
            .spawn()
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = path;
        Err(media_browser::ui_text!(msg_bbdc346833e1).into())
    }
}
pub(crate) fn shell_path(path: &Path) -> std::ffi::OsString {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        let prefix: Vec<u16> = "\\\\?\\UNC\\".encode_utf16().collect();
        let local: Vec<u16> = "\\\\?\\".encode_utf16().collect();
        if wide.starts_with(&prefix) {
            let mut result = vec![92, 92];
            result.extend_from_slice(&wide[prefix.len()..]);
            std::ffi::OsString::from_wide(&result)
        } else if wide.starts_with(&local) {
            std::ffi::OsString::from_wide(&wide[local.len()..])
        } else {
            path.as_os_str().to_owned()
        }
    }
    #[cfg(not(windows))]
    {
        path.as_os_str().to_owned()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[cfg(windows)]
    fn shell_paths_strip_verbatim_prefix_without_changing_unicode() {
        assert_eq!(
            shell_path(Path::new(r"\\?\C:\图集\1.jpg")),
            std::ffi::OsString::from(r"C:\图集\1.jpg")
        );
        assert_eq!(
            shell_path(Path::new(r"\\?\UNC\server\share\1.jpg")),
            std::ffi::OsString::from(r"\\server\share\1.jpg")
        );
    }
}
