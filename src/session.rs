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

use crate::platform::ShellDialect;
use anyhow::{Context, Result};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::sync::broadcast;

#[cfg(windows)]
use crate::platform::windows::process::{ProcessJob, terminate_unmanaged_process_tree};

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

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionEndStatus {
    pub tree_cleanup: &'static str,
    pub residual_count: u32,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShutdownReport {
    pub ended: usize,
    pub degraded: usize,
    pub residual_count: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewportPriority {
    Local,
    Remote,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionLabelSource {
    Auto,
    Manual,
}

impl SessionLabelSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Manual => "manual",
        }
    }
}

/// 服务端会话集合的唯一事实记录。`revision` 是该会话最后一次变更时的全局修订号。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionInfo {
    pub id: u64,
    pub label: String,
    pub label_source: SessionLabelSource,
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
    end_lock: Arc<Mutex<()>>,
    shell_dialect: ShellDialect,
    viewport: Mutex<ViewportSet>,
    cleanup_result: Arc<Mutex<Option<SessionEndStatus>>>,
    #[cfg(windows)]
    process_job: Option<Arc<ProcessJob>>,
    #[cfg(windows)]
    fallback_pid: Option<u32>,
}

impl Session {
    fn spawn(
        id: u64,
        spec: &ShellSpec,
        on_exit: Option<Arc<dyn Fn(SessionEndStatus) + Send + Sync>>,
    ) -> Result<Self> {
        #[cfg(windows)]
        let mut pending_job = ProcessJob::create(id).ok();

        let pty = native_pty_system().openpty(PtySize {
            rows: INITIAL_ROWS,
            cols: INITIAL_COLS,
            pixel_width: 0,
            pixel_height: 0,
        })?;

        #[cfg(windows)]
        let mut command = if pending_job.is_some() {
            CommandBuilder::new(pty_host_program()?)
        } else {
            CommandBuilder::new(&spec.program)
        };
        #[cfg(not(windows))]
        let mut command = CommandBuilder::new(&spec.program);
        command.cwd(&spec.home);
        command.env("TERM", "xterm-256color");

        #[cfg(windows)]
        if let Some(job) = pending_job.as_ref() {
            command.env("MYSERVER_PTY_HOST_JOB", job.job_name());
            command.env("MYSERVER_PTY_HOST_PIPE", job.pipe_name());
            command.env("MYSERVER_PTY_HOST_TOKEN", job.token());
            command.env(
                "MYSERVER_PTY_HOST_SERVER_PID",
                std::process::id().to_string(),
            );
            command.env("MYSERVER_PTY_HOST_SHELL", &spec.program);
            command.env(
                "MYSERVER_PTY_HOST_DIALECT",
                windows_shell_dialect(&spec.program),
            );
            command.env("MYSERVER_PTY_HOST_CWD", &spec.home);
        }

        let child = pty
            .slave
            .spawn_command(command)
            .context("启动本机 shell 失败")?;
        let killer = child.clone_killer();
        #[cfg(windows)]
        let mut killer = killer;
        #[cfg(windows)]
        let fallback_pid = if pending_job.is_none() {
            child.process_id()
        } else {
            None
        };
        #[cfg(windows)]
        let process_job = if let Some(mut job) = pending_job.take() {
            job.host_pid(child.process_id());
            if let Err(error) = job.complete_handshake() {
                let report = job.cleanup();
                let _ = killer.kill();
                anyhow::bail!(
                    "myserver-pty-host ready/resume 握手失败：{error:#}; treeCleanup={} residual={}",
                    if report.degraded {
                        "degraded"
                    } else {
                        "complete"
                    },
                    report.residual_count
                );
            }
            Some(Arc::new(job))
        } else {
            None
        };
        drop(pty.slave);

        let mut reader = pty.master.try_clone_reader()?;
        let writer = pty.master.take_writer()?;
        let master = pty.master;

        let history = Arc::new(Mutex::new(OutputRing::new()));
        let (events, _) = broadcast::channel(EVENT_CAPACITY);
        let alive = Arc::new(AtomicBool::new(true));
        let end_lock = Arc::new(Mutex::new(()));
        let cleanup_result = Arc::new(Mutex::new(None));
        let shell_dialect = crate::platform::shell_dialect(&spec.program);

        let reader_history = Arc::clone(&history);
        let reader_events = events.clone();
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
        });

        let monitor_alive = Arc::clone(&alive);
        let monitor_end_lock = Arc::clone(&end_lock);
        let monitor_cleanup_result = Arc::clone(&cleanup_result);
        let monitor_events = events.clone();
        #[cfg(windows)]
        let monitor_job = process_job.as_ref().map(Arc::clone);
        #[cfg(windows)]
        let monitor_fallback_pid = fallback_pid;
        thread::spawn(move || {
            let mut child = child;
            let _ = child.wait();
            let _end_guard = lock(&monitor_end_lock);
            if monitor_alive.swap(false, Ordering::AcqRel) {
                #[cfg(windows)]
                let cleanup = windows_cleanup_status(monitor_job.as_ref(), monitor_fallback_pid);
                #[cfg(not(windows))]
                let cleanup = SessionEndStatus {
                    tree_cleanup: "complete",
                    ..SessionEndStatus::default()
                };
                *lock(&monitor_cleanup_result) = Some(cleanup.clone());
                let _ = monitor_events.send(SessionEvent::Exited);
                if let Some(on_exit) = on_exit {
                    on_exit(cleanup);
                }
            }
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
            end_lock,
            shell_dialect,
            viewport: Mutex::new(ViewportSet::new(INITIAL_COLS, INITIAL_ROWS)),
            cleanup_result,
            #[cfg(windows)]
            process_job,
            #[cfg(windows)]
            fallback_pid,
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

    pub fn shell_dialect(&self) -> ShellDialect {
        self.shell_dialect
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

    pub fn end(&self) -> SessionEndStatus {
        let _end_guard = lock(&self.end_lock);
        if self.alive.swap(false, Ordering::AcqRel) {
            #[cfg(windows)]
            let status = windows_cleanup_status(self.process_job.as_ref(), self.fallback_pid);
            #[cfg(not(windows))]
            let status = SessionEndStatus {
                tree_cleanup: "complete",
                ..SessionEndStatus::default()
            };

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
            *lock(&self.cleanup_result) = Some(status.clone());
            let _ = self.events.send(SessionEvent::Exited);
            status
        } else {
            lock(&self.cleanup_result).clone().unwrap_or_default()
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.end();
    }
}

pub struct SessionManager {
    spec: std::sync::RwLock<ShellSpec>,
    end_lock: Mutex<()>,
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
    ended: HashMap<u64, (u64, SessionEndStatus)>,
    creation_requests: HashMap<String, u64>,
    revision: u64,
}

struct SessionEntry {
    session: Arc<Session>,
    revision: u64,
    create_request_id: Option<String>,
    label_source: SessionLabelSource,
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
            spec: std::sync::RwLock::new(spec),
            end_lock: Mutex::new(()),
            next_id: AtomicU64::new(1),
            next_connection_id: AtomicU64::new(1),
            lifecycle: Arc::new(SessionLifecycle {
                registry: Mutex::new(SessionRegistry {
                    sessions: HashMap::new(),
                    ended: HashMap::new(),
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

    pub fn set_shell_program(&self, program: String) {
        self.spec
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .program = program;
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
        let on_exit: Arc<dyn Fn(SessionEndStatus) + Send + Sync> = Arc::new(move |status| {
            remove_session_from_lifecycle(&lifecycle, id, status);
        });
        let spec = ShellSpec {
            program: self
                .spec
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .program
                .clone(),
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
                label_source: SessionLabelSource::Auto,
            },
        );
        if let Some(request_id) = create_request_id {
            registry.creation_requests.insert(request_id, id);
        }
        let info = SessionInfo {
            id,
            label: session.label(),
            label_source: SessionLabelSource::Auto,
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
            label_source: entry.label_source,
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
                label_source: entry.label_source,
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

    #[cfg(test)]
    pub fn update_label(&self, id: u64, label: String) -> Option<SessionInfo> {
        self.update_label_with_source(id, label, SessionLabelSource::Manual)
    }

    pub fn update_label_with_source(
        &self,
        id: u64,
        label: String,
        label_source: SessionLabelSource,
    ) -> Option<SessionInfo> {
        let mut registry = lock(&self.lifecycle.registry);
        let (changed, current_label, cwd, create_request_id, previous_revision) = {
            let entry = registry.sessions.get_mut(&id)?;
            if !entry.session.is_alive() {
                return None;
            }
            let label_changed = entry.session.set_label(label);
            let source_changed = entry.label_source != label_source;
            if source_changed {
                entry.label_source = label_source;
            }
            (
                label_changed || source_changed,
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
                label_source,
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
            label_source,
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
        self.end_with_status(id).map(|(revision, _)| revision)
    }

    pub fn end_with_status(&self, id: u64) -> Option<(u64, SessionEndStatus)> {
        let _end_guard = lock(&self.end_lock);
        let (session, revision) = {
            let mut registry = lock(&self.lifecycle.registry);
            let Some(entry) = registry.sessions.remove(&id) else {
                return registry.ended.get(&id).cloned();
            };
            let revision = registry.next_revision();
            let _ = self.lifecycle.events.send(SessionLifecycleEvent::Removed {
                revision,
                session_id: id,
            });
            (entry.session, revision)
        };
        let status = session.end();
        lock(&self.lifecycle.registry)
            .ended
            .insert(id, (revision, status.clone()));
        Some((revision, status))
    }

    pub fn end_all(&self) -> ShutdownReport {
        let _end_guard = lock(&self.end_lock);
        let sessions = {
            let mut registry = lock(&self.lifecycle.registry);
            let entries = std::mem::take(&mut registry.sessions);
            let mut selected = Vec::with_capacity(entries.len());
            for (id, entry) in entries {
                let revision = registry.next_revision();
                let _ = self.lifecycle.events.send(SessionLifecycleEvent::Removed {
                    revision,
                    session_id: id,
                });
                selected.push((id, revision, entry.session));
            }
            selected
        };

        let statuses = std::thread::scope(|scope| {
            sessions
                .iter()
                .map(|(_, _, session)| scope.spawn(move || session.end()))
                .map(|worker| {
                    worker.join().unwrap_or_else(|_| SessionEndStatus {
                        tree_cleanup: "degraded",
                        residual_count: 1,
                        detail: Some("终端清理线程异常退出".into()),
                    })
                })
                .collect::<Vec<_>>()
        });
        {
            let mut registry = lock(&self.lifecycle.registry);
            for ((id, revision, _), status) in sessions.iter().zip(&statuses) {
                registry.ended.insert(*id, (*revision, status.clone()));
            }
        }
        ShutdownReport {
            ended: statuses.len(),
            degraded: statuses
                .iter()
                .filter(|status| status.tree_cleanup == "degraded")
                .count(),
            residual_count: statuses.iter().map(|status| status.residual_count).sum(),
        }
    }
}

#[cfg(windows)]
fn windows_cleanup_status(
    process_job: Option<&Arc<ProcessJob>>,
    fallback_pid: Option<u32>,
) -> SessionEndStatus {
    if let Some(job) = process_job {
        let report = job.cleanup();
        SessionEndStatus {
            tree_cleanup: if report.degraded {
                "degraded"
            } else {
                "complete"
            },
            residual_count: report.residual_count,
            detail: report.detail,
        }
    } else if let Some(pid) = fallback_pid {
        let report = terminate_unmanaged_process_tree(pid);
        SessionEndStatus {
            tree_cleanup: "degraded",
            residual_count: report.residual_count,
            detail: report.detail,
        }
    } else {
        SessionEndStatus::default()
    }
}

#[cfg(windows)]
fn pty_host_program() -> Result<PathBuf> {
    let current = std::env::current_exe().context("无法定位 myserver 当前可执行文件")?;
    let file_name = "myserver-pty-host.exe";
    let candidates = current
        .parent()
        .map(|parent| {
            vec![
                parent.join(file_name),
                parent.parent().unwrap_or(parent).join(file_name),
            ]
        })
        .unwrap_or_default();
    candidates
        .into_iter()
        .find(|candidate| candidate.is_file())
        .with_context(|| format!("未找到 {file_name}，请同时构建 myserver-pty-host.exe"))
}

#[cfg(windows)]
fn windows_shell_dialect(program: &str) -> &'static str {
    let name = std::path::Path::new(program)
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    if name.eq_ignore_ascii_case("pwsh.exe") {
        "powershell-7"
    } else if name.eq_ignore_ascii_case("powershell.exe") {
        "windows-powershell"
    } else if name.eq_ignore_ascii_case("bash.exe") {
        "git-bash"
    } else {
        "cmd"
    }
}

fn remove_session_from_lifecycle(lifecycle: &SessionLifecycle, id: u64, status: SessionEndStatus) {
    let mut registry = lock(&lifecycle.registry);
    if registry.sessions.remove(&id).is_none() {
        return;
    }
    let revision = registry.next_revision();
    registry.ended.insert(id, (revision, status));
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

    fn shell_spec() -> ShellSpec {
        let shell = crate::platform::shell::resolve_shells(None)
            .selected
            .expect("the test host must provide a shell");
        ShellSpec {
            program: shell.program.to_string_lossy().into_owned(),
            home: std::env::temp_dir(),
        }
    }

    fn exit_command() -> &'static [u8] {
        if cfg!(windows) { b"exit\r" } else { b"exit\n" }
    }

    #[test]
    fn a_desktop_create_request_reuses_its_session_after_reconnect() {
        let manager = SessionManager::new(shell_spec());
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
    fn duplicate_create_requests_only_publish_one_upsert() {
        let manager = SessionManager::new(shell_spec());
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
        assert_eq!(
            snapshot.sessions[0].create_request_id.as_deref(),
            Some("same-request")
        );
        manager.end(first.id());
    }

    #[test]
    fn natural_shell_exit_removes_the_session_and_broadcasts_removal() {
        let manager = SessionManager::new(shell_spec());
        let mut events = manager.subscribe_lifecycle();
        let session = manager.create(std::env::temp_dir()).unwrap();
        let id = session.id();
        assert!(matches!(
            events.try_recv().unwrap(),
            SessionLifecycleEvent::Upsert { revision: 1, .. }
        ));

        // shell 自行退出时，验证进程监视器的退出回调路径。
        session.write(exit_command()).unwrap();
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
        let end_report = manager.end_with_status(id).unwrap();
        assert_eq!(end_report.0, 2);
        assert_eq!(manager.end_with_status(id), Some(end_report));
    }

    #[test]
    fn session_lifecycle_has_monotonic_revisions_for_create_rename_and_end() {
        let manager = SessionManager::new(shell_spec());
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
        assert_eq!(created.label_source, SessionLabelSource::Auto);

        let renamed = manager.update_label(id, "Codex 任务".into()).unwrap();
        assert_eq!(renamed.label, "Codex 任务");
        assert_eq!(renamed.label_source, SessionLabelSource::Manual);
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
    fn label_source_changes_are_versioned_even_when_the_label_is_unchanged() {
        let manager = SessionManager::new(shell_spec());
        let mut updates = manager.subscribe_lifecycle();
        let session = manager.create(std::env::temp_dir()).unwrap();
        let id = session.id();
        assert!(matches!(
            updates.try_recv().unwrap(),
            SessionLifecycleEvent::Upsert { revision: 1, .. }
        ));

        let automatic = manager
            .update_label_with_source(id, "Codex 任务".into(), SessionLabelSource::Auto)
            .unwrap();
        assert_eq!(automatic.label_source, SessionLabelSource::Auto);
        assert_eq!(automatic.revision, 2);
        assert!(matches!(
            updates.try_recv().unwrap(),
            SessionLifecycleEvent::Upsert { revision: 2, .. }
        ));

        let manual = manager
            .update_label_with_source(id, "Codex 任务".into(), SessionLabelSource::Manual)
            .unwrap();
        assert_eq!(manual.label_source, SessionLabelSource::Manual);
        assert_eq!(manual.revision, 3);
        assert!(matches!(
            updates.try_recv().unwrap(),
            SessionLifecycleEvent::Upsert { revision: 3, .. }
        ));

        let unchanged = manager
            .update_label_with_source(id, "Codex 任务".into(), SessionLabelSource::Manual)
            .unwrap();
        assert_eq!(unchanged.revision, 3);
        assert!(updates.try_recv().is_err());
        manager.end(id);
    }

    #[test]
    fn end_all_removes_sessions_and_reports_tree_cleanup_results() {
        let manager = SessionManager::new(shell_spec());
        manager.create(std::env::temp_dir()).unwrap();
        manager.create(std::env::temp_dir()).unwrap();
        let report = manager.end_all();
        assert_eq!(report.ended, 2);
        assert_eq!(report.degraded, 0);
        assert_eq!(report.residual_count, 0);
        assert!(manager.alive_sessions().is_empty());
    }

    #[test]
    fn concurrent_end_calls_return_the_same_completed_cleanup_report() {
        let manager = SessionManager::new(shell_spec());
        let session = manager.create(std::env::temp_dir()).unwrap();
        let workers: Vec<_> = (0..8)
            .map(|_| {
                let session = Arc::clone(&session);
                thread::spawn(move || session.end())
            })
            .collect();
        let statuses: Vec<_> = workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect();
        assert!(statuses.windows(2).all(|pair| pair[0] == pair[1]));
    }

    // ConPTY and Win32 Job accounting are only available on a real Windows host.
    #[cfg(windows)]
    #[test]
    fn native_conpty_shells_echo_resize_and_clean_their_job_trees() {
        let resolution = crate::platform::shell::resolve_shells(None);
        assert!(resolution.selection_available);
        assert!(
            resolution
                .shells
                .iter()
                .any(|shell| { shell.dialect == ShellDialect::Cmd })
        );
        assert!(
            resolution
                .shells
                .iter()
                .any(|shell| { shell.dialect == ShellDialect::WindowsPowerShell })
        );

        for shell in resolution.shells {
            let manager = SessionManager::new(ShellSpec {
                program: shell.program.to_string_lossy().into_owned(),
                home: std::env::temp_dir(),
            });
            let session = manager.create(std::env::temp_dir()).unwrap();
            let job = session
                .process_job
                .as_ref()
                .expect("native Windows sessions must use the named Job Object")
                .clone();
            assert!(job.active_processes().unwrap() >= 1);
            session
                .set_viewport(1, ViewportPriority::Local, 120, 40)
                .unwrap();

            let marker = format!("MYSERVER_NATIVE_{}_中文", shell.dialect.as_str());
            let command = match shell.dialect {
                ShellDialect::Cmd => format!("chcp 65001>nul & echo {marker}\r"),
                ShellDialect::WindowsPowerShell | ShellDialect::PowerShell7 => {
                    format!("Write-Output {marker}\r")
                }
                ShellDialect::GitBash => format!("printf '{marker}\\n'\r"),
                #[cfg(not(windows))]
                ShellDialect::Posix => unreachable!(),
            };
            session.write(command.as_bytes()).unwrap();
            wait_for_output(&session, &marker);

            if shell.dialect == ShellDialect::Cmd {
                session.write(b"ping.exe -t 127.0.0.1\r").unwrap();
                wait_for_output(&session, "Pinging");
                session.write(&[0x03]).unwrap();
                session.write(b"echo MYSERVER_AFTER_CTRL_C\r").unwrap();
                wait_for_output(&session, "MYSERVER_AFTER_CTRL_C");

                session
                    .write(b"start /b cmd.exe /c ping.exe -n 20 127.0.0.1\r")
                    .unwrap();
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                while job.active_processes().unwrap_or_default() < 2
                    && std::time::Instant::now() < deadline
                {
                    thread::sleep(std::time::Duration::from_millis(20));
                }
                assert!(job.active_processes().unwrap() >= 2);
            }

            let status = session.end();
            assert_eq!(status.tree_cleanup, "complete", "{shell:?}: {status:?}");
            assert_eq!(status.residual_count, 0);
            assert_eq!(job.active_processes().unwrap(), 0);
            assert_eq!(session.end(), status);
        }
    }

    // This process-tree loop exercises native Job Object accounting, so Linux only runs shared state tests.
    #[cfg(windows)]
    #[test]
    fn native_job_tree_cleanup_succeeds_for_twenty_shell_descendant_cycles() {
        let command_shell = crate::platform::shell::resolve_shells(None)
            .shells
            .into_iter()
            .find(|shell| shell.dialect == ShellDialect::Cmd)
            .expect("Windows CI must provide cmd.exe");
        for _ in 0..20 {
            let manager = SessionManager::new(ShellSpec {
                program: command_shell.program.to_string_lossy().into_owned(),
                home: std::env::temp_dir(),
            });
            let session = manager.create(std::env::temp_dir()).unwrap();
            let job = session.process_job.as_ref().unwrap().clone();
            session
                .write(b"start /b cmd.exe /c ping.exe -n 20 127.0.0.1\r")
                .unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while job.active_processes().unwrap_or_default() < 2
                && std::time::Instant::now() < deadline
            {
                thread::sleep(std::time::Duration::from_millis(20));
            }
            assert!(job.active_processes().unwrap() >= 2);
            let status = session.end();
            assert_eq!(status.tree_cleanup, "complete", "{status:?}");
            assert_eq!(job.active_processes().unwrap(), 0);
        }
    }

    // The host watcher must clean Job members after a shell exits on its own.
    #[cfg(windows)]
    #[test]
    fn native_shell_exit_cleans_its_remaining_job_descendants() {
        let shell = crate::platform::shell::resolve_shells(None)
            .shells
            .into_iter()
            .find(|shell| shell.dialect == ShellDialect::Cmd)
            .expect("Windows CI must provide cmd.exe");
        let manager = SessionManager::new(ShellSpec {
            program: shell.program.to_string_lossy().into_owned(),
            home: std::env::temp_dir(),
        });
        let session = manager.create(std::env::temp_dir()).unwrap();
        let job = session.process_job.as_ref().unwrap().clone();
        session
            .write(b"start /b cmd.exe /c ping.exe -n 30 127.0.0.1\r")
            .unwrap();
        let start_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while job.active_processes().unwrap_or_default() < 2
            && std::time::Instant::now() < start_deadline
        {
            thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(job.active_processes().unwrap() >= 2);

        session.write(b"exit\r").unwrap();
        let exit_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while job.active_processes().unwrap_or_default() > 0
            && std::time::Instant::now() < exit_deadline
        {
            thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(job.active_processes().unwrap(), 0);
        let (revision, status) = manager.end_with_status(session.id()).unwrap();
        assert!(revision >= 2);
        assert_eq!(status.tree_cleanup, "complete", "{status:?}");
        assert_eq!(status.residual_count, 0);
    }

    // Host-crash injection exercises a real Windows ConPTY process and Job Object.
    #[cfg(windows)]
    #[test]
    fn native_host_crash_is_detected_and_terminates_the_job_tree() {
        let shell = crate::platform::shell::resolve_shells(None)
            .shells
            .into_iter()
            .find(|shell| shell.dialect == ShellDialect::Cmd)
            .expect("Windows CI must provide cmd.exe");
        let manager = SessionManager::new(ShellSpec {
            program: shell.program.to_string_lossy().into_owned(),
            home: std::env::temp_dir(),
        });
        let session = manager.create(std::env::temp_dir()).unwrap();
        let job = session
            .process_job
            .as_ref()
            .expect("native Windows sessions must use the named Job Object")
            .clone();
        let host_pid = job.host_process_id().expect("PTY host process ID");
        assert!(job.active_processes().unwrap() >= 1);

        let host =
            unsafe { windows_sys::Win32::System::Threading::OpenProcess(0x0001, 0, host_pid) };
        assert!(
            !host.is_null(),
            "OpenProcess must identify the owned PTY host"
        );
        let terminated =
            unsafe { windows_sys::Win32::System::Threading::TerminateProcess(host, 1) };
        unsafe { windows_sys::Win32::Foundation::CloseHandle(host) };
        assert_ne!(terminated, 0, "TerminateProcess must inject the host crash");

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while job.active_processes().unwrap_or_default() > 0 && std::time::Instant::now() < deadline
        {
            thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(job.active_processes().unwrap(), 0);
        let status = session.end();
        assert_eq!(status.tree_cleanup, "complete", "{status:?}");
        assert_eq!(status.residual_count, 0);
    }

    // The host must clean Job members when its independently monitored server exits.
    #[cfg(windows)]
    #[test]
    fn native_host_cleans_shell_descendants_after_server_exit() {
        let shell = crate::platform::shell::resolve_shells(None)
            .shells
            .into_iter()
            .find(|shell| shell.dialect == ShellDialect::Cmd)
            .expect("Windows CI must provide cmd.exe");
        let mut server = std::process::Command::new("ping.exe")
            .args(["-t", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("Windows CI must provide ping.exe");
        let pty = native_pty_system()
            .openpty(PtySize {
                rows: INITIAL_ROWS,
                cols: INITIAL_COLS,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        let mut job = ProcessJob::create(90001).unwrap();
        let mut command = CommandBuilder::new(pty_host_program().unwrap());
        command.env("MYSERVER_PTY_HOST_JOB", job.job_name());
        command.env("MYSERVER_PTY_HOST_PIPE", job.pipe_name());
        command.env("MYSERVER_PTY_HOST_TOKEN", job.token());
        command.env("MYSERVER_PTY_HOST_SERVER_PID", server.id().to_string());
        command.env("MYSERVER_PTY_HOST_SHELL", &shell.program);
        command.env("MYSERVER_PTY_HOST_DIALECT", "cmd");
        command.env("MYSERVER_PTY_HOST_CWD", std::env::temp_dir());
        command.cwd(std::env::temp_dir());
        let mut host = pty.slave.spawn_command(command).unwrap();
        drop(pty.slave);
        job.host_pid(host.process_id());
        job.complete_handshake().unwrap();

        let mut writer = pty.master.take_writer().unwrap();
        writer
            .write_all(b"start /b ping.exe -t 127.0.0.1\r")
            .unwrap();
        let descendant_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while job.active_processes().unwrap_or_default() < 2
            && std::time::Instant::now() < descendant_deadline
        {
            thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(job.active_processes().unwrap() >= 2);

        server.kill().unwrap();
        server.wait().unwrap();
        let cleanup_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while job.active_processes().unwrap_or_default() > 0
            && std::time::Instant::now() < cleanup_deadline
        {
            thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(job.active_processes().unwrap(), 0);
        drop(writer);
        host.wait().unwrap();
        let report = job.cleanup();
        assert!(!report.degraded, "{report:?}");
        assert_eq!(report.residual_count, 0);
    }

    // This helper inspects native shell output after ConPTY starts each Windows shell.
    #[cfg(windows)]
    fn wait_for_output(session: &Session, marker: &str) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            let found = lock(&session.history)
                .chunks
                .iter()
                .any(|chunk| String::from_utf8_lossy(&chunk.data).contains(marker));
            if found {
                return;
            }
            thread::sleep(std::time::Duration::from_millis(20));
        }
        panic!(
            "shell {} did not emit {marker}",
            session.shell_dialect.as_str()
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
