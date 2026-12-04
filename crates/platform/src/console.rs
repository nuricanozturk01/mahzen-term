//! The Windows console: a hidden one for the window program, and key-by-key input for `tf`.
//! On other systems everything here does nothing.

/// Give a window (GUI subsystem) program one invisible console, shared by everything it starts. Without it every
/// console child (git, kubectl, language servers) opens a window of its own. Call once at the start.
#[allow(unsafe_code)]
pub fn hide_child_consoles() {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        use windows_sys::Win32::System::Console::{AttachConsole, FreeConsole};
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

        // `pause` waits on the pipe, so the helper lives exactly as long as this process.
        let Ok(mut helper) = Command::new("cmd.exe")
            .args(["/d", "/c", "pause"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
        else {
            return;
        };
        for _ in 0..100 {
            // SAFETY: both calls take no pointers; they only change which console this process belongs to.
            let attached = unsafe {
                FreeConsole();
                AttachConsole(helper.id()) != 0
            };
            if attached {
                break;
            }
            // The helper's console may not exist yet.
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        std::mem::forget(helper.stdin.take());
    }
}

/// Write to the terminal that started this window program, if there is one (`mahzenterm --version`).
#[allow(unsafe_code)]
pub fn attach_parent_console() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
        // SAFETY: takes no pointers; failure only means there is no console to write to.
        unsafe {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

/// The Windows console in key-by-key mode with VT input and output; the earlier modes return when dropped.
#[derive(Debug)]
pub struct RawConsole {
    #[cfg(windows)]
    input: u32,
    #[cfg(windows)]
    output: u32,
}

impl RawConsole {
    /// Whether this process has a Windows console that can be switched. Always false elsewhere.
    #[allow(unsafe_code)]
    pub fn available() -> bool {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Console::{
                GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE,
            };
            let mut mode = 0;
            // SAFETY: the handle comes from the system and `mode` is a valid place to write to.
            unsafe { GetConsoleMode(GetStdHandle(STD_INPUT_HANDLE), &mut mode) != 0 }
        }
        #[cfg(not(windows))]
        false
    }

    /// Switch to raw mode. `None` without a Windows console.
    #[allow(unsafe_code)]
    pub fn enter() -> Option<Self> {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Console::*;
            let (mut input, mut output) = (0, 0);
            // SAFETY: handles come from the system; the mode pointers are valid locals.
            unsafe {
                let stdin = GetStdHandle(STD_INPUT_HANDLE);
                let stdout = GetStdHandle(STD_OUTPUT_HANDLE);
                if GetConsoleMode(stdin, &mut input) == 0
                    || GetConsoleMode(stdout, &mut output) == 0
                {
                    return None;
                }
                let raw = input & !(ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_PROCESSED_INPUT);
                if SetConsoleMode(stdin, raw | ENABLE_VIRTUAL_TERMINAL_INPUT) == 0 {
                    return None;
                }
                SetConsoleMode(
                    stdout,
                    output | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING,
                );
            }
            Some(Self { input, output })
        }
        #[cfg(not(windows))]
        None
    }
}

#[cfg(windows)]
impl Drop for RawConsole {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        use windows_sys::Win32::System::Console::*;
        // SAFETY: restores modes read from these same handles.
        unsafe {
            SetConsoleMode(GetStdHandle(STD_INPUT_HANDLE), self.input);
            SetConsoleMode(GetStdHandle(STD_OUTPUT_HANDLE), self.output);
        }
    }
}

/// Whether an empty read from standard input means it is closed. Not in a Windows console, where Ctrl+Z reads as
/// empty (a closed pane ends the process there anyway).
pub fn empty_read_is_end() -> bool {
    !RawConsole::available()
}
