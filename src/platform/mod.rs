#[cfg(any(windows, test))]
pub mod job_state;
#[cfg(any(windows, test))]
pub mod picker;
pub(crate) mod session_process;
pub mod shell;
pub mod windows_path;

#[cfg(windows)]
pub mod windows;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellDialect {
    #[cfg_attr(not(windows), allow(dead_code))]
    Cmd,
    #[cfg_attr(not(windows), allow(dead_code))]
    WindowsPowerShell,
    #[cfg_attr(not(windows), allow(dead_code))]
    PowerShell7,
    #[cfg_attr(not(windows), allow(dead_code))]
    GitBash,
    #[cfg(not(windows))]
    Posix,
}

impl ShellDialect {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cmd => "cmd",
            Self::WindowsPowerShell => "windows-powershell",
            Self::PowerShell7 => "powershell-7",
            Self::GitBash => "git-bash",
            #[cfg(not(windows))]
            Self::Posix => "posix",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellChoice {
    pub id: String,
    pub dialect: ShellDialect,
    pub program: std::path::PathBuf,
    pub display: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellResolution {
    pub selected: Option<ShellChoice>,
    pub selection_available: bool,
    pub shells: Vec<ShellChoice>,
}

#[cfg(any(windows, test))]
pub const DEFAULT_SHELL_ORDER: &[&str] = &["pwsh.exe", "powershell.exe", "%COMSPEC%", "cmd.exe"];

pub fn shell_dialect(program: &str) -> ShellDialect {
    #[cfg(windows)]
    {
        let name = std::path::Path::new(program)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        if name.eq_ignore_ascii_case("pwsh.exe") {
            ShellDialect::PowerShell7
        } else if name.eq_ignore_ascii_case("powershell.exe") {
            ShellDialect::WindowsPowerShell
        } else if name.eq_ignore_ascii_case("bash.exe") {
            ShellDialect::GitBash
        } else {
            ShellDialect::Cmd
        }
    }
    #[cfg(not(windows))]
    {
        let _ = program;
        ShellDialect::Posix
    }
}
