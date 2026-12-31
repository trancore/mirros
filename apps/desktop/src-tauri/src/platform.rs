use std::{net::Ipv4Addr, os::windows::process::CommandExt, process::Command};

use mirrors_lan::Error;
use serde::{Deserialize, Serialize};
use tauri::WebviewWindow;
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    System::RemoteDesktop::{
        NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
    },
    UI::{
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{WM_NCDESTROY, WM_POWERBROADCAST, WM_WTSSESSION_CHANGE},
    },
};

use crate::desktop::Desktop;
use tauri::Manager;

#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub struct Interface {
    pub address: Ipv4Addr,
    pub alias: String,
    pub prefix: u8,
}

pub fn private_interfaces() -> Result<Vec<Interface>, Error> {
    let command = r#"
$ErrorActionPreference = 'Stop'
$profiles = @(Get-NetConnectionProfile | Where-Object NetworkCategory -eq 'Private')
$items = @(
  foreach ($network in $profiles) {
    Get-NetIPAddress -InterfaceIndex $network.InterfaceIndex -AddressFamily IPv4 -ErrorAction SilentlyContinue |
      Where-Object AddressState -eq 'Preferred' |
      ForEach-Object { @{address=$_.IPAddress;alias=$network.InterfaceAlias;prefix=$_.PrefixLength} }
  }
)
ConvertTo-Json -InputObject $items -Compress
"#;
    let output = Command::new("powershell.exe")
        .creation_flags(0x08000000) // CREATE_NO_WINDOW
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &format!("[Console]::OutputEncoding = [Text.Encoding]::UTF8; {command}"),
        ])
        .output()?;
    if !output.status.success() {
        return Err("Windowsのプライベートネットワークを確認できませんでした。".into());
    }
    let mut items: Vec<Interface> = serde_json::from_slice(&output.stdout)?;
    items.retain(|item| item.address.is_private() && (1..=30).contains(&item.prefix));
    items.sort_by(|a, b| a.alias.cmp(&b.alias).then(a.address.cmp(&b.address)));
    items.dedup_by_key(|item| item.address);
    Ok(items)
}

const SUBCLASS_ID: usize = 1;
const WTS_SESSION_LOCK: usize = 7;
const PBT_APMSUSPEND: usize = 4;
const PBT_APMRESUMEAUTOMATIC: usize = 18;

pub fn install_session_hook(window: &WebviewWindow) -> Result<(), Error> {
    let hwnd = window.hwnd()?.0;
    let handle = Box::into_raw(Box::new(window.app_handle().clone()));
    if unsafe { SetWindowSubclass(hwnd, Some(session_messages), SUBCLASS_ID, handle as usize) } == 0
    {
        unsafe { drop(Box::from_raw(handle)) };
        return Err("Windowsのセッション監視を開始できませんでした。".into());
    }
    if unsafe { WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) } == 0 {
        unsafe {
            RemoveWindowSubclass(hwnd, Some(session_messages), SUBCLASS_ID);
            drop(Box::from_raw(handle));
        }
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

unsafe extern "system" fn session_messages(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    data: usize,
) -> LRESULT {
    let handle = data as *mut tauri::AppHandle;
    match (message, wparam) {
        (WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK)
        | (WM_POWERBROADCAST, PBT_APMSUSPEND | PBT_APMRESUMEAUTOMATIC) => {
            if let Some(state) = unsafe { &*handle }.try_state::<Desktop>() {
                state.stop();
            }
        }
        (WM_NCDESTROY, _) => unsafe {
            WTSUnRegisterSessionNotification(window);
            RemoveWindowSubclass(window, Some(session_messages), SUBCLASS_ID);
            drop(Box::from_raw(handle));
        },
        _ => {}
    }
    unsafe { DefSubclassProc(window, message, wparam, lparam) }
}
