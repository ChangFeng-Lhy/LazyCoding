use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    ops::Deref,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex as StdMutex, RwLock,
        atomic::{AtomicBool, AtomicU16, Ordering},
    },
};

use axum_server::Handle;
use tokio::{
    sync::{Mutex, watch},
    task::JoinHandle,
};

use crate::public_access::{PublicAccessConfig, ValidatedPublicAccess};
use crate::{pairing::PairingManager, session::SessionManager, tls::TlsMaterial};

pub const LAN_PORT: u16 = 3443;
pub const PUBLIC_PORT: u16 = 3397;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndpointKind {
    Local,
    Lan,
    Public,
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
    project_roots: RwLock<Vec<PathBuf>>,
    pub config_dir: PathBuf,
    pub tls: Option<Arc<TlsMaterial>>,
    pub local_transport: Transport,
    pub lan_transport: Transport,
    pub lan: Arc<LanRuntime>,
    pub public: Arc<PublicRuntime>,
    pub relay_token: Option<String>,
    pub local_port: u16,
    pub dev_port: u16,
    pub lan_port: u16,
    pub web_root: PathBuf,
    shutdown_tx: watch::Sender<bool>,
    open_projects: RwLock<Vec<OpenProject>>,
    connected_devices: StdMutex<HashMap<ConnectedDeviceKey, usize>>,
}

pub struct RuntimeConfig {
    pub relay_token: Option<String>,
    pub pairing: PairingManager,
    pub sessions: Arc<SessionManager>,
    pub home: PathBuf,
    pub config_dir: PathBuf,
    pub tls: Option<Arc<TlsMaterial>>,
    pub local_transport: Transport,
    pub lan_transport: Transport,
    pub local_port: u16,
    pub dev_port: u16,
    pub web_root: PathBuf,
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

impl AppState {
    /// 本机回环与局域网入口可以使用不同的传输方式：本机默认 HTTP，局域网默认 HTTPS。
    pub fn transport(&self) -> Transport {
        self.runtime.transport_for(self.endpoint)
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
}

pub fn configured_public_port() -> u16 {
    std::env::var("MYSERVER_PUBLIC_PORT")
        .ok()
        .and_then(|value| value.parse::<u16>().ok())
        .filter(|port| *port != 0)
        .unwrap_or(PUBLIC_PORT)
}

impl Runtime {
    pub fn new(config: RuntimeConfig) -> Self {
        let (shutdown_tx, _) = watch::channel(false);
        let RuntimeConfig {
            relay_token,
            pairing,
            sessions,
            home,
            config_dir,
            tls,
            local_transport,
            lan_transport,
            local_port,
            dev_port,
            web_root,
        } = config;
        Self {
            pairing,
            sessions,
            home,
            project_roots: RwLock::new(Vec::new()),
            config_dir,
            tls,
            local_transport,
            lan_transport,
            lan: Arc::new(LanRuntime::new(false)),
            public: Arc::new(PublicRuntime::new(configured_public_port())),
            relay_token,
            local_port,
            dev_port,
            // 测试或并行实例可通过环境变量避开固定 3443 端口；正常启动仍使用 LAN_PORT。
            lan_port: std::env::var("MYSERVER_LAN_PORT")
                .ok()
                .and_then(|value| value.parse::<u16>().ok())
                .unwrap_or(LAN_PORT),
            web_root,
            shutdown_tx,
            open_projects: RwLock::new(Vec::new()),
            connected_devices: StdMutex::new(HashMap::new()),
        }
    }

    pub fn transport_for(&self, endpoint: EndpointKind) -> Transport {
        match endpoint {
            EndpointKind::Local => self.local_transport,
            EndpointKind::Lan => self.lan_transport,
            EndpointKind::Public => Transport::Https,
        }
    }

    pub fn request_shutdown(&self) {
        self.shutdown_tx.send_replace(true);
    }

    pub fn subscribe_shutdown(&self) -> watch::Receiver<bool> {
        self.shutdown_tx.subscribe()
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

    pub fn replace_project_roots(&self, roots: Vec<PathBuf>) {
        *self
            .project_roots
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = roots;
    }

    pub fn project_roots(&self) -> Vec<PathBuf> {
        let roots = self
            .project_roots
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        std::iter::once(self.home.clone())
            .chain(roots.iter().cloned())
            .collect()
    }

    pub fn is_local_project_path(&self, path: &Path) -> bool {
        if cfg!(windows) {
            let Some(text) = path.to_str() else {
                return false;
            };
            let normalized = text.replace('/', "\\").to_ascii_lowercase();
            if normalized.starts_with("\\\\.\\")
                || normalized.starts_with(r"\\?\globalroot")
                || crate::platform::windows_path::is_git_metadata_path(path)
            {
                return false;
            }
        }
        self.project_roots().iter().any(|root| {
            let Ok(root) = dunce::canonicalize(root) else {
                return false;
            };
            #[cfg(windows)]
            {
                crate::platform::windows_path::contains(&root, path)
            }
            #[cfg(not(windows))]
            {
                path.starts_with(root)
            }
        })
    }

    pub fn is_open_project(&self, path: &Path) -> bool {
        self.open_projects
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .any(|project| project.path == path)
    }

    /// 远程端只能读取当前打开项目或已有终端所在项目，不能凭令牌扫描 HOME 下其他目录。
    pub fn is_remote_project(&self, path: &Path) -> bool {
        self.is_open_project(path)
            || self
                .sessions
                .alive_sessions()
                .iter()
                .any(|session| session.cwd() == path)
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

pub struct PublicRuntime {
    enabled: AtomicBool,
    connected: AtomicBool,
    enabled_tx: watch::Sender<bool>,
    slot: Mutex<PublicServerSlot>,
    config: RwLock<PublicAccessConfig>,
    validated: RwLock<Option<ValidatedPublicAccess>>,
    port: AtomicU16,
}

#[derive(Default)]
pub struct PublicServerSlot {
    pub handle: Option<Handle<SocketAddr>>,
    pub task: Option<JoinHandle<()>>,
    pub connector_task: Option<JoinHandle<()>>,
}

impl PublicRuntime {
    fn new(port: u16) -> Self {
        let (enabled_tx, _) = watch::channel(false);
        Self {
            enabled: AtomicBool::new(false),
            connected: AtomicBool::new(false),
            enabled_tx,
            slot: Mutex::new(PublicServerSlot::default()),
            config: RwLock::new(PublicAccessConfig::default()),
            validated: RwLock::new(None),
            port: AtomicU16::new(port),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Acquire)
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Acquire)
    }

    pub fn set_connected(&self, connected: bool) {
        self.connected.store(connected, Ordering::Release);
    }

    pub fn port(&self) -> u16 {
        self.port.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub fn set_port(&self, port: u16) {
        self.port.store(port, Ordering::Release);
    }

    pub fn set_enabled(&self, enabled: bool) {
        if !enabled {
            self.connected.store(false, Ordering::Release);
        }
        self.enabled.store(enabled, Ordering::Release);
        self.config
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .enabled = enabled;
        self.enabled_tx.send_replace(enabled);
    }

    pub fn subscribe(&self) -> watch::Receiver<bool> {
        self.enabled_tx.subscribe()
    }

    pub async fn slot(&self) -> tokio::sync::MutexGuard<'_, PublicServerSlot> {
        self.slot.lock().await
    }

    pub fn saved_config(&self) -> PublicAccessConfig {
        self.config
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn load_config(&self, mut config: PublicAccessConfig) {
        let validated = config.validate(self.port()).ok();
        if let Some(validated) = &validated {
            config.address = validated.address().to_string();
        }
        *self
            .config
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = config;
        *self
            .validated
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = validated;
    }

    pub fn update_config(&self, mut config: PublicAccessConfig) -> Result<(), String> {
        let validated = config.validate(self.port())?;
        config.address = validated.address().to_string();
        *self
            .config
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = config;
        *self
            .validated
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(validated);
        Ok(())
    }

    pub fn validated_config(&self) -> Option<ValidatedPublicAccess> {
        self.validated
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}
