use std::path::Path;
#[cfg(windows)]
use std::sync::Arc;

use anyhow::{Context, Result};
#[cfg(not(windows))]
use portable_pty::CommandBuilder;
#[cfg(any(unix, windows))]
use portable_pty::SlavePty;
use portable_pty::{Child, ChildKiller};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProcessCleanup {
    pub degraded: bool,
    pub residual_count: u32,
    pub detail: Option<String>,
}

pub struct SpawnedProcess {
    pub child: Box<dyn Child + Send + Sync>,
    pub killer: Box<dyn ChildKiller + Send + Sync>,
    pub tree: ProcessTree,
}

#[derive(Clone, Default)]
pub struct ProcessTree {
    #[cfg(windows)]
    windows: Option<Arc<WindowsProcessTree>>,
}

#[cfg(windows)]
struct WindowsProcessTree {
    job: Option<crate::platform::windows::process::ProcessJob>,
    fallback_pid: Option<u32>,
}

pub fn spawn(
    pty: &dyn SlavePty,
    session_id: u64,
    program: &str,
    cwd: &Path,
) -> Result<SpawnedProcess> {
    #[cfg(windows)]
    {
        spawn_windows(pty, session_id, program, cwd)
    }

    #[cfg(not(windows))]
    {
        let _ = session_id;
        let mut command = CommandBuilder::new(program);
        command.cwd(cwd);
        command.env("TERM", "xterm-256color");
        let child = pty.spawn_command(command).context("启动本机 shell 失败")?;
        let killer = child.clone_killer();
        Ok(SpawnedProcess {
            child,
            killer,
            tree: ProcessTree::default(),
        })
    }
}

impl ProcessTree {
    pub fn cleanup(&self) -> Option<ProcessCleanup> {
        #[cfg(windows)]
        {
            use crate::platform::windows::process::terminate_unmanaged_process_tree;

            let tree = self.windows.as_ref()?;
            let report = if let Some(job) = tree.job.as_ref() {
                job.cleanup()
            } else {
                terminate_unmanaged_process_tree(tree.fallback_pid?)
            };
            Some(report)
        }

        #[cfg(not(windows))]
        {
            Some(ProcessCleanup::default())
        }
    }

    #[cfg(all(windows, test))]
    pub fn active_processes(&self) -> Result<u32> {
        self.windows
            .as_ref()
            .and_then(|tree| tree.job.as_ref())
            .context("native session has no Job Object")?
            .active_processes()
    }

    #[cfg(all(windows, test))]
    pub fn host_process_id(&self) -> Option<u32> {
        self.windows
            .as_ref()
            .and_then(|tree| tree.job.as_ref())
            .and_then(|job| job.host_process_id())
    }
}

#[cfg(windows)]
fn spawn_windows(
    pty: &dyn SlavePty,
    session_id: u64,
    program: &str,
    cwd: &Path,
) -> Result<SpawnedProcess> {
    use portable_pty::CommandBuilder;

    use crate::platform::windows::process::ProcessJob;

    let mut pending_job = ProcessJob::create(session_id).ok();
    let mut command = if pending_job.is_some() {
        CommandBuilder::new(pty_host_program()?)
    } else {
        CommandBuilder::new(program)
    };
    command.cwd(cwd);
    command.env("TERM", "xterm-256color");

    if let Some(job) = pending_job.as_ref() {
        command.env("MYSERVER_PTY_HOST_JOB", job.job_name());
        command.env("MYSERVER_PTY_HOST_PIPE", job.pipe_name());
        command.env("MYSERVER_PTY_HOST_TOKEN", job.token());
        command.env(
            "MYSERVER_PTY_HOST_SERVER_PID",
            std::process::id().to_string(),
        );
        command.env("MYSERVER_PTY_HOST_SHELL", program);
        command.env(
            "MYSERVER_PTY_HOST_DIALECT",
            super::shell_dialect(program).as_str(),
        );
        command.env("MYSERVER_PTY_HOST_CWD", cwd);
    }

    let mut child = pty.spawn_command(command).context("启动本机 shell 失败")?;
    let mut killer = child.clone_killer();
    let fallback_pid = if pending_job.is_none() {
        child.process_id()
    } else {
        None
    };

    let tree = if let Some(mut job) = pending_job.take() {
        job.host_pid(child.process_id());
        if let Err(error) = job.complete_handshake() {
            let host_status = child.try_wait().ok().flatten();
            let report = job.cleanup();
            let _ = killer.kill();
            anyhow::bail!(
                "myserver-pty-host ready/resume 握手失败：{error:#}; hostStatus={host_status:?}; treeCleanup={} residual={}",
                if report.degraded {
                    "degraded"
                } else {
                    "complete"
                },
                report.residual_count
            );
        }
        ProcessTree {
            windows: Some(Arc::new(WindowsProcessTree {
                job: Some(job),
                fallback_pid: None,
            })),
        }
    } else {
        ProcessTree {
            windows: Some(Arc::new(WindowsProcessTree {
                job: None,
                fallback_pid,
            })),
        }
    };

    Ok(SpawnedProcess {
        child,
        killer,
        tree,
    })
}

#[cfg(windows)]
pub(crate) fn pty_host_program() -> Result<std::path::PathBuf> {
    let current = std::env::current_exe().context("无法定位 myserver 当前可执行文件")?;
    let file_name = "myserver-pty-host.exe";
    current
        .ancestors()
        .map(|directory| directory.join(file_name))
        .find(|candidate| candidate.is_file())
        .with_context(|| format!("未找到 {file_name}，请同时构建 myserver-pty-host.exe"))
}
