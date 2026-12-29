use std::path::{Path, PathBuf};

#[cfg(any(windows, test))]
use std::ffi::{OsStr, OsString};

use super::{ShellChoice, ShellDialect, ShellResolution};

#[cfg(any(windows, test))]
use super::DEFAULT_SHELL_ORDER;

#[cfg(any(windows, test))]
fn environment_value<'a>(environment: &'a [(OsString, OsString)], key: &str) -> Option<&'a OsStr> {
    environment
        .iter()
        .find(|(name, _)| name.to_string_lossy().eq_ignore_ascii_case(key))
        .map(|(_, value)| value.as_os_str())
}

#[cfg(any(windows, test))]
fn executable_candidates(program: &OsStr, path: &[PathBuf], path_ext: &[OsString]) -> Vec<PathBuf> {
    let program_path = Path::new(program);
    if program_path.components().count() > 1 || program_path.is_absolute() {
        return vec![program_path.to_path_buf()];
    }

    let mut names = vec![program.to_os_string()];
    if Path::new(program).extension().is_none() {
        names.extend(path_ext.iter().map(|extension| {
            let mut name = program.to_os_string();
            name.push(extension);
            name
        }));
    }

    path.iter()
        .flat_map(|directory| names.iter().map(move |name| directory.join(name)))
        .collect()
}

#[cfg(any(windows, test))]
fn find_executable(program: &OsStr, path: &[PathBuf], path_ext: &[OsString]) -> Option<PathBuf> {
    executable_candidates(program, path, path_ext)
        .into_iter()
        .find(|candidate| candidate.is_file())
}

fn stable_id(dialect: ShellDialect, program: &Path) -> String {
    let path = program.to_string_lossy().replace('/', "\\").to_lowercase();
    format!("{}:{path}", dialect.as_str())
}

fn choice(dialect: ShellDialect, program: PathBuf, display: &str) -> ShellChoice {
    ShellChoice {
        id: stable_id(dialect, &program),
        dialect,
        program,
        display: display.to_string(),
    }
}

#[cfg(any(windows, test))]
fn add_unique(shells: &mut Vec<ShellChoice>, shell: ShellChoice) {
    if !shells.iter().any(|existing| existing.id == shell.id) {
        shells.push(shell);
    }
}

#[cfg(any(windows, test))]
fn installation_roots(environment: &[(OsString, OsString)], path: &[PathBuf]) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for key in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
        if let Some(value) = environment_value(environment, key) {
            roots.push(PathBuf::from(value).join("Git"));
        }
    }
    if let Some(value) = environment_value(environment, "GIT_INSTALL_ROOT") {
        roots.push(PathBuf::from(value));
    }
    if let Some(value) = environment_value(environment, "LOCALAPPDATA") {
        roots.push(PathBuf::from(value).join("Programs").join("Git"));
    }
    if let Some(value) = environment_value(environment, "SCOOP") {
        roots.push(
            PathBuf::from(value)
                .join("apps")
                .join("git")
                .join("current"),
        );
    }
    if let Some(value) = environment_value(environment, "USERPROFILE") {
        roots.push(
            PathBuf::from(value)
                .join("scoop")
                .join("apps")
                .join("git")
                .join("current"),
        );
    }
    if let Some(value) = environment_value(environment, "ChocolateyInstall") {
        roots.push(PathBuf::from(value).join("lib").join("git").join("tools"));
        roots.push(
            PathBuf::from(value)
                .join("lib")
                .join("git.install")
                .join("tools"),
        );
    }

    for candidate in path
        .iter()
        .flat_map(|directory| [directory.join("git.exe"), directory.join("git.cmd")])
    {
        if candidate.is_file()
            && let Some(root) = inferred_git_root(&candidate)
        {
            roots.push(root);
        }
    }
    roots
}

#[cfg(any(windows, test))]
fn powershell7_program(
    environment: &[(OsString, OsString)],
    path: &[PathBuf],
    path_ext: &[OsString],
) -> Option<PathBuf> {
    find_executable(OsStr::new("pwsh.exe"), path, path_ext).or_else(|| {
        let mut candidates = Vec::new();
        for key in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
            if let Some(root) = environment_value(environment, key) {
                candidates.push(
                    PathBuf::from(root)
                        .join("PowerShell")
                        .join("7")
                        .join("pwsh.exe"),
                );
            }
        }
        if let Some(root) = environment_value(environment, "LOCALAPPDATA") {
            candidates.push(
                PathBuf::from(root)
                    .join("Programs")
                    .join("PowerShell")
                    .join("7")
                    .join("pwsh.exe"),
            );
        }
        candidates.into_iter().find(|candidate| candidate.is_file())
    })
}

#[cfg(any(windows, test))]
fn inferred_git_root(candidate: &Path) -> Option<PathBuf> {
    let parent = candidate.parent()?;
    let folder = parent.file_name()?.to_string_lossy().to_ascii_lowercase();
    if folder != "cmd" && folder != "bin" {
        return None;
    }
    let root = parent.parent()?;
    if root
        .file_name()
        .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("mingw64"))
    {
        return root.parent().map(Path::to_path_buf);
    }
    Some(root.to_path_buf())
}

#[cfg(any(windows, test))]
pub fn discover_windows_shells(
    environment: &[(OsString, OsString)],
    path_entries: &[PathBuf],
    registry_git_roots: &[PathBuf],
) -> ShellResolution {
    let path_ext = environment_value(environment, "PATHEXT")
        .map(|value| {
            value
                .to_string_lossy()
                .split(';')
                .filter(|extension| !extension.is_empty())
                .map(OsString::from)
                .collect::<Vec<_>>()
        })
        .unwrap_or_else(|| vec![".COM".into(), ".EXE".into(), ".BAT".into(), ".CMD".into()]);

    let system_root = environment_value(environment, "SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let powershell = system_root
        .join("System32")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe");
    let system_cmd = system_root.join("System32").join("cmd.exe");
    let comspec = environment_value(environment, "COMSPEC").map(PathBuf::from);

    let cmd_program = comspec
        .as_deref()
        .filter(|path| path.is_file())
        .map(Path::to_path_buf)
        .or_else(|| system_cmd.is_file().then_some(system_cmd.clone()))
        .or_else(|| find_executable(OsStr::new("cmd.exe"), path_entries, &path_ext));

    let mut shells = Vec::new();
    if let Some(program) = cmd_program.clone() {
        add_unique(
            &mut shells,
            choice(ShellDialect::Cmd, program, "命令提示符"),
        );
    }
    if powershell.is_file() {
        add_unique(
            &mut shells,
            choice(
                ShellDialect::WindowsPowerShell,
                powershell.clone(),
                "Windows PowerShell",
            ),
        );
    }
    if let Some(program) = powershell7_program(environment, path_entries, &path_ext) {
        add_unique(
            &mut shells,
            choice(ShellDialect::PowerShell7, program, "PowerShell 7"),
        );
    }

    let mut roots = installation_roots(environment, path_entries);
    roots.extend(registry_git_roots.iter().cloned());
    for root in roots {
        let bash = root.join("bin").join("bash.exe");
        let git = root.join("cmd").join("git.exe");
        let git_bash = root.join("git-bash.exe");
        if bash.is_file() && git.is_file() && git_bash.is_file() {
            add_unique(&mut shells, choice(ShellDialect::GitBash, bash, "Git Bash"));
        }
    }

    let auto_program = DEFAULT_SHELL_ORDER
        .iter()
        .find_map(|candidate| match *candidate {
            "pwsh.exe" => powershell7_program(environment, path_entries, &path_ext),
            "powershell.exe" => powershell.is_file().then(|| powershell.clone()),
            "%COMSPEC%" => comspec.as_ref().filter(|path| path.is_file()).cloned(),
            "cmd.exe" if system_cmd.is_file() => Some(system_cmd.clone()),
            "cmd.exe" => find_executable(OsStr::new(candidate), path_entries, &path_ext),
            _ => None,
        });
    let auto = auto_program.map(|program| {
        let dialect = if program
            .file_name()
            .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("pwsh.exe"))
        {
            ShellDialect::PowerShell7
        } else if program.file_name().is_some_and(|name| {
            name.to_string_lossy()
                .eq_ignore_ascii_case("powershell.exe")
        }) {
            ShellDialect::WindowsPowerShell
        } else {
            ShellDialect::Cmd
        };
        let display = match dialect {
            ShellDialect::PowerShell7 => "PowerShell 7",
            ShellDialect::WindowsPowerShell => "Windows PowerShell",
            _ => "命令提示符",
        };
        choice(dialect, program, display)
    });

    ShellResolution {
        selected: auto,
        selection_available: true,
        shells,
    }
}

pub fn selected_shell(
    mut resolution: ShellResolution,
    selected_id: Option<&str>,
) -> ShellResolution {
    if let Some(selected_id) = selected_id {
        if let Some(selected) = resolution
            .shells
            .iter()
            .find(|shell| shell.id == selected_id)
            .cloned()
        {
            resolution.selected = Some(selected);
            resolution.selection_available = true;
        } else {
            resolution.selection_available = false;
        }
    }
    resolution
}

pub fn resolve_shells(selected_id: Option<&str>) -> ShellResolution {
    #[cfg(windows)]
    let resolution = discover_system_windows_shells();

    #[cfg(not(windows))]
    let resolution = {
        let program = std::env::var_os("SHELL")
            .map(PathBuf::from)
            .filter(|program| program.is_file())
            .unwrap_or_else(|| PathBuf::from("/bin/sh"));
        let shell = choice(ShellDialect::Posix, program, "系统 Shell");
        ShellResolution {
            selected: Some(shell.clone()),
            selection_available: true,
            shells: vec![shell],
        }
    };

    selected_shell(resolution, selected_id)
}

#[cfg(windows)]
pub fn discover_system_git() -> Option<PathBuf> {
    let environment = std::env::vars_os().collect::<Vec<_>>();
    let path_entries = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .unwrap_or_default();
    let path_ext = environment_value(&environment, "PATHEXT")
        .map(|value| {
            value
                .to_string_lossy()
                .split(';')
                .filter(|extension| !extension.is_empty())
                .map(OsString::from)
                .collect::<Vec<_>>()
        })
        .unwrap_or_else(|| vec![".EXE".into()]);
    find_executable(OsStr::new("git.exe"), &path_entries, &path_ext).or_else(|| {
        installation_roots(&environment, &path_entries)
            .into_iter()
            .chain(super::windows::git_registry_roots())
            .map(|root| root.join("cmd").join("git.exe"))
            .find(|candidate| candidate.is_file())
    })
}

#[cfg(not(windows))]
pub fn discover_system_git() -> Option<PathBuf> {
    Some(PathBuf::from("git"))
}

#[cfg(windows)]
pub fn discover_system_windows_shells() -> ShellResolution {
    let environment = std::env::vars_os().collect::<Vec<_>>();
    let path_entries = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .unwrap_or_default();
    let registry_git_roots = super::windows::git_registry_roots();
    discover_windows_shells(&environment, &path_entries, &registry_git_roots)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    fn fixture() -> (PathBuf, Vec<(OsString, OsString)>, Vec<PathBuf>) {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "myserver-shell-discovery-{}-{suffix:032x}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("system/System32/WindowsPowerShell/v1.0")).unwrap();
        fs::create_dir_all(root.join("path")).unwrap();
        fs::create_dir_all(root.join("Git/bin")).unwrap();
        fs::create_dir_all(root.join("Git/cmd")).unwrap();
        for name in ["cmd.exe", "pwsh.exe"] {
            fs::write(root.join("path").join(name), b"").unwrap();
        }
        for path in [
            root.join("system/System32/cmd.exe"),
            root.join("system/System32/WindowsPowerShell/v1.0/powershell.exe"),
            root.join("Git/bin/bash.exe"),
            root.join("Git/cmd/git.exe"),
            root.join("Git/git-bash.exe"),
        ] {
            fs::write(path, b"").unwrap();
        }
        let environment = vec![
            ("systemroot".into(), root.join("system").into_os_string()),
            ("COMSPEC".into(), root.join("path/cmd.exe").into_os_string()),
            ("PATHEXT".into(), ".COM;.EXE;.CMD".into()),
        ];
        (root.clone(), environment, vec![root.join("path")])
    }

    #[test]
    fn discovers_shell_choices_and_uses_the_configured_automatic_order() {
        let (root, environment, path) = fixture();
        let resolution = discover_windows_shells(&environment, &path, &[root.join("Git")]);
        let selected = resolution.selected.unwrap();
        assert_eq!(selected.dialect, ShellDialect::PowerShell7);
        assert_eq!(resolution.shells.len(), 4);
        assert!(
            resolution
                .shells
                .iter()
                .any(|shell| shell.dialect == ShellDialect::GitBash)
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stale_selection_is_reported_without_replacing_the_saved_id() {
        let (root, environment, path) = fixture();
        let resolution = discover_windows_shells(&environment, &path, &[]);
        let selected = selected_shell(resolution, Some("git-bash:C:\\removed\\bash.exe"));
        assert!(!selected.selection_available);
        assert_eq!(
            selected.selected.unwrap().dialect,
            ShellDialect::PowerShell7
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn discovers_power_shell_seven_from_standard_install_roots_without_path() {
        let (root, mut environment, path) = fixture();
        fs::remove_file(root.join("path/pwsh.exe")).unwrap();
        fs::create_dir_all(root.join("Program Files/PowerShell/7")).unwrap();
        let pwsh = root.join("Program Files/PowerShell/7/pwsh.exe");
        fs::write(&pwsh, b"").unwrap();
        environment.push((
            "ProgramFiles".into(),
            root.join("Program Files").into_os_string(),
        ));

        let resolution = discover_windows_shells(&environment, &path, &[]);
        assert_eq!(resolution.selected.unwrap().program, pwsh);
        assert!(
            resolution
                .shells
                .iter()
                .any(|shell| shell.dialect == ShellDialect::PowerShell7)
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn resolves_executable_extensions_in_pathext_order() {
        let (root, _, _) = fixture();
        fs::write(root.join("path/tool.CMD"), b"").unwrap();
        fs::write(root.join("path/tool.EXE"), b"").unwrap();
        let path = vec![root.join("path")];
        let resolved = find_executable(OsStr::new("tool"), &path, &[".CMD".into(), ".EXE".into()]);
        assert_eq!(resolved, Some(root.join("path/tool.CMD")));
        fs::remove_dir_all(root).unwrap();
    }
}
