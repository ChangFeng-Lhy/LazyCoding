use std::{
    ffi::{OsStr, OsString},
    os::windows::ffi::OsStrExt,
    path::PathBuf,
    process::{Command, Stdio},
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

use crate::platform::job_state::JobLifecycle;
use anyhow::{Context, Result, anyhow, bail};
use windows_sys::Win32::{
    Foundation::{
        ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, GetLastError, HANDLE,
        INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Security::SECURITY_ATTRIBUTES,
    Storage::FileSystem::{FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile},
    System::{
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
        JobObjects::{
            CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
            QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
        },
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_WAIT,
        },
        Threading::{CreateEventW, WaitForSingleObject},
    },
};

const JOB_WAIT: Duration = Duration::from_secs(2);
const HANDSHAKE_WAIT: u32 = 10_000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TreeCleanup {
    pub degraded: bool,
    pub residual_count: u32,
    pub detail: Option<String>,
}

pub struct ProcessJob {
    handle: HANDLE,
    name: OsString,
    pipe_name: OsString,
    token: String,
    pipe: HANDLE,
    host_pid: Option<u32>,
    assigned: bool,
    degraded: bool,
    cleanup_result: Mutex<Option<TreeCleanup>>,
    lifecycle: Mutex<JobLifecycle>,
}

// The Win32 handle is used only by synchronized cleanup code and is valid for the
// lifetime of this object. Job Object operations are process-handle safe.
unsafe impl Send for ProcessJob {}
unsafe impl Sync for ProcessJob {}

impl ProcessJob {
    pub fn create(session_id: u64) -> Result<Self> {
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).context("无法生成 Windows Job 标识")?;
        let suffix = random
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let name = OsString::from(format!("Local\\myserver-pty-{session_id}-{suffix}"));
        let pipe_name = OsString::from(format!(r"\\.\pipe\myserver-pty-{session_id}-{suffix}"));
        let token = suffix.clone();
        let wide_name = nul_terminated(&name);
        let handle = unsafe { CreateJobObjectW(std::ptr::null(), wide_name.as_ptr()) };
        if handle.is_null() {
            return Err(std::io::Error::last_os_error()).context("无法创建 Windows Job Object");
        }

        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let configured = unsafe {
            SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if configured == 0 {
            unsafe { windows_sys::Win32::Foundation::CloseHandle(handle) };
            return Err(std::io::Error::last_os_error())
                .context("无法设置 Windows Job Object 的 KILL_ON_JOB_CLOSE");
        }

        let wide_pipe = nul_terminated(&pipe_name);
        let pipe = unsafe {
            CreateNamedPipeW(
                wide_pipe.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                1,
                4096,
                4096,
                0,
                std::ptr::null::<SECURITY_ATTRIBUTES>(),
            )
        };
        if pipe == INVALID_HANDLE_VALUE {
            unsafe { windows_sys::Win32::Foundation::CloseHandle(handle) };
            return Err(std::io::Error::last_os_error()).context("无法创建 PTY host 控制管道");
        }

        Ok(Self {
            handle,
            name,
            pipe_name,
            token,
            pipe,
            host_pid: None,
            assigned: false,
            degraded: false,
            cleanup_result: Mutex::new(None),
            lifecycle: Mutex::new(JobLifecycle::default()),
        })
    }

    pub fn job_name(&self) -> &OsStr {
        &self.name
    }

    pub fn pipe_name(&self) -> &OsStr {
        &self.pipe_name
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn host_pid(&mut self, pid: Option<u32>) {
        self.host_pid = pid;
    }

    #[cfg(test)]
    pub fn host_process_id(&self) -> Option<u32> {
        self.host_pid
    }

    pub fn complete_handshake(&mut self) -> Result<()> {
        self.connect()?;
        let line = read_line_overlapped(self.pipe, HANDSHAKE_WAIT)?;
        let mut fields = line.splitn(4, '|');
        let message = fields.next().unwrap_or_default();
        let token = fields.next().unwrap_or_default();
        if token != self.token {
            bail!("PTY host 控制令牌不匹配");
        }
        if message == "error" {
            bail!(
                "PTY host 无法创建 shell：{}",
                fields.next().unwrap_or("unknown error")
            );
        }
        if message != "ready" {
            bail!("PTY host 返回了未知握手消息");
        }
        let shell_pid = fields
            .next()
            .and_then(|value| value.parse::<u32>().ok())
            .context("PTY host 未返回有效 shell PID")?;
        if shell_pid == 0 {
            bail!("PTY host 返回无效 shell PID");
        }
        let attached = fields.next() == Some("1");
        self.assigned = attached;
        let mut lifecycle = self
            .lifecycle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        lifecycle.host_ready(attached).map_err(anyhow::Error::msg)?;
        if attached && self.active_processes()? == 0 {
            bail!("PTY host 报告 shell 已加入 Job，但 Job accounting 为空");
        }
        if attached {
            lifecycle
                .verify_accounting(self.active_processes()?)
                .map_err(anyhow::Error::msg)?;
        }
        if !attached {
            self.degraded = true;
        }
        write_line_overlapped(
            self.pipe,
            &format!("resume|{}\n", self.token),
            HANDSHAKE_WAIT,
        )?;
        lifecycle.resume_sent().map_err(anyhow::Error::msg)?;
        Ok(())
    }

    pub fn active_processes(&self) -> Result<u32> {
        let mut accounting = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        let result = unsafe {
            QueryInformationJobObject(
                self.handle,
                JobObjectBasicAccountingInformation,
                (&mut accounting as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                std::ptr::null_mut(),
            )
        };
        if result == 0 {
            return Err(std::io::Error::last_os_error()).context("无法读取 Job Object accounting");
        }
        Ok(accounting.ActiveProcesses)
    }

    pub fn cleanup(&self) -> TreeCleanup {
        let mut cleanup_result = self
            .cleanup_result
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(report) = cleanup_result.as_ref() {
            return report.clone();
        }
        self.lifecycle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .begin_cleanup();

        let mut detail = None;
        let mut residual = match self.active_processes() {
            Ok(residual) => residual,
            Err(error) => {
                detail = Some(error.to_string());
                1
            }
        };
        if self.assigned && residual > 0 && unsafe { TerminateJobObject(self.handle, 1) } == 0 {
            detail = Some(format!(
                "TerminateJobObject 失败：{}",
                std::io::Error::last_os_error()
            ));
        }
        let deadline = Instant::now() + JOB_WAIT;
        while residual > 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
            residual = self.active_processes().unwrap_or(residual);
        }

        let mut degraded = self.degraded || residual > 0 || detail.is_some();
        if degraded {
            if let Some(pid) = self.host_pid {
                if let Err(error) = terminate_process_tree(pid) {
                    detail = Some(match detail {
                        Some(previous) => format!("{previous}; taskkill 失败：{error}"),
                        None => format!("taskkill 失败：{error}"),
                    });
                }
            } else if detail.is_none() {
                detail = Some("无法取得 PTY host PID，无法执行 taskkill 降级".into());
            }
            residual = self.active_processes().unwrap_or(residual);
        }

        if residual > 0 {
            degraded = true;
            detail = Some(match detail {
                Some(previous) => format!("{previous}; Job 中仍有 {residual} 个进程"),
                None => format!("Job 中仍有 {residual} 个进程"),
            });
        }
        let _ = self
            .lifecycle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .finish_cleanup(residual);
        let report = TreeCleanup {
            degraded,
            residual_count: residual,
            detail,
        };
        *cleanup_result = Some(report.clone());
        report
    }

    fn connect(&self) -> Result<()> {
        let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        if event.is_null() {
            return Err(std::io::Error::last_os_error()).context("无法创建 PTY host 握手事件");
        }
        let mut overlapped = OVERLAPPED {
            hEvent: event,
            ..OVERLAPPED::default()
        };
        let connected = unsafe { ConnectNamedPipe(self.pipe, &mut overlapped) };
        if connected != 0 {
            unsafe { windows_sys::Win32::Foundation::CloseHandle(event) };
            return Ok(());
        }
        let error = unsafe { GetLastError() };
        if error == ERROR_PIPE_CONNECTED {
            unsafe { windows_sys::Win32::Foundation::CloseHandle(event) };
            return Ok(());
        }
        if error != ERROR_IO_PENDING {
            unsafe { windows_sys::Win32::Foundation::CloseHandle(event) };
            return Err(std::io::Error::from_raw_os_error(error as i32))
                .context("无法接受 PTY host 控制连接");
        }
        let result = unsafe { WaitForSingleObject(event, HANDSHAKE_WAIT) };
        if result != WAIT_OBJECT_0 {
            unsafe {
                CancelIoEx(self.pipe, &overlapped);
                windows_sys::Win32::Foundation::CloseHandle(event);
            }
            bail!("PTY host 控制连接超时（等待结果 {result}）");
        }
        let mut transferred = 0;
        let completed = unsafe { GetOverlappedResult(self.pipe, &overlapped, &mut transferred, 0) };
        unsafe { windows_sys::Win32::Foundation::CloseHandle(event) };
        if completed == 0 {
            return Err(std::io::Error::last_os_error()).context("PTY host 控制连接失败");
        }
        Ok(())
    }
}

impl Drop for ProcessJob {
    fn drop(&mut self) {
        self.cleanup();
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.pipe);
            windows_sys::Win32::Foundation::CloseHandle(self.handle);
        }
    }
}

pub(crate) fn terminate_process_tree(pid: u32) -> Result<()> {
    let system_root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let mut child = Command::new(system_root.join("System32").join("taskkill.exe"))
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("无法启动 taskkill.exe")?;
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if let Some(status) = child.try_wait()? {
            if status.success() {
                return Ok(());
            }
            let output = child.wait_with_output()?;
            let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
            bail!(
                "taskkill 退出状态 {}：{detail}",
                status.code().unwrap_or(-1)
            );
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("taskkill 超过 2 秒时限");
        }
        thread::sleep(Duration::from_millis(20));
    }
}

pub fn terminate_unmanaged_process_tree(pid: u32) -> TreeCleanup {
    let detail = terminate_process_tree(pid)
        .err()
        .map(|error| error.to_string());
    TreeCleanup {
        degraded: true,
        residual_count: u32::from(detail.is_some()),
        detail: Some(match detail {
            Some(error) => format!("Job API 不可用，taskkill 失败：{error}"),
            None => "Job API 不可用，已通过 taskkill 收口，进程树 accounting 不可用".into(),
        }),
    }
}

fn nul_terminated(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(std::iter::once(0)).collect()
}

fn start_overlapped(pipe: HANDLE) -> Result<(OVERLAPPED, HANDLE)> {
    let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
    if event.is_null() {
        return Err(std::io::Error::last_os_error()).context("无法创建 PTY 控制事件");
    }
    let overlapped = OVERLAPPED {
        hEvent: event,
        ..OVERLAPPED::default()
    };
    let _ = pipe;
    Ok((overlapped, event))
}

fn finish_overlapped(
    pipe: HANDLE,
    overlapped: &OVERLAPPED,
    event: HANDLE,
    timeout: u32,
) -> Result<u32> {
    let result = unsafe { WaitForSingleObject(event, timeout) };
    if result != WAIT_OBJECT_0 {
        unsafe {
            CancelIoEx(pipe, overlapped);
            windows_sys::Win32::Foundation::CloseHandle(event);
        }
        if result == WAIT_TIMEOUT {
            bail!("PTY host 握手超时");
        }
        bail!("PTY host 握手等待失败（结果 {result}）");
    }
    let mut transferred = 0;
    let completed = unsafe { GetOverlappedResult(pipe, overlapped, &mut transferred, 0) };
    unsafe { windows_sys::Win32::Foundation::CloseHandle(event) };
    if completed == 0 {
        return Err(std::io::Error::last_os_error()).context("PTY host 控制传输失败");
    }
    Ok(transferred)
}

fn read_line_overlapped(pipe: HANDLE, timeout: u32) -> Result<String> {
    let mut line = Vec::new();
    loop {
        let (mut overlapped, event) = start_overlapped(pipe)?;
        let mut byte = 0u8;
        let mut transferred = 0;
        let read = unsafe { ReadFile(pipe, &mut byte, 1, &mut transferred, &mut overlapped) };
        let count = if read != 0 {
            unsafe { windows_sys::Win32::Foundation::CloseHandle(event) };
            transferred
        } else {
            let error = unsafe { GetLastError() };
            if error != ERROR_IO_PENDING {
                unsafe { windows_sys::Win32::Foundation::CloseHandle(event) };
                if error == ERROR_BROKEN_PIPE {
                    bail!("PTY host 在握手完成前断开控制管道");
                }
                return Err(std::io::Error::from_raw_os_error(error as i32))
                    .context("读取 PTY host 握手失败");
            }
            finish_overlapped(pipe, &overlapped, event, timeout)?
        };
        if count == 0 {
            bail!("PTY host 在握手完成前关闭控制管道");
        }
        if byte == b'\n' {
            break;
        }
        line.push(byte);
        if line.len() > 1024 {
            bail!("PTY host 握手消息超过长度上限");
        }
    }
    String::from_utf8(line).context("PTY host 握手不是有效 UTF-8")
}

fn write_line_overlapped(pipe: HANDLE, line: &str, timeout: u32) -> Result<()> {
    let (mut overlapped, event) = start_overlapped(pipe)?;
    let mut transferred = 0;
    let written = unsafe {
        WriteFile(
            pipe,
            line.as_ptr(),
            line.len() as u32,
            &mut transferred,
            &mut overlapped,
        )
    };
    let count = if written != 0 {
        unsafe { windows_sys::Win32::Foundation::CloseHandle(event) };
        transferred
    } else {
        let error = unsafe { GetLastError() };
        if error != ERROR_IO_PENDING {
            unsafe { windows_sys::Win32::Foundation::CloseHandle(event) };
            return Err(std::io::Error::from_raw_os_error(error as i32))
                .context("发送 PTY host resume 失败");
        }
        finish_overlapped(pipe, &overlapped, event, timeout)?
    };
    if count as usize != line.len() {
        return Err(anyhow!("PTY host resume 消息未完整发送"));
    }
    Ok(())
}
