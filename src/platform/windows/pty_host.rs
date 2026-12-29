use std::{
    ffi::{OsStr, OsString},
    os::windows::ffi::OsStrExt,
    path::PathBuf,
};

use anyhow::{Context, Result, bail};
use windows_sys::Win32::{
    Foundation::HANDLE,
    System::{
        Console::{
            CTRL_C_EVENT, GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
            SetConsoleCtrlHandler,
        },
        Threading::{
            CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, OpenProcess,
            PROCESS_INFORMATION, PROCESS_SYNCHRONIZE, STARTF_USESTDHANDLES, STARTUPINFOW,
            WaitForMultipleObjects,
        },
    },
};

#[path = "host_protocol.rs"]
mod host_protocol;

use crate::platform::windows::process::terminate_process_tree;
use host_protocol::{
    assign_process, close_handle, connect, open_job, read_line, resume_shell, wait_shell,
    write_line,
};

unsafe extern "system" fn host_control_handler(event: u32) -> windows_sys::core::BOOL {
    if event == CTRL_C_EVENT { 1 } else { 0 }
}

pub fn run() -> Result<u32> {
    let pipe_name = std::env::var_os("MYSERVER_PTY_HOST_PIPE").context("缺少 PTY host 控制管道")?;
    let token = std::env::var("MYSERVER_PTY_HOST_TOKEN").context("缺少 PTY host 控制令牌")?;
    let server_pid = std::env::var("MYSERVER_PTY_HOST_SERVER_PID")
        .context("缺少 myserver 进程 ID")?
        .parse::<u32>()
        .context("myserver 进程 ID 无效")?;
    let shell = std::env::var_os("MYSERVER_PTY_HOST_SHELL")
        .map(PathBuf::from)
        .context("缺少 shell 可执行路径")?;
    let dialect = std::env::var("MYSERVER_PTY_HOST_DIALECT").context("缺少 shell 类型")?;
    let cwd = std::env::var_os("MYSERVER_PTY_HOST_CWD")
        .map(PathBuf::from)
        .context("缺少 shell 工作目录")?;

    let pipe = connect(&pipe_name)?;
    let server_process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, server_pid) };
    if server_process.is_null() {
        close_handle(pipe);
        return Err(std::io::Error::last_os_error()).context("无法监视 myserver 进程退出");
    }
    let job_name = std::env::var_os("MYSERVER_PTY_HOST_JOB");
    let job = job_name.as_deref().and_then(open_job);

    let (process, thread, pid) = match configure_console()
        .and_then(|()| create_suspended_shell(shell.as_os_str(), &dialect, cwd.as_os_str()))
    {
        Ok(process) => process,
        Err(error) => {
            let safe_detail = error.to_string().replace(['|', '\r', '\n'], " ");
            let _ = write_line(pipe, &format!("error|{token}|{safe_detail}\n"));
            close_handle(pipe);
            if let Some(job) = job {
                close_handle(job);
            }
            close_handle(server_process);
            return Err(error);
        }
    };

    let assigned = job.is_some_and(|job| assign_process(job, process));
    if !assigned && let Some(job) = job {
        close_handle(job);
    }
    if let Err(error) = write_line(
        pipe,
        &format!("ready|{token}|{pid}|{}\n", u8::from(assigned)),
    ) {
        terminate_suspended_shell(process, thread);
        close_handle(pipe);
        if assigned && let Some(job) = job {
            close_handle(job);
        }
        close_handle(server_process);
        return Err(error);
    }

    let resume = read_line(pipe);
    if !resume.is_ok_and(|value| value == format!("resume|{token}")) {
        terminate_suspended_shell(process, thread);
        close_handle(pipe);
        if assigned && let Some(job) = job {
            close_handle(job);
        }
        close_handle(server_process);
        bail!("server 未确认 PTY host shell resume");
    }

    if let Err(error) = resume_shell(thread) {
        terminate_suspended_shell(process, thread);
        close_handle(pipe);
        if assigned && let Some(job) = job {
            close_handle(job);
        }
        close_handle(server_process);
        return Err(error);
    }
    close_handle(thread);
    if assigned && let Some(job) = job {
        close_handle(job);
    }

    let server_exited = match wait_for_shell_or_server(process, server_process) {
        Ok(server_exited) => server_exited,
        Err(error) => {
            if let Err(cleanup_error) = terminate_shell_tree(process, pid) {
                eprintln!("等待句柄失败后的 shell 清理失败：{cleanup_error:#}");
            }
            close_handle(server_process);
            close_handle(process);
            close_handle(pipe);
            return Err(error);
        }
    };
    close_handle(server_process);
    if server_exited && let Some(error) = terminate_shell_tree(process, pid)? {
        eprintln!("myserver 已退出，PTY shell 树清理降级：{error:#}");
    }
    let exit_code = wait_shell(process)?;
    close_handle(process);
    close_handle(pipe);
    Ok(exit_code)
}

fn configure_console() -> Result<()> {
    // Children inherit the ignore flag. Reset it before shell creation so
    // ConPTY can deliver Ctrl+C; only the host gets this custom handler.
    if unsafe { SetConsoleCtrlHandler(None, 0) } == 0 {
        return Err(std::io::Error::last_os_error()).context("无法恢复 PTY shell 的 Ctrl+C 处理");
    }
    if unsafe { SetConsoleCtrlHandler(Some(host_control_handler), 1) } == 0 {
        return Err(std::io::Error::last_os_error())
            .context("无法注册 PTY host 的 Ctrl+C 控制处理器");
    }
    Ok(())
}

fn wait_for_shell_or_server(shell: HANDLE, server: HANDLE) -> Result<bool> {
    let handles = [shell, server];
    let result = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, u32::MAX) };
    if result == windows_sys::Win32::Foundation::WAIT_OBJECT_0 {
        Ok(unsafe {
            windows_sys::Win32::System::Threading::WaitForSingleObject(server, 0)
                == windows_sys::Win32::Foundation::WAIT_OBJECT_0
        })
    } else if result == windows_sys::Win32::Foundation::WAIT_OBJECT_0 + 1 {
        Ok(true)
    } else {
        Err(std::io::Error::last_os_error()).context("等待 shell 或 myserver 退出失败")
    }
}

fn terminate_shell_tree(process: HANDLE, pid: u32) -> Result<Option<anyhow::Error>> {
    let taskkill_error = terminate_process_tree(pid).err();
    let already_exited = unsafe {
        windows_sys::Win32::System::Threading::WaitForSingleObject(process, 0)
            == windows_sys::Win32::Foundation::WAIT_OBJECT_0
    };
    if !already_exited {
        let terminated =
            unsafe { windows_sys::Win32::System::Threading::TerminateProcess(process, 1) };
        if terminated == 0 {
            return Err(std::io::Error::last_os_error())
                .context("无法结束 myserver 退出后的 PTY shell");
        }
        let wait_result = unsafe {
            windows_sys::Win32::System::Threading::WaitForSingleObject(process, u32::MAX)
        };
        if wait_result != windows_sys::Win32::Foundation::WAIT_OBJECT_0 {
            return Err(std::io::Error::last_os_error()).context("无法等待 PTY shell 退出");
        }
    }
    Ok(taskkill_error)
}

fn create_suspended_shell(
    shell: &OsStr,
    dialect: &str,
    cwd: &OsStr,
) -> Result<(HANDLE, HANDLE, u32)> {
    let application = nul_terminated(shell);
    let current_directory = nul_terminated(cwd);
    let command_line = shell_command_line(shell, dialect);
    let mut command_line = nul_terminated(&command_line);
    let startup = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        dwFlags: STARTF_USESTDHANDLES,
        hStdInput: unsafe { GetStdHandle(STD_INPUT_HANDLE) },
        hStdOutput: unsafe { GetStdHandle(STD_OUTPUT_HANDLE) },
        hStdError: unsafe { GetStdHandle(STD_ERROR_HANDLE) },
        ..STARTUPINFOW::default()
    };
    let mut process = PROCESS_INFORMATION::default();
    let created = unsafe {
        CreateProcessW(
            application.as_ptr(),
            command_line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
            CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT,
            std::ptr::null(),
            current_directory.as_ptr(),
            &startup,
            &mut process,
        )
    };
    if created == 0 {
        return Err(std::io::Error::last_os_error())
            .context("CreateProcessW 未能创建 suspended shell");
    }
    Ok((process.hProcess, process.hThread, process.dwProcessId))
}

fn shell_command_line(shell: &OsStr, dialect: &str) -> OsString {
    let mut line = quote_windows_argument(&shell.to_string_lossy());
    match dialect {
        "powershell-7" | "windows-powershell" => line.push_str(" -NoLogo -NoExit"),
        "git-bash" => line.push_str(" --login -i"),
        _ => {}
    }
    OsString::from(line)
}

fn quote_windows_argument(value: &str) -> String {
    let mut quoted = String::from("\"");
    let mut slashes = 0;
    for character in value.chars() {
        if character == '\\' {
            slashes += 1;
            continue;
        }
        if character == '"' {
            quoted.push_str(&"\\".repeat(slashes * 2 + 1));
            quoted.push('"');
            slashes = 0;
            continue;
        }
        quoted.push_str(&"\\".repeat(slashes));
        quoted.push(character);
        slashes = 0;
    }
    quoted.push_str(&"\\".repeat(slashes * 2));
    quoted.push('"');
    quoted
}

fn terminate_suspended_shell(process: HANDLE, thread: HANDLE) {
    unsafe {
        windows_sys::Win32::System::Threading::TerminateProcess(process, 1);
        windows_sys::Win32::Foundation::CloseHandle(thread);
        windows_sys::Win32::Foundation::CloseHandle(process);
    }
}

fn nul_terminated(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_command_line_quotes_unicode_and_spaces() {
        assert_eq!(
            shell_command_line(OsStr::new(r"C:\Program Files\pwsh.exe"), "powershell-7"),
            r#""C:\Program Files\pwsh.exe" -NoLogo -NoExit"#
        );
        assert_eq!(
            quote_windows_argument(r#"C:\repo\a"b\"#),
            r#""C:\repo\a\"b\\""#
        );
    }
}
