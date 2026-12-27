pub mod process;
pub mod version;

pub fn git_registry_roots() -> Vec<std::path::PathBuf> {
    use winreg::{RegKey, enums::HKEY_CURRENT_USER};

    let mut roots = Vec::new();
    for hive in [HKEY_CURRENT_USER, winreg::enums::HKEY_LOCAL_MACHINE] {
        let key = RegKey::predef(hive);
        if let Ok(git_key) = key.open_subkey("Software\\GitForWindows")
            && let Ok(path) = git_key.get_value::<String, _>("InstallPath")
        {
            roots.push(std::path::PathBuf::from(path));
        }
    }
    roots
}
