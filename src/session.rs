use std::{
    collections::VecDeque,
    io::{Read, Write},
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
};

use anyhow::{Context, Result};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::sync::broadcast;

const HISTORY_BYTES: usize = 128 * 1024;
const EVENT_CAPACITY: usize = 512;

#[derive(Debug, Clone)]
pub struct ShellSpec {
    pub program: String,
    pub home: PathBuf,
}

#[derive(Debug, Clone)]
pub struct HistoryChunk {
    pub seq: u64,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub enum SessionEvent {
    Output {
        seq: u64,
        data: Vec<u8>,
    },
    ControlChanged {
        owner: Option<(u64, String)>,
        pending: Option<(u64, String)>,
        resolved: Option<(u64, bool)>,
    },
    Exited,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlState {
    pub owner: Option<(u64, String)>,
    pub pending: Option<(u64, String)>,
}

#[derive(Debug, Default)]
struct ControlLease {
    owner: Option<(u64, String)>,
    pending: Option<(u64, String)>,
}

impl ControlLease {
    fn acquire(&mut self, connection_id: u64, client_name: &str) -> bool {
        if self.owner.is_none() {
            self.owner = Some((connection_id, client_name.to_string()));
        }
        self.owner
            .as_ref()
            .is_some_and(|(owner, _)| *owner == connection_id)
    }

    fn request(&mut self, connection_id: u64, client_name: &str) -> Option<u64> {
        if self
            .owner
            .as_ref()
            .is_some_and(|(owner, _)| *owner == connection_id)
        {
            return Some(connection_id);
        }
        let Some((owner, _)) = self.owner.as_ref() else {
            self.owner = Some((connection_id, client_name.to_string()));
            return Some(connection_id);
        };
        if self.pending.is_none() {
            self.pending = Some((connection_id, client_name.to_string()));
        }
        Some(*owner)
    }

    fn resolve(&mut self, owner_id: u64, requester_id: u64, approved: bool) -> bool {
        let owns_control = self
            .owner
            .as_ref()
            .is_some_and(|(owner, _)| *owner == owner_id);
        let is_pending = self
            .pending
            .as_ref()
            .is_some_and(|(requester, _)| *requester == requester_id);
        if !owns_control || !is_pending {
            return false;
        }
        if approved {
            self.owner = self.pending.take();
        } else {
            self.pending = None;
        }
        true
    }

    fn disconnect(&mut self, connection_id: u64) -> bool {
        let pending_disconnected = self
            .pending
            .as_ref()
            .is_some_and(|(requester, _)| *requester == connection_id);
        if pending_disconnected {
            self.pending = None;
        }
        if !self
            .owner
            .as_ref()
            .is_some_and(|(owner, _)| *owner == connection_id)
        {
            return pending_disconnected;
        }
        self.owner = self.pending.take();
        true
    }

    fn state(&self) -> ControlState {
        ControlState {
            owner: self.owner.clone(),
            pending: self.pending.clone(),
        }
    }
}

#[derive(Debug)]
struct OutputRing {
    chunks: VecDeque<HistoryChunk>,
    bytes: usize,
    next_seq: u64,
}

impl OutputRing {
    fn new() -> Self {
        Self {
            chunks: VecDeque::new(),
            bytes: 0,
            next_seq: 1,
        }
    }

    fn push(&mut self, data: Vec<u8>) -> (u64, Vec<u8>) {
        let seq = self.next_seq;
        self.next_seq += 1;
        self.bytes += data.len();
        self.chunks.push_back(HistoryChunk {
            seq,
            data: data.clone(),
        });
        self.trim();
        (seq, data)
    }

    fn trim(&mut self) {
        while self.bytes > HISTORY_BYTES {
            let overflow = self.bytes - HISTORY_BYTES;
            let Some(front) = self.chunks.front_mut() else {
                self.bytes = 0;
                break;
            };
            if front.data.len() <= overflow {
                self.bytes -= front.data.len();
                self.chunks.pop_front();
            } else {
                front.data.drain(..overflow);
                self.bytes -= overflow;
            }
        }
    }

    fn last_seq(&self) -> u64 {
        self.next_seq.saturating_sub(1)
    }

    fn snapshot(&self) -> (Vec<HistoryChunk>, u64) {
        (self.chunks.iter().cloned().collect(), self.last_seq())
    }

    fn snapshot_since(&self, last_seq: u64) -> (Vec<HistoryChunk>, u64) {
        (
            self.chunks
                .iter()
                .filter(|chunk| chunk.seq > last_seq)
                .cloned()
                .collect(),
            self.last_seq(),
        )
    }
}

pub struct Session {
    id: u64,
    cwd: PathBuf,
    input: Mutex<Box<dyn Write + Send>>,
    master: Mutex<Box<dyn MasterPty>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    history: Arc<Mutex<OutputRing>>,
    events: broadcast::Sender<SessionEvent>,
    alive: Arc<AtomicBool>,
    control: Mutex<ControlLease>,
}

impl Session {
    fn spawn(id: u64, spec: &ShellSpec) -> Result<Self> {
        let pty = native_pty_system().openpty(PtySize {
            rows: 32,
            cols: 100,
            pixel_width: 0,
            pixel_height: 0,
        })?;

        let mut command = CommandBuilder::new(&spec.program);
        command.cwd(&spec.home);
        command.env("TERM", "xterm-256color");

        let mut child = pty
            .slave
            .spawn_command(command)
            .context("启动本机 shell 失败")?;
        let killer = child.clone_killer();
        drop(pty.slave);

        let mut reader = pty.master.try_clone_reader()?;
        let writer = pty.master.take_writer()?;
        let master = pty.master;

        let history = Arc::new(Mutex::new(OutputRing::new()));
        let (events, _) = broadcast::channel(EVENT_CAPACITY);
        let alive = Arc::new(AtomicBool::new(true));

        let reader_history = Arc::clone(&history);
        let reader_events = events.clone();
        let reader_alive = Arc::clone(&alive);
        thread::spawn(move || {
            let mut buffer = [0u8; 8192];
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let (seq, data) = lock(&reader_history).push(buffer[..n].to_vec());
                        let _ = reader_events.send(SessionEvent::Output { seq, data });
                    }
                }
            }
            reader_alive.store(false, Ordering::Release);
            let _ = reader_events.send(SessionEvent::Exited);
            let _ = child.wait();
        });

        Ok(Self {
            id,
            cwd: spec.home.clone(),
            input: Mutex::new(writer),
            master: Mutex::new(master),
            killer: Mutex::new(killer),
            history,
            events,
            alive,
            control: Mutex::new(ControlLease::default()),
        })
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    pub fn cwd(&self) -> &std::path::Path {
        &self.cwd
    }

    pub fn control_state(&self) -> ControlState {
        lock(&self.control).state()
    }

    pub fn is_control_owner(&self, connection_id: u64) -> bool {
        lock(&self.control)
            .owner
            .as_ref()
            .is_some_and(|(owner, _)| *owner == connection_id)
    }

    pub fn acquire_control(&self, connection_id: u64, client_name: &str) -> bool {
        let mut control = lock(&self.control);
        let acquired = control.acquire(connection_id, client_name);
        if acquired {
            self.publish_control(&control, None);
        }
        acquired
    }

    pub fn request_control(&self, connection_id: u64, client_name: &str) -> Option<u64> {
        let mut control = lock(&self.control);
        let owner = control.request(connection_id, client_name)?;
        self.publish_control(&control, None);
        Some(owner)
    }

    pub fn resolve_control(&self, owner_id: u64, requester_id: u64, approved: bool) -> bool {
        let mut control = lock(&self.control);
        if !control.resolve(owner_id, requester_id, approved) {
            return false;
        }
        self.publish_control(&control, Some((requester_id, approved)));
        true
    }

    pub fn release_control(&self, connection_id: u64) {
        let mut control = lock(&self.control);
        if control.disconnect(connection_id) {
            self.publish_control(&control, None);
        }
    }

    fn publish_control(&self, control: &ControlLease, resolved: Option<(u64, bool)>) {
        let _ = self.events.send(SessionEvent::ControlChanged {
            owner: control.owner.clone(),
            pending: control.pending.clone(),
            resolved,
        });
    }

    pub fn write(&self, connection_id: u64, data: &[u8]) -> std::io::Result<()> {
        let control = lock(&self.control);
        if !control
            .owner
            .as_ref()
            .is_some_and(|(owner, _)| *owner == connection_id)
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "终端当前由其他客户端控制",
            ));
        }
        let mut input = lock(&self.input);
        input.write_all(data)?;
        input.flush()
    }

    pub fn resize(&self, connection_id: u64, cols: u16, rows: u16) -> Result<()> {
        let control = lock(&self.control);
        if !control
            .owner
            .as_ref()
            .is_some_and(|(owner, _)| *owner == connection_id)
        {
            anyhow::bail!("终端当前由其他客户端控制");
        }
        lock(&self.master).resize(PtySize {
            rows: rows.clamp(1, 200),
            cols: cols.clamp(1, 500),
            pixel_width: 0,
            pixel_height: 0,
        })
    }

    pub fn attach(&self) -> (Vec<HistoryChunk>, u64, broadcast::Receiver<SessionEvent>) {
        let receiver = self.events.subscribe();
        let (snapshot, last_seq) = lock(&self.history).snapshot();
        (snapshot, last_seq, receiver)
    }

    pub fn snapshot_since(&self, last_seq: u64) -> (Vec<HistoryChunk>, u64) {
        lock(&self.history).snapshot_since(last_seq)
    }

    pub fn end(&self) {
        if self.alive.swap(false, Ordering::AcqRel) {
            #[cfg(unix)]
            if let Some(foreground_group) = lock(&self.master).process_group_leader() {
                // 前台任务通常拥有独立的进程组；先结束它，避免交互式 shell
                // 因仍在等待前台进程而滞留。
                // SAFETY: process_group_leader 只返回大于 0 的进程组编号。
                unsafe {
                    libc::kill(-foreground_group, libc::SIGHUP);
                    libc::kill(-foreground_group, libc::SIGTERM);
                }
            }
            let _ = lock(&self.killer).kill();
            let _ = self.events.send(SessionEvent::Exited);
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.end();
    }
}

pub struct SessionManager {
    spec: ShellSpec,
    next_id: AtomicU64,
    next_connection_id: AtomicU64,
    sessions: Mutex<std::collections::HashMap<u64, Arc<Session>>>,
    creation_requests: Mutex<std::collections::HashMap<String, u64>>,
}

impl SessionManager {
    pub fn new(spec: ShellSpec) -> Self {
        Self {
            spec,
            next_id: AtomicU64::new(1),
            next_connection_id: AtomicU64::new(1),
            sessions: Mutex::new(std::collections::HashMap::new()),
            creation_requests: Mutex::new(std::collections::HashMap::new()),
        }
    }

    pub fn next_connection_id(&self) -> u64 {
        self.next_connection_id.fetch_add(1, Ordering::Relaxed)
    }

    pub fn create(&self, cwd: PathBuf) -> Result<Arc<Session>> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let spec = ShellSpec {
            program: self.spec.program.clone(),
            home: cwd,
        };
        let session = Arc::new(Session::spawn(id, &spec)?);
        lock(&self.sessions).insert(id, Arc::clone(&session));
        Ok(session)
    }

    pub fn create_for_request(
        &self,
        request_id: &str,
        cwd: PathBuf,
    ) -> Result<Option<Arc<Session>>> {
        let mut requests = lock(&self.creation_requests);
        if let Some(id) = requests.get(request_id) {
            return Ok(self.get(*id));
        }

        let session = self.create(cwd)?;
        requests.insert(request_id.to_string(), session.id());
        Ok(Some(session))
    }

    pub fn get(&self, id: u64) -> Option<Arc<Session>> {
        lock(&self.sessions)
            .get(&id)
            .filter(|session| session.is_alive())
            .cloned()
    }

    pub fn alive_sessions(&self) -> Vec<Arc<Session>> {
        lock(&self.sessions)
            .values()
            .filter(|session| session.is_alive())
            .cloned()
            .collect()
    }

    pub fn end(&self, id: u64) {
        if let Some(session) = lock(&self.sessions).remove(&id) {
            session.end();
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn a_desktop_create_request_reuses_its_session_after_reconnect() {
        let manager = SessionManager::new(ShellSpec {
            program: "/bin/sh".into(),
            home: std::env::temp_dir(),
        });
        let first = manager
            .create_for_request("desktop-create-1", std::env::temp_dir())
            .unwrap()
            .unwrap();
        let reconnected = manager
            .create_for_request("desktop-create-1", std::env::temp_dir())
            .unwrap()
            .unwrap();
        assert_eq!(first.id(), reconnected.id());
        assert_eq!(manager.alive_sessions().len(), 1);

        first.end();
        assert!(
            manager
                .create_for_request("desktop-create-1", std::env::temp_dir())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn ring_keeps_chunks_in_order_and_tracks_sequence() {
        let mut ring = OutputRing::new();
        assert_eq!(ring.last_seq(), 0);
        assert_eq!(ring.push(b"one".to_vec()).0, 1);
        assert_eq!(ring.push(b"two".to_vec()).0, 2);

        let (chunks, last_seq) = ring.snapshot();
        assert_eq!(last_seq, 2);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].data, b"one");
        assert_eq!(chunks[1].data, b"two");
    }

    #[test]
    fn ring_trims_old_output_to_byte_budget() {
        let mut ring = OutputRing::new();
        ring.push(vec![b'a'; HISTORY_BYTES / 2]);
        ring.push(vec![b'b'; HISTORY_BYTES / 2]);
        ring.push(vec![b'c'; 1024]);

        let (chunks, last_seq) = ring.snapshot();
        assert_eq!(ring.bytes, HISTORY_BYTES);
        assert_eq!(last_seq, 3);
        assert!(chunks.iter().map(|chunk| chunk.data.len()).sum::<usize>() == HISTORY_BYTES);
        assert!(chunks.last().is_some_and(|chunk| chunk.seq == 3));
    }

    #[test]
    fn ring_returns_only_output_after_cursor() {
        let mut ring = OutputRing::new();
        ring.push(b"one".to_vec());
        ring.push(b"two".to_vec());
        ring.push(b"three".to_vec());

        let (chunks, last_seq) = ring.snapshot_since(1);
        assert_eq!(last_seq, 3);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].seq, 2);
    }
}
