use std::{
    collections::{HashMap, VecDeque},
    io::{Read, Write},
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::sync::broadcast;

const HISTORY_BYTES: usize = 128 * 1024;
const EVENT_CAPACITY: usize = 512;
const INITIAL_COLS: u16 = 100;
const INITIAL_ROWS: u16 = 32;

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
    Output { seq: u64, data: Vec<u8> },
    Resized { cols: u16, rows: u16 },
    Exited,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewportPriority {
    Local,
    Remote,
}

/// 服务端会话集合的唯一事实记录。`revision` 是该会话最后一次变更时的全局修订号。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionInfo {
    pub id: u64,
    pub label: String,
    pub cwd: PathBuf,
    pub revision: u64,
    pub create_request_id: Option<String>,
}

/// 在线会话快照。`epoch` 标识一次服务进程生命周期，避免服务重启后旧修订号阻止收敛。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSnapshot {
    pub epoch: String,
    pub revision: u64,
    pub sessions: Vec<SessionInfo>,
}

/// 生命周期增量事件。创建与改名统一为 Upsert，结束为 Removed。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionLifecycleEvent {
    Upsert { revision: u64, session: SessionInfo },
    Removed { revision: u64, session_id: u64 },
}

/// 多个客户端共享同一个 PTY。本机连接存在时，以本机连接的最小行列数为准，
/// 防止手机等远端接入反向压缩本机 Codex CLI 的显示高度和宽度；没有本机连接时，
/// 才由所有远端连接中的最小行列数决定共享 PTY 尺寸。
#[derive(Debug)]
struct ViewportSet {
    local_sizes: HashMap<u64, (u16, u16)>,
    remote_sizes: HashMap<u64, (u16, u16)>,
    current: (u16, u16),
}

impl ViewportSet {
    fn new(cols: u16, rows: u16) -> Self {
        Self {
            local_sizes: HashMap::new(),
            remote_sizes: HashMap::new(),
            current: (cols, rows),
        }
    }

    fn current(&self) -> (u16, u16) {
        self.current
    }

    fn minimum(sizes: &HashMap<u64, (u16, u16)>) -> Option<(u16, u16)> {
        if sizes.is_empty() {
            return None;
        }
        let cols = sizes.values().map(|(cols, _)| *cols).min().unwrap_or(1);
        let rows = sizes.values().map(|(_, rows)| *rows).min().unwrap_or(1);
        Some((cols, rows))
    }

    fn effective(&self) -> (u16, u16) {
        Self::minimum(&self.local_sizes)
            .or_else(|| Self::minimum(&self.remote_sizes))
            .unwrap_or(self.current)
    }

    fn insert(
        &mut self,
        connection_id: u64,
        priority: ViewportPriority,
        cols: u16,
        rows: u16,
    ) -> Option<(u16, u16)> {
        match priority {
            ViewportPriority::Local => {
                self.remote_sizes.remove(&connection_id);
                self.local_sizes.insert(connection_id, (cols, rows));
            }
            ViewportPriority::Remote => {
                self.local_sizes.remove(&connection_id);
                self.remote_sizes.insert(connection_id, (cols, rows));
            }
        }
        let next = self.effective();
        if next == self.current {
            return None;
        }
        self.current = next;
        Some(next)
    }

    fn remove(&mut self, connection_id: u64) -> Option<(u16, u16)> {
        if self.local_sizes.remove(&connection_id).is_none()
            && self.remote_sizes.remove(&connection_id).is_none()
        {
            return None;
        }
        let next = self.effective();
        if next == self.current {
            return None;
        }
        self.current = next;
        Some(next)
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
    label: Mutex<String>,
    input: Mutex<Box<dyn Write + Send>>,
    master: Mutex<Box<dyn MasterPty>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    history: Arc<Mutex<OutputRing>>,
    events: broadcast::Sender<SessionEvent>,
    alive: Arc<AtomicBool>,
    viewport: Mutex<ViewportSet>,
}

impl Session {
    fn spawn(
        id: u64,
        spec: &ShellSpec,
        on_exit: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Result<Self> {
        let pty = native_pty_system().openpty(PtySize {
            rows: INITIAL_ROWS,
            cols: INITIAL_COLS,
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
            if let Some(on_exit) = on_exit {
                on_exit();
            }
            let _ = child.wait();
        });

        Ok(Self {
            id,
            cwd: spec.home.clone(),
            label: Mutex::new(format!("终端 #{id}")),
            input: Mutex::new(writer),
            master: Mutex::new(master),
            killer: Mutex::new(killer),
            history,
            events,
            alive,
            viewport: Mutex::new(ViewportSet::new(INITIAL_COLS, INITIAL_ROWS)),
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

    pub fn label(&self) -> String {
        lock(&self.label).clone()
    }

    fn set_label(&self, label: String) -> bool {
        let mut current = lock(&self.label);
        if *current == label {
            return false;
        }
        *current = label;
        true
    }

    pub fn viewport_size(&self) -> (u16, u16) {
        lock(&self.viewport).current()
    }

    /// 记录连接端希望的终端尺寸。本机连接存在时始终优先采用本机尺寸；
    /// 没有本机连接时，远端连接之间才取最小行列数。
    pub fn set_viewport(
        &self,
        connection_id: u64,
        priority: ViewportPriority,
        cols: u16,
        rows: u16,
    ) -> Result<()> {
        let cols = cols.clamp(1, 500);
        let rows = rows.clamp(1, 200);
        let updated = lock(&self.viewport).insert(connection_id, priority, cols, rows);
        if let Some((cols, rows)) = updated {
            // 先广播新尺寸，再触发 PTY resize。否则全屏 TUI 收到 SIGWINCH 后立刻重绘，
            // 新尺寸下的输出可能先于尺寸通知到达客户端，导致渲染错位。
            let _ = self.events.send(SessionEvent::Resized { cols, rows });
            self.apply_resize(cols, rows)?;
        }
        Ok(())
    }

    /// 连接断开后移除它的尺寸约束，并按本机优先规则重新计算共享 PTY 尺寸。
    pub fn detach(&self, connection_id: u64) {
        let updated = lock(&self.viewport).remove(connection_id);
        let Some((cols, rows)) = updated else {
            return;
        };
        let _ = self.events.send(SessionEvent::Resized { cols, rows });
        let _ = self.apply_resize(cols, rows);
    }

    fn apply_resize(&self, cols: u16, rows: u16) -> Result<()> {
        lock(&self.master).resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })
    }

    /// 所有已认证并附加到会话的客户端都可以直接写入终端。
    pub fn write(&self, data: &[u8]) -> std::io::Result<()> {
        let mut input = lock(&self.input);
        input.write_all(data)?;
        input.flush()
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
    lifecycle: Arc<SessionLifecycle>,
}

struct SessionLifecycle {
    registry: Mutex<SessionRegistry>,
    events: broadcast::Sender<SessionLifecycleEvent>,
    epoch: String,
}

struct SessionRegistry {
    sessions: HashMap<u64, SessionEntry>,
    creation_requests: HashMap<String, u64>,
    revision: u64,
}

struct SessionEntry {
    session: Arc<Session>,
    revision: u64,
    create_request_id: Option<String>,
}

impl SessionRegistry {
    fn next_revision(&mut self) -> u64 {
        self.revision = self.revision.saturating_add(1);
        self.revision
    }
}

impl SessionManager {
    pub fn new(spec: ShellSpec) -> Self {
        let (events, _) = broadcast::channel(EVENT_CAPACITY);
        Self {
            spec,
            next_id: AtomicU64::new(1),
            next_connection_id: AtomicU64::new(1),
            lifecycle: Arc::new(SessionLifecycle {
                registry: Mutex::new(SessionRegistry {
                    sessions: HashMap::new(),
                    creation_requests: HashMap::new(),
                    revision: 0,
                }),
                events,
                epoch: process_epoch(),
            }),
        }
    }

    pub fn next_connection_id(&self) -> u64 {
        self.next_connection_id.fetch_add(1, Ordering::Relaxed)
    }

    pub fn create(&self, cwd: PathBuf) -> Result<Arc<Session>> {
        self.spawn_and_register(cwd, None)?
            .context("创建终端时没有返回会话")
    }

    pub fn create_for_request(
        &self,
        request_id: &str,
        cwd: PathBuf,
    ) -> Result<Option<Arc<Session>>> {
        {
            let registry = lock(&self.lifecycle.registry);
            if let Some(id) = registry.creation_requests.get(request_id) {
                return Ok(registry
                    .sessions
                    .get(id)
                    .filter(|entry| entry.session.is_alive())
                    .map(|entry| Arc::clone(&entry.session)));
            }
        }

        self.spawn_and_register(cwd, Some(request_id.to_string()))
    }

    fn spawn_and_register(
        &self,
        cwd: PathBuf,
        create_request_id: Option<String>,
    ) -> Result<Option<Arc<Session>>> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let lifecycle = Arc::clone(&self.lifecycle);
        let on_exit: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            remove_session_from_lifecycle(&lifecycle, id);
        });
        let spec = ShellSpec {
            program: self.spec.program.clone(),
            home: cwd,
        };
        let session = Arc::new(Session::spawn(id, &spec, Some(on_exit))?);

        let mut registry = lock(&self.lifecycle.registry);
        if let Some(request_id) = create_request_id.as_deref()
            && let Some(existing_id) = registry.creation_requests.get(request_id).copied()
        {
            let existing = registry
                .sessions
                .get(&existing_id)
                .filter(|entry| entry.session.is_alive())
                .map(|entry| Arc::clone(&entry.session));
            drop(registry);
            // 并发重复创建请求只保留先注册的 session，避免同请求产生两个 PTY。
            session.end();
            return Ok(existing);
        }
        if !session.is_alive() {
            drop(registry);
            return Ok(None);
        }

        let revision = registry.next_revision();
        let registered_request_id = create_request_id.clone();
        registry.sessions.insert(
            id,
            SessionEntry {
                session: Arc::clone(&session),
                revision,
                create_request_id: create_request_id.clone(),
            },
        );
        if let Some(request_id) = create_request_id {
            registry.creation_requests.insert(request_id, id);
        }
        let info = SessionInfo {
            id,
            label: session.label(),
            cwd: session.cwd().to_path_buf(),
            revision,
            create_request_id: registered_request_id,
        };
        let _ = self.lifecycle.events.send(SessionLifecycleEvent::Upsert {
            revision,
            session: info,
        });
        Ok(Some(session))
    }

    pub fn get(&self, id: u64) -> Option<Arc<Session>> {
        let registry = lock(&self.lifecycle.registry);
        registry
            .sessions
            .get(&id)
            .filter(|entry| entry.session.is_alive())
            .map(|entry| Arc::clone(&entry.session))
    }

    pub fn alive_sessions(&self) -> Vec<Arc<Session>> {
        let registry = lock(&self.lifecycle.registry);
        let mut sessions: Vec<_> = registry
            .sessions
            .values()
            .filter(|entry| entry.session.is_alive())
            .map(|entry| Arc::clone(&entry.session))
            .collect();
        sessions.sort_by_key(|session| session.id());
        sessions
    }

    #[cfg(test)]
    pub fn subscribe_lifecycle(&self) -> broadcast::Receiver<SessionLifecycleEvent> {
        self.lifecycle.events.subscribe()
    }

    /// 先订阅再取快照；快照前已经发生的事件会在接收端重复到达，由客户端按修订号幂等忽略。
    pub fn subscribe_and_snapshot(
        &self,
    ) -> (broadcast::Receiver<SessionLifecycleEvent>, SessionSnapshot) {
        let events = self.lifecycle.events.subscribe();
        (events, self.snapshot())
    }

    pub fn info(&self, id: u64) -> Option<SessionInfo> {
        let registry = lock(&self.lifecycle.registry);
        let entry = registry.sessions.get(&id)?;
        entry.session.is_alive().then(|| SessionInfo {
            id,
            label: entry.session.label(),
            cwd: entry.session.cwd().to_path_buf(),
            revision: entry.revision,
            create_request_id: entry.create_request_id.clone(),
        })
    }

    pub fn snapshot(&self) -> SessionSnapshot {
        let registry = lock(&self.lifecycle.registry);
        let mut sessions: Vec<SessionInfo> = registry
            .sessions
            .values()
            .filter(|entry| entry.session.is_alive())
            .map(|entry| SessionInfo {
                id: entry.session.id(),
                label: entry.session.label(),
                cwd: entry.session.cwd().to_path_buf(),
                revision: entry.revision,
                create_request_id: entry.create_request_id.clone(),
            })
            .collect();
        sessions.sort_by_key(|session| session.id);
        SessionSnapshot {
            epoch: self.lifecycle.epoch.clone(),
            revision: registry.revision,
            sessions,
        }
    }

    pub fn epoch(&self) -> &str {
        &self.lifecycle.epoch
    }

    pub fn update_label(&self, id: u64, label: String) -> Option<SessionInfo> {
        let mut registry = lock(&self.lifecycle.registry);
        let (changed, current_label, cwd, create_request_id, previous_revision) = {
            let entry = registry.sessions.get_mut(&id)?;
            if !entry.session.is_alive() {
                return None;
            }
            let changed = entry.session.set_label(label);
            (
                changed,
                entry.session.label(),
                entry.session.cwd().to_path_buf(),
                entry.create_request_id.clone(),
                entry.revision,
            )
        };
        if !changed {
            return Some(SessionInfo {
                id,
                label: current_label,
                cwd,
                revision: previous_revision,
                create_request_id,
            });
        }

        let revision = registry.next_revision();
        let entry = registry
            .sessions
            .get_mut(&id)
            .expect("session remained registered under the same lifecycle lock");
        entry.revision = revision;
        let info = SessionInfo {
            id,
            label: current_label,
            cwd,
            revision,
            create_request_id,
        };
        let _ = self.lifecycle.events.send(SessionLifecycleEvent::Upsert {
            revision,
            session: info.clone(),
        });
        Some(info)
    }

    /// 返回本次结束操作分配的生命周期修订号；不存在或已经移除时返回 None。
    pub fn end(&self, id: u64) -> Option<u64> {
        let (session, revision) = {
            let mut registry = lock(&self.lifecycle.registry);
            let entry = registry.sessions.remove(&id)?;
            let revision = registry.next_revision();
            let _ = self.lifecycle.events.send(SessionLifecycleEvent::Removed {
                revision,
                session_id: id,
            });
            (entry.session, revision)
        };
        session.end();
        Some(revision)
    }
}

fn remove_session_from_lifecycle(lifecycle: &SessionLifecycle, id: u64) {
    let mut registry = lock(&lifecycle.registry);
    if registry.sessions.remove(&id).is_none() {
        return;
    }
    let revision = registry.next_revision();
    let _ = lifecycle.events.send(SessionLifecycleEvent::Removed {
        revision,
        session_id: id,
    });
}

fn process_epoch() -> String {
    let mut bytes = [0u8; 8];
    if getrandom::fill(&mut bytes).is_ok() {
        return bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("{}-{nanos:032x}", std::process::id())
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
    #[cfg(unix)]
    fn duplicate_create_requests_only_publish_one_upsert() {
        let manager = SessionManager::new(ShellSpec {
            program: "/bin/sh".into(),
            home: std::env::temp_dir(),
        });
        let mut events = manager.subscribe_lifecycle();
        let first = manager
            .create_for_request("same-request", std::env::temp_dir())
            .unwrap()
            .unwrap();
        let second = manager
            .create_for_request("same-request", std::env::temp_dir())
            .unwrap()
            .unwrap();
        assert_eq!(first.id(), second.id());
        assert!(matches!(
            events.try_recv().unwrap(),
            SessionLifecycleEvent::Upsert { revision: 1, .. }
        ));
        assert!(events.try_recv().is_err());
        let snapshot = manager.snapshot();
        assert_eq!(snapshot.revision, 1);
        assert_eq!(snapshot.sessions.len(), 1);
        assert_eq!(snapshot.sessions[0].create_request_id.as_deref(), Some("same-request"));
        manager.end(first.id());
    }

    #[test]
    #[cfg(unix)]
    fn natural_shell_exit_removes_the_session_and_broadcasts_removal() {
        let manager = SessionManager::new(ShellSpec {
            program: "/bin/sh".into(),
            home: std::env::temp_dir(),
        });
        let mut events = manager.subscribe_lifecycle();
        let session = manager.create(std::env::temp_dir()).unwrap();
        let id = session.id();
        assert!(matches!(
            events.try_recv().unwrap(),
            SessionLifecycleEvent::Upsert { revision: 1, .. }
        ));

        // 不经过 SessionManager::end，直接让 shell 自己退出，验证读线程的退出回调路径。
        session.write(b"exit\n").unwrap();
        let started = std::time::Instant::now();
        loop {
            match events.try_recv() {
                Ok(SessionLifecycleEvent::Removed {
                    revision,
                    session_id,
                }) => {
                    assert_eq!(session_id, id);
                    assert_eq!(revision, 2);
                    break;
                }
                Err(broadcast::error::TryRecvError::Empty) => {
                    assert!(
                        started.elapsed() < std::time::Duration::from_secs(3),
                        "自然退出的会话未广播移除事件"
                    );
                    thread::sleep(std::time::Duration::from_millis(10));
                }
                other => panic!("unexpected lifecycle event: {other:?}"),
            }
        }
        assert!(manager.get(id).is_none());
        assert!(manager.snapshot().sessions.is_empty());
    }

    #[test]
    #[cfg(unix)]
    fn session_lifecycle_has_monotonic_revisions_for_create_rename_and_end() {
        let manager = SessionManager::new(ShellSpec {
            program: "/bin/sh".into(),
            home: std::env::temp_dir(),
        });
        let mut updates = manager.subscribe_lifecycle();
        let session = manager.create(std::env::temp_dir()).unwrap();
        let id = session.id();

        let SessionLifecycleEvent::Upsert {
            revision,
            session: created,
        } = updates.try_recv().unwrap()
        else {
            panic!("expected create upsert");
        };
        assert_eq!(revision, 1);
        assert_eq!(created.id, id);
        assert_eq!(created.label, format!("终端 #{id}"));

        let renamed = manager.update_label(id, "Codex 任务".into()).unwrap();
        assert_eq!(renamed.label, "Codex 任务");
        assert_eq!(renamed.revision, 2);
        assert_eq!(
            updates.try_recv().unwrap(),
            SessionLifecycleEvent::Upsert {
                revision: 2,
                session: renamed.clone(),
            }
        );

        // 相同名称不重复分配修订号或广播，避免自动标题轮询造成事件风暴。
        let unchanged = manager.update_label(id, "Codex 任务".into()).unwrap();
        assert_eq!(unchanged.revision, 2);
        assert!(updates.try_recv().is_err());

        let end_revision = manager.end(id).unwrap();
        assert_eq!(end_revision, 3);
        assert_eq!(
            updates.try_recv().unwrap(),
            SessionLifecycleEvent::Removed {
                revision: 3,
                session_id: id,
            }
        );
        assert_eq!(manager.snapshot().revision, 3);
        assert!(manager.snapshot().sessions.is_empty());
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

    #[test]
    fn local_viewport_is_not_reduced_by_remote_clients_and_falls_back_on_detach() {
        let mut viewports = ViewportSet::new(100, 32);
        assert_eq!(viewports.current(), (100, 32));
        assert_eq!(
            viewports.insert(1, ViewportPriority::Remote, 90, 30),
            Some((90, 30))
        );
        assert_eq!(
            viewports.insert(2, ViewportPriority::Remote, 70, 25),
            Some((70, 25))
        );

        // 本机连接出现后成为共享 PTY 的唯一尺寸来源，远端连接不能继续压缩它。
        assert_eq!(
            viewports.insert(3, ViewportPriority::Local, 140, 48),
            Some((140, 48))
        );
        assert_eq!(viewports.insert(2, ViewportPriority::Remote, 40, 18), None);
        assert_eq!(viewports.current(), (140, 48));

        // 本机尺寸变化仍然立即生效。
        assert_eq!(
            viewports.insert(3, ViewportPriority::Local, 160, 52),
            Some((160, 52))
        );

        // 本机断开后，才回退到剩余远端连接中的最小尺寸。
        assert_eq!(viewports.remove(3), Some((40, 18)));
        assert_eq!(viewports.remove(2), Some((90, 30)));
        assert_eq!(viewports.remove(1), None);
        assert_eq!(viewports.current(), (90, 30));
    }
}
