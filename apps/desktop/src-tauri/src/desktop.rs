use std::{
    fs::File,
    net::{Ipv4Addr, SocketAddr},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use mirrors_lan::{Lan, Network, PairingRequest};
use qrcode::{QrCode, render::svg};
use serde::Serialize;
use tauri::{Manager, State, async_runtime};
use tauri_plugin_dialog::DialogExt;

use crate::{
    capture,
    cert::Authority,
    platform::{self, Interface},
};

const PORT: u16 = 8443;

struct Listener {
    interface: Interface,
    lan: Lan,
    handle: axum_server::Handle<SocketAddr>,
}

#[derive(Default)]
struct Session {
    listener: Option<Listener>,
    control: Option<capture::Control>,
    selecting: bool,
    epoch: u64,
}

impl Session {
    fn stop(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        if let Some(listener) = &self.listener {
            listener.lan.stop();
        }
        if let Some(control) = self.control.take() {
            async_runtime::spawn_blocking(move || {
                let _ = control.stop();
            });
        }
    }

    fn close(&mut self) {
        self.stop();
        if let Some(listener) = self.listener.take() {
            listener.handle.shutdown();
        }
    }
}

#[derive(Clone)]
pub struct Desktop {
    directory: PathBuf,
    viewer: PathBuf,
    _instance: Arc<File>,
    session: Arc<Mutex<Session>>,
    opening: Arc<tokio::sync::Mutex<()>>,
}

impl Desktop {
    pub fn stop(&self) {
        self.session.lock().unwrap().stop();
    }

    fn lan(&self) -> Result<Lan, String> {
        self.session
            .lock()
            .unwrap()
            .listener
            .as_ref()
            .map(|listener| listener.lan.clone())
            .ok_or_else(|| "先に視聴ページを開いてください。".to_string())
    }
}

#[derive(Serialize)]
struct Snapshot {
    url: Option<String>,
    sharing: bool,
    pending: Option<PairingRequest>,
    devices: Vec<String>,
}

fn display(error: impl std::fmt::Display) -> String {
    error.to_string()
}

#[tauri::command]
async fn networks() -> Result<Vec<Interface>, String> {
    async_runtime::spawn_blocking(platform::private_interfaces)
        .await
        .map_err(display)?
        .map_err(display)
}

#[tauri::command]
fn status(state: State<'_, Desktop>) -> Snapshot {
    let session = state.session.lock().unwrap();
    if let Some(listener) = &session.listener {
        return Snapshot {
            url: Some(format!("https://{}:{PORT}/", listener.interface.address)),
            sharing: listener.lan.sharing(),
            pending: listener.lan.pending(),
            devices: listener.lan.devices(),
        };
    }
    Snapshot {
        url: None,
        sharing: false,
        pending: None,
        devices: Vec::new(),
    }
}

#[tauri::command]
async fn open_lan(state: State<'_, Desktop>, address: Ipv4Addr) -> Result<(), String> {
    let _opening = state.opening.lock().await;
    if state.session.lock().unwrap().listener.is_some() {
        return Err("別のLAN接続が開いています。".into());
    }
    if !state.viewer.join("index.html").is_file() {
        return Err("視聴画面のファイルが見つかりません。".into());
    }
    let interface = networks()
        .await?
        .into_iter()
        .find(|item| item.address == address)
        .ok_or("このIPv4アドレスはプライベートネットワークで利用できません。")?;
    let directory = state.directory.clone();
    let (der, key) =
        async_runtime::spawn_blocking(move || Authority::load(&directory)?.issue(address))
            .await
            .map_err(display)?
            .map_err(display)?;
    let network = Network {
        address: SocketAddr::from((address, PORT)),
        prefix: interface.prefix,
    };
    let (lan, handle) = mirrors_lan::start_https(
        network,
        &state.directory.join("devices.json"),
        state.viewer.clone(),
        der,
        key,
    )
    .await
    .map_err(display)?;
    state.session.lock().unwrap().listener = Some(Listener {
        interface: interface.clone(),
        lan,
        handle,
    });
    let app = state.inner().clone();
    async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(3)).await;
            let Ok(_opening) = app.opening.try_lock() else {
                continue;
            };
            if !app
                .session
                .lock()
                .unwrap()
                .listener
                .as_ref()
                .is_some_and(|listener| listener.interface == interface)
            {
                break;
            }
            if !networks()
                .await
                .is_ok_and(|items| items.contains(&interface))
            {
                app.session.lock().unwrap().close();
                break;
            }
        }
    });
    Ok(())
}

#[tauri::command]
async fn close_lan(state: State<'_, Desktop>) -> Result<(), String> {
    let _opening = state.opening.lock().await;
    state.session.lock().unwrap().close();
    Ok(())
}

#[tauri::command]
async fn export_certificate(
    app: tauri::AppHandle,
    state: State<'_, Desktop>,
) -> Result<Option<String>, String> {
    let directory = state.directory.clone();
    async_runtime::spawn_blocking(move || {
        let Some(path) = app
            .dialog()
            .file()
            .set_file_name("mirrors-ca.cer")
            .add_filter("CA certificate", &["cer"])
            .blocking_save_file()
        else {
            return Ok(None);
        };
        let path = path.into_path().map_err(display)?;
        Authority::load(&directory)
            .and_then(|authority| authority.export(&path))
            .map_err(display)?;
        Ok(Some(format!("CA証明書を保存しました · {}", path.display())))
    })
    .await
    .map_err(display)?
}

#[derive(Serialize)]
struct Invitation {
    image: String,
}

#[tauri::command]
fn invite(state: State<'_, Desktop>) -> Result<Invitation, String> {
    let url = state.lan()?.invite().map_err(display)?;
    let image = QrCode::new(url.as_bytes())
        .map_err(display)?
        .render::<svg::Color>()
        .min_dimensions(220, 220)
        .build();
    Ok(Invitation {
        image: format!("data:image/svg+xml;base64,{}", STANDARD.encode(image)),
    })
}

#[tauri::command]
fn decide(state: State<'_, Desktop>, code: String, allow: bool) -> Result<(), String> {
    if state.lan()?.decide(&code, allow) {
        Ok(())
    } else {
        Err("この承認リクエストは期限切れです。".into())
    }
}

#[tauri::command]
fn revoke(state: State<'_, Desktop>, id: String) -> Result<(), String> {
    state.lan()?.revoke(&id).map_err(display)
}

#[tauri::command]
async fn start_sharing(state: State<'_, Desktop>, quality: String) -> Result<(), String> {
    let quality = capture::Quality::parse(&quality).map_err(display)?;
    let app = state.inner().clone();
    async_runtime::spawn_blocking(move || {
        let (target, epoch) = {
            let mut session = app.session.lock().unwrap();
            let target = session
                .listener
                .as_ref()
                .ok_or("先に視聴ページを開いてください。")?
                .lan
                .clone();
            if session.selecting || target.sharing() {
                return Err("画面を選択中、または共有中です。".to_string());
            }
            if let Some(previous) = session.control.take() {
                async_runtime::spawn_blocking(move || {
                    let _ = previous.stop();
                });
            }
            session.selecting = true;
            (target, session.epoch)
        };
        let reservation = target.clone();
        let owner = app.clone();
        let result = capture::start(target, quality, move || {
            let session = owner.session.lock().unwrap();
            (session.epoch == epoch && session.listener.is_some()).then(|| reservation.begin())
        });
        let mut session = app.session.lock().unwrap();
        session.selecting = false;
        if let Some(control) = result.map_err(display)? {
            if session.epoch == epoch {
                session.control = Some(control);
            } else {
                async_runtime::spawn_blocking(move || {
                    let _ = control.stop();
                });
            }
        }
        Ok(())
    })
    .await
    .map_err(display)?
}

#[tauri::command]
fn stop_sharing(state: State<'_, Desktop>) {
    state.stop();
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let directory = app.path().app_local_data_dir()?;
            std::fs::create_dir_all(&directory)?;
            let instance = File::options()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(directory.join("instance.lock"))?;
            instance.try_lock()?;
            let viewer = if cfg!(debug_assertions) {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../viewer/dist")
            } else {
                app.path().resource_dir()?.join("viewer")
            };
            app.manage(Desktop {
                directory,
                viewer,
                _instance: Arc::new(instance),
                session: Arc::default(),
                opening: Arc::default(),
            });
            let window = app
                .get_webview_window("main")
                .ok_or("管理ウィンドウが見つかりません。")?;
            platform::install_session_hook(&window).map_err(std::io::Error::other)?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            networks,
            status,
            open_lan,
            close_lan,
            export_certificate,
            invite,
            decide,
            revoke,
            start_sharing,
            stop_sharing,
        ])
        .run(tauri::generate_context!())
        .expect("mirrors could not start");
}
