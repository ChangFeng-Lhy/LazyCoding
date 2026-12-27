use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    ops::Deref,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex as StdMutex, RwLock,
        atomic::{AtomicBool, Ordering},
    },
};

use axum_server::Handle;
use tokio::{
    sync::{Mutex, watch},
    task::JoinHandle,
};

use crate::{pairing::PairingManager, session::SessionManager, tls::TlsMaterial};

pub const LAN_PORT: u16 = 3443;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndpointKind {
    Local,
    Lan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Http,
    Https,
}

impl Transport {
    pub fn scheme(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
        }
    }

    pub fn is_https(self) -> bool {
        self == Self::Https
    }
}

pub struct Runtime {
    pub pairing: PairingManager,
    pub sessions: Arc<SessionManager>,
    pub home: PathBuf,
    pub config_dir: PathBuf,
    pub tls: Option<Arc<TlsMaterial>>,
    pub transport: Transport,
    pub lan: Arc<LanRuntime>,
    pub local_port: u16,
    pub dev_port: u16,
    pub lan_port: u16,
    pub web_root: PathBuf,
    open_projects: RwLock<Vec<OpenProject>>,
    connected_devices: StdMutex<HashMap<ConnectedDeviceKey, usize>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenProject {
    pub path: PathBuf,
    pub name: String,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectedDevice {
    pub ip: IpAddr,
    pub kind: String,
    pub connections: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ConnectedDeviceKey {
    ip: IpAddr,
    kind: String,
}

pub struct ConnectedDeviceGuard {
    runtime: Arc<Runtime>,
    key: ConnectedDeviceKey,
}

impl Drop for ConnectedDeviceGuard {
    fn drop(&mut self) {
        let mut devices = self
            .runtime
            .connected_devices
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(connections) = devices.get_mut(&self.key) else {
            return;
        };
        if *connections <= 1 {
            devices.remove(&self.key);
        } else {
            *connections -= 1;
        }
    }
}

#[derive(Clone)]
pub struct AppState {
    pub runtime: Arc<Runtime>,
    pub endpoint: EndpointKind,
}

impl Deref for AppState {
    type Target = Runtime;

    fn deref(&self) -> &Self::Target {
        &self.runtime
    }
}

pub struct LanRuntime {
    enabled: AtomicBool,
    enabled_tx: watch::Sender<bool>,
    slot: Mutex<LanServerSlot>,
}

#[derive(Default)]
pub struct LanServerSlot {
    pub handle: Option<Handle<SocketAddr>>,
    pub task: Option<JoinHandle<()>>,
}

impl LanRuntime {
    pub fn new(enabled: bool) -> Self {
        let (enabled_tx, _) = watch::channel(enabled);
        Self {
            enabled: AtomicBool::new(enabled),
            enabled_tx,
            slot: Mutex::new(LanServerSlot::default()),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Acquire)
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Release);
        self.enabled_tx.send_replace(enabled);
    }

    pub fn subscribe(&self) -> watch::Receiver<bool> {
        self.enabled_tx.subscribe()
    }

    pub async fn slot(&self) -> tokio::sync::MutexGuard<'_, LanServerSlot> {
        self.slot.lock().await
    }

    pub async fn wait_until_disabled(mut receiver: watch::Receiver<bool>) {
        loop {
            if !*receiver.borrow() {
                return;
            }
            if receiver.changed().await.is_err() {
                return;
            }
        }
    }
}

impl Runtime {
    pub fn new(
        pairing: PairingManager,
        sessions: Arc<SessionManager>,
        home: PathBuf,
        config_dir: PathBuf,
        tls: Option<Arc<TlsMaterial>>,
        transport: Transport,
        local_port: u16,
        dev_port: u16,
        web_root: PathBuf,
    ) -> Self {
        Self {
            pairing,
            sessions,
            home,
            config_dir,
            tls,
            transport,
            lan: Arc::new(LanRuntime::new(false)),
            local_port,
            dev_port,
            lan_port: LAN_PORT,
            web_root,
            open_projects: RwLock::new(Vec::new()),
            connected_devices: StdMutex::new(HashMap::new()),
        }
    }

    /// 本机工作台同步当前打开的项目文件夹，供远程页按项目浏览并新建终端。
    pub fn replace_open_projects(&self, projects: Vec<OpenProject>) {
        let mut current = self
            .open_projects
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *current = projects;
    }

    pub fn open_projects(&self) -> Vec<OpenProject> {
        self.open_projects
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn is_open_project(&self, path: &Path) -> bool {
        self.open_projects
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .any(|project| project.path == path)
    }

    /// 同一个设备的多个终端连接合并为一个在线设备，连接全部释放后自动移除。
    pub fn connect_remote_device(self: &Arc<Self>, ip: IpAddr, kind: &str) -> ConnectedDeviceGuard {
        let key = ConnectedDeviceKey {
            ip,
            kind: kind.to_string(),
        };
        let mut devices = self
            .connected_devices
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *devices.entry(key.clone()).or_default() += 1;
        drop(devices);
        ConnectedDeviceGuard {
            runtime: Arc::clone(self),
            key,
        }
    }

    pub fn connected_devices(&self) -> Vec<ConnectedDevice> {
        let mut devices: Vec<_> = self
            .connected_devices
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .map(|(key, connections)| ConnectedDevice {
                ip: key.ip,
                kind: key.kind.clone(),
                connections: *connections,
            })
            .collect();
        devices.sort_by(|left, right| {
            left.kind
                .cmp(&right.kind)
                .then_with(|| left.ip.cmp(&right.ip))
        });
        devices
    }
}
