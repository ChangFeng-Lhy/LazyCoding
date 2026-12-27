use std::path::Path;

fn normalized_components(path: &str) -> Vec<String> {
    let mut path = path.replace('/', "\\");
    if let Some(rest) = path.strip_prefix("\\\\?\\UNC\\") {
        path = format!("\\\\{rest}");
    } else if let Some(rest) = path.strip_prefix("\\\\?\\") {
        path = rest.to_string();
    }

    path.split('\\')
        .filter(|component| !component.is_empty())
        .map(|component| {
            let component = component.trim_end_matches(['.', ' ']).to_lowercase();
            if component.strip_prefix("git~").is_some_and(|suffix| {
                !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit())
            }) {
                ".git".to_string()
            } else {
                component
            }
        })
        .filter(|component| !component.is_empty())
        .collect()
}

#[cfg(any(windows, test))]
pub fn contains(root: &Path, candidate: &Path) -> bool {
    let Some(root) = root.to_str() else {
        return false;
    };
    let Some(candidate) = candidate.to_str() else {
        return false;
    };
    let root = normalized_components(root);
    let candidate = normalized_components(candidate);
    !root.is_empty() && candidate.len() >= root.len() && candidate[..root.len()] == root
}

pub fn is_git_metadata_path(path: &Path) -> bool {
    path.to_str().is_some_and(|path| {
        normalized_components(path)
            .iter()
            .any(|component| component == ".git")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn containment_uses_windows_components_and_case_insensitive_drive_letters() {
        assert!(contains(
            Path::new("C:\\Users\\Dev\\repo"),
            Path::new("c:/users/dev/REPO/src")
        ));
        assert!(!contains(
            Path::new("C:\\Users\\Dev\\repo"),
            Path::new("C:\\Users\\Dev\\repo-other")
        ));
        assert!(contains(
            Path::new("\\\\server\\share\\repo"),
            Path::new("\\\\SERVER\\SHARE\\REPO\\src")
        ));
        assert!(contains(
            Path::new("C:\\repo"),
            Path::new("\\\\?\\C:\\repo\\src")
        ));
    }

    #[test]
    fn git_metadata_aliases_are_rejected_after_windows_normalization() {
        for path in [
            "C:\\repo\\.git",
            "C:\\repo\\.git.",
            "C:\\repo\\.git ",
            "C:\\repo\\GIT~1",
            "C:\\repo\\GIT~2",
            "C:\\repo\\GIT~12",
        ] {
            assert!(is_git_metadata_path(Path::new(path)), "{path}");
        }
        assert!(!is_git_metadata_path(Path::new("C:\\repo\\src")));
    }
}
