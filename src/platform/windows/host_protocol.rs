use std::{ffi::OsStr, os::windows::ffi::OsStrExt};

use anyhow::{Context, Result, bail};
use windows_sys::Win32::{
    Foundation::{GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{CreateFileW, OPEN_EXISTING, ReadFile, WriteFile},
    System::{
        JobObjects::{AssignProcessToJobObject, OpenJobObjectW},
        Threading::{GetExitCodeProcess, ResumeThread, WaitForSingleObject},
    },
};

const JOB_ACCESS: u32 = 0x0001 | 0x0002 | 0x0004 | 0x0008 | 0x0010;

fn nul_terminated(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(std::iter::once(0)).collect()
}

pub fn connect(pipe_name: &OsStr) -> Result<HANDLE> {
    let wide = nul_terminated(pipe_name);
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            0,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error()).context("无法连接 myserver PTY host 管道");
    }
    Ok(handle)
}

pub fn read_line(pipe: HANDLE) -> Result<String> {
    let mut line = Vec::new();
    loop {
        let mut byte = 0u8;
        let mut transferred = 0;
        let result =
            unsafe { ReadFile(pipe, &mut byte, 1, &mut transferred, std::ptr::null_mut()) };
        if result == 0 || transferred == 0 {
            return Err(std::io::Error::last_os_error())
                .context("读取 server PTY host 控制消息失败");
        }
        if byte == b'\n' {
            break;
        }
        line.push(byte);
        if line.len() > 1024 {
            bail!("server PTY host 控制消息超过长度上限");
        }
    }
    String::from_utf8(line).context("server PTY host 控制消息不是有效 UTF-8")
}

pub fn write_line(pipe: HANDLE, line: &str) -> Result<()> {
    let mut transferred = 0;
    let result = unsafe {
        WriteFile(
            pipe,
            line.as_ptr(),
            line.len() as u32,
            &mut transferred,
            std::ptr::null_mut(),
        )
    };
    if result == 0 || transferred as usize != line.len() {
        return Err(std::io::Error::last_os_error()).context("向 server 发送 PTY host 握手失败");
    }
    Ok(())
}

pub fn open_job(name: &OsStr) -> Option<HANDLE> {
    let wide = nul_terminated(name);
    let handle = unsafe { OpenJobObjectW(JOB_ACCESS, 0, wide.as_ptr()) };
    (!handle.is_null()).then_some(handle)
}

pub fn assign_process(job: HANDLE, process: HANDLE) -> bool {
    unsafe { AssignProcessToJobObject(job, process) != 0 }
}

pub fn resume_shell(thread: HANDLE) -> Result<()> {
    if unsafe { ResumeThread(thread) } == u32::MAX {
        return Err(std::io::Error::last_os_error()).context("无法恢复 shell 主线程");
    }
    Ok(())
}

pub fn wait_shell(process: HANDLE) -> Result<u32> {
    unsafe { WaitForSingleObject(process, u32::MAX) };
    let mut exit_code = 0;
    if unsafe { GetExitCodeProcess(process, &mut exit_code) } == 0 {
        return Err(std::io::Error::last_os_error()).context("无法读取 shell 退出状态");
    }
    Ok(exit_code)
}

pub fn close_handle(handle: HANDLE) {
    if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
        unsafe { windows_sys::Win32::Foundation::CloseHandle(handle) };
    }
}
