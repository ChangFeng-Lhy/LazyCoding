use std::{
    collections::{HashMap, VecDeque},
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
    input: Mutex<Box<dyn Write + Send>>,
    master: Mutex<Box<dyn MasterPty>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    history: Arc<Mutex<OutputRing>>,
    events: broadcast::Sender<SessionEvent>,
    alive: Arc<AtomicBool>,
    viewport: Mutex<ViewportSet>,
}

impl Session {
    fn spawn(id: u64, spec: &ShellSpec) -> Result<Self> {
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
