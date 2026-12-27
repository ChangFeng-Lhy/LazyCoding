#[cfg(windows)]
#[allow(dead_code)]
#[path = "../platform/mod.rs"]
mod platform;

#[cfg(windows)]
#[allow(dead_code)]
#[path = "../platform/windows/pty_host.rs"]
mod pty_host;

#[cfg(windows)]
fn main() {
    match pty_host::run() {
        Ok(exit_code) => std::process::exit(exit_code as i32),
        Err(error) => {
            eprintln!("myserver-pty-host: {error:#}");
            std::process::exit(1);
        }
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("myserver-pty-host is only available on Windows");
    std::process::exit(1);
}
