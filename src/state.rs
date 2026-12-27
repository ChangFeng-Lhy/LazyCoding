use std::{
    net::SocketAddr,
    ops::Deref,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use axum_server::Handle;
use tokio::{
    sync::{Mutex, watch},
    task::JoinHandle,
};

use crate::{
    pairing::PairingManager,
    session::SessionManager,
    tls::TlsMaterial,
};

pub const LAN_PORT: u16 = 3443;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndpointKind {
    Local,
    Lan,
}

pub struct Runtime {
    pub pairing: PairingManager,
    pub sessions: Arc<SessionManager>,
    pub home: PathBuf,
    pub config_dir: PathBuf,
    pub tls: Arc<TlsMaterial>,
    pub lan: Arc<LanRuntime>,
    pub local_port: u16,
    pub dev_port: u16,
    pub lan_port: u16,
    pub web_root: PathBuf,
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
        tls: Arc<TlsMaterial>,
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
            lan: Arc::new(LanRuntime::new(false)),
            local_port,
            dev_port,
            lan_port: LAN_PORT,
            web_root,
        }
    }
}
