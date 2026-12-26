//! The foreground window and other Windows facts the daemon needs.
//!
//! Only Windows has a real implementation. Elsewhere these return nothing so
//! the crate, its tests and the simulation commands still build and run.

/// The window in front right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Foreground {
    /// Normalized process name: lowercase, no folder, no `.exe`.
    pub process: String,
    /// The window title as displayed.
    pub title: String,
}

/// True when live window monitoring exists on this platform.
pub fn supported() -> bool {
    cfg!(windows)
}

#[cfg(windows)]
mod imp {
    use super::Foreground;
    use crate::presets::normalize_process;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::SystemInformation::GetTickCount64;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
    };

    fn process_path(pid: u32) -> Option<String> {
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return None;
            }
            let mut buffer = vec![0u16; 1024];
            let mut size = buffer.len() as u32;
            let ok = QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut size);
            CloseHandle(handle);
            if ok == 0 || size == 0 {
                return None;
            }
            Some(String::from_utf16_lossy(&buffer[..size as usize]))
        }
    }

    pub fn foreground() -> Option<Foreground> {
        unsafe {
            let window = GetForegroundWindow();
            if window.is_null() {
                return None;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(window, &mut pid);
            if pid == 0 {
                return None;
            }
            let length = GetWindowTextLengthW(window);
            if length <= 0 {
                return None;
            }
            let mut buffer = vec![0u16; length as usize + 1];
            let copied = GetWindowTextW(window, buffer.as_mut_ptr(), buffer.len() as i32);
            if copied <= 0 {
                return None;
            }
            let title = String::from_utf16_lossy(&buffer[..copied as usize])
                .trim()
                .to_string();
            if title.is_empty() {
                return None;
            }
            let path = process_path(pid)?;
            Some(Foreground {
                process: normalize_process(&path),
                title,
            })
        }
    }

    pub fn idle_seconds() -> u64 {
        unsafe {
            let mut info = LASTINPUTINFO {
                cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
                dwTime: 0,
            };
            if GetLastInputInfo(&mut info) == 0 {
                return 0;
            }
            let now = GetTickCount64() as u32;
            u64::from(now.wrapping_sub(info.dwTime)) / 1000
        }
    }

    pub fn running_processes() -> Vec<String> {
        let mut names = Vec::new();
        unsafe {
            let snapshot: HANDLE = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() {
                return names;
            }
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            if Process32FirstW(snapshot, &mut entry) != 0 {
                loop {
                    let end = entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
                    if !name.is_empty() {
                        names.push(normalize_process(&name));
                    }
                    if Process32NextW(snapshot, &mut entry) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snapshot);
        }
        names
    }
}

#[cfg(not(windows))]
mod imp {
    use super::Foreground;

    pub fn foreground() -> Option<Foreground> {
        None
    }

    pub fn idle_seconds() -> u64 {
        0
    }

    pub fn running_processes() -> Vec<String> {
        Vec::new()
    }
}

pub use imp::{foreground, idle_seconds, running_processes};

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::presets::normalize_process;
    use std::path::Path;

    #[test]
    fn process_snapshot_contains_this_test_binary() {
        let names = running_processes();
        assert!(!names.is_empty());
        let exe = std::env::current_exe().unwrap();
        let stem = Path::new(&exe)
            .file_stem()
            .and_then(|s| s.to_str())
            .map(normalize_process)
            .unwrap();
        assert!(names.contains(&stem), "expected {stem} in the process list");
    }

    #[test]
    fn idle_seconds_is_a_bounded_number() {
        assert!(idle_seconds() < 60 * 60 * 24 * 365);
    }

    #[test]
    fn foreground_never_panics() {
        if let Some(window) = foreground() {
            assert!(!window.process.is_empty());
            assert!(!window.title.is_empty());
            assert_eq!(window.process, normalize_process(&window.process));
        }
    }
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    #[test]
    fn unsupported_platform_returns_nothing() {
        assert!(!supported());
        assert!(foreground().is_none());
        assert_eq!(idle_seconds(), 0);
        assert!(running_processes().is_empty());
    }
}
