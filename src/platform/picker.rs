use std::path::{Path, PathBuf};

pub const WINDOWS_PICKER_ARGUMENTS: [&str; 4] =
    ["-NoProfile", "-NonInteractive", "-STA", "-EncodedCommand"];

pub const WINDOWS_PICKER_ENCODED_COMMAND: &str = "WwBDAG8AbgBzAG8AbABlAF0AOgA6AE8AdQB0AHAAdQB0AEUAbgBjAG8AZABpAG4AZwAgAD0AIABbAFMAeQBzAHQAZQBtAC4AVABlAHgAdAAuAFUAVABGADgARQBuAGMAbwBkAGkAbgBnAF0AOgA6AG4AZQB3ACgAJABmAGEAbABzAGUAKQA7ACAAQQBkAGQALQBUAHkAcABlACAALQBBAHMAcwBlAG0AYgBsAHkATgBhAG0AZQAgAFMAeQBzAHQAZQBtAC4AVwBpAG4AZABvAHcAcwAuAEYAbwByAG0AcwA7ACAAJABkAGkAYQBsAG8AZwAgAD0AIABOAGUAdwAtAE8AYgBqAGUAYwB0ACAAUwB5AHMAdABlAG0ALgBXAGkAbgBkAG8AdwBzAC4ARgBvAHIAbQBzAC4ARgBvAGwAZABlAHIAQgByAG8AdwBzAGUAcgBEAGkAYQBsAG8AZwA7ACAAJABkAGkAYQBsAG8AZwAuAFMAaABvAHcATgBlAHcARgBvAGwAZABlAHIAQgB1AHQAdABvAG4AIAA9ACAAJAB0AHIAdQBlADsAIAAkAGQAaQBhAGwAbwBnAC4AUwBlAGwAZQBjAHQAZQBkAFAAYQB0AGgAIAA9ACAAWwBFAG4AdgBpAHIAbwBuAG0AZQBuAHQAXQA6ADoARwBlAHQARQBuAHYAaQByAG8AbgBtAGUAbgB0AFYAYQByAGkAYQBiAGwAZQAoACIATQBZAFMARQBSAFYARQBSAF8AUABJAEMASwBFAFIAXwBTAFQAQQBSAFQAIgApADsAIABpAGYAIAAoACQAZABpAGEAbABvAGcALgBTAGgAbwB3AEQAaQBhAGwAbwBnACgAKQAgAC0AZQBxACAAWwBTAHkAcwB0AGUAbQAuAFcAaQBuAGQAbwB3AHMALgBGAG8AcgBtAHMALgBEAGkAYQBsAG8AZwBSAGUAcwB1AGwAdABdADoAOgBPAEsAKQAgAHsAIABbAEMAbwBuAHMAbwBsAGUAXQA6ADoATwB1AHQALgBXAHIAaQB0AGUAKAAkAGQAaQBhAGwAbwBnAC4AUwBlAGwAZQBjAHQAZQBkAFAAYQB0AGgAKQAgAH0A";

pub fn windows_powershell_path(system_root: &Path) -> PathBuf {
    system_root
        .join("System32")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_picker_uses_absolute_system_powershell_and_encoded_sta_arguments() {
        let system_root = Path::new(r"C:\Windows");
        let executable = windows_powershell_path(system_root);
        let expected = system_root
            .join("System32")
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe");
        assert_eq!(executable, expected);
        #[cfg(windows)]
        assert!(executable.is_absolute());
        assert_eq!(
            WINDOWS_PICKER_ARGUMENTS,
            ["-NoProfile", "-NonInteractive", "-STA", "-EncodedCommand"]
        );
        assert!(WINDOWS_PICKER_ENCODED_COMMAND.len() > 100);
        assert!(!WINDOWS_PICKER_ENCODED_COMMAND.contains("MYSERVER_PICKER_START"));
    }
}
