//! Facts about a foreground process, read from the OS. Linux reads `/proc`; Windows reads a
//! process snapshot (names, parents) and the process command line; other systems return
//! `None`/`false`, and status falls back to process liveness plus labelled heuristics.

/// Short process name (`/proc/<pid>/comm`).
#[cfg(target_os = "linux")]
pub fn name(pid: u32) -> Option<String> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    Some(s.trim().to_string()).filter(|s| !s.is_empty())
}

#[cfg(windows)]
pub fn name(pid: u32) -> Option<String> {
    win::snapshot()
        .into_iter()
        .find(|p| p.pid == pid)
        .map(|p| p.exe)
}

#[cfg(not(any(target_os = "linux", windows)))]
pub fn name(_pid: u32) -> Option<String> {
    None
}

/// The processes above `pid`, nearest first.
#[cfg(target_os = "linux")]
pub fn ancestors(pid: u32) -> Vec<u32> {
    // The name in the second field may hold spaces; the parent is the second word after it.
    let parent = |p: u32| -> Option<u32> {
        let stat = std::fs::read_to_string(format!("/proc/{p}/stat")).ok()?;
        let after = stat.rsplit_once(')')?.1;
        after.split_whitespace().nth(1)?.parse().ok()
    };
    chain(pid, parent)
}

#[cfg(windows)]
pub fn ancestors(pid: u32) -> Vec<u32> {
    let procs = win::take_snapshot();
    let parent = |p: u32| procs.iter().find(|e| e.pid == p).map(|e| e.parent);
    chain(pid, parent)
}

#[cfg(not(any(target_os = "linux", windows)))]
pub fn ancestors(_pid: u32) -> Vec<u32> {
    Vec::new()
}

#[cfg_attr(not(any(target_os = "linux", windows)), allow(dead_code))]
fn chain(pid: u32, parent: impl Fn(u32) -> Option<u32>) -> Vec<u32> {
    let mut out = Vec::new();
    let mut at = pid;
    while let Some(p) = parent(at).filter(|p| *p > 1 && *p != pid && !out.contains(p)) {
        out.push(p);
        at = p;
    }
    out
}

/// This process and, on Windows, every process on the same console: the shell of the terminal is
/// one of them even when a program between it and this process has ended.
#[cfg(windows)]
pub fn console_pids() -> Vec<u32> {
    use windows_sys::Win32::System::Console::GetConsoleProcessList;
    let mut pids = vec![0u32; 256];
    // SAFETY: the buffer is valid for the length passed; the call writes at most that many.
    let n = unsafe { GetConsoleProcessList(pids.as_mut_ptr(), pids.len() as u32) };
    pids.truncate((n as usize).min(pids.len()));
    pids.push(std::process::id());
    pids
}

#[cfg(not(windows))]
pub fn console_pids() -> Vec<u32> {
    vec![std::process::id()]
}

/// True when the kernel reports the process asleep in a terminal read with its standard
/// input on a terminal — i.e. it is waiting for the user to type.
#[cfg(target_os = "linux")]
pub fn reading_terminal(pid: u32) -> bool {
    let wchan = std::fs::read_to_string(format!("/proc/{pid}/wchan")).unwrap_or_default();
    let in_tty_read = matches!(wchan.trim(), "n_tty_read" | "wait_woken");
    let stdin_is_tty = std::fs::read_link(format!("/proc/{pid}/fd/0"))
        .map(|p| {
            let p = p.to_string_lossy();
            p.starts_with("/dev/pts/") || p.starts_with("/dev/tty")
        })
        .unwrap_or(false);
    in_tty_read && stdin_is_tty
}

#[cfg(not(target_os = "linux"))]
pub fn reading_terminal(_pid: u32) -> bool {
    false
}

/// Runtimes that run an agent script (`node /path/to/pi`), whose own name says nothing.
// Used by the Linux and Windows readers; elsewhere only the tests call it, so the lint is allowed.
#[cfg_attr(not(any(target_os = "linux", windows)), allow(dead_code))]
const RUNTIMES: &[&str] = &["node", "bun", "deno", "python", "python3", "env"];

/// The known agent this process is and its command line, judged from that command line: the
/// program name, or the script a runtime such as node runs.
#[cfg(target_os = "linux")]
pub fn agent(pid: u32, known: &[String]) -> Option<(String, Vec<String>)> {
    let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let argv: Vec<String> = raw
        .split(|b| *b == 0)
        .filter(|a| !a.is_empty())
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect();
    agent_from_argv(&argv, known).map(|a| (a, argv))
}

/// The known agent this process is, or the first one among its descendants (breadth first,
/// a few levels): on Windows a shell often starts an agent through a wrapper such as
/// `claude.cmd` -> `cmd.exe` -> `node.exe cli.js`.
#[cfg(windows)]
pub fn agent(pid: u32, known: &[String]) -> Option<(String, Vec<String>)> {
    agent_within(pid, known, 4)
}

/// The known agent this process itself is.
pub fn agent_itself(pid: u32, known: &[String]) -> Option<String> {
    #[cfg(windows)]
    let found = agent_within(pid, known, 1);
    #[cfg(not(windows))]
    let found = agent(pid, known);
    found.map(|(name, _)| name)
}

#[cfg(windows)]
fn agent_within(pid: u32, known: &[String], levels: usize) -> Option<(String, Vec<String>)> {
    let argv = |p| win::command_line(p).unwrap_or_default();
    let procs = win::snapshot();
    let mut level = vec![pid];
    for _ in 0..levels {
        for &p in &level {
            let Some(exe) = procs.iter().find(|e| e.pid == p).map(|e| e.exe.as_str()) else {
                continue;
            };
            if let Some(label) = crate::agents::canonical(exe) {
                return Some((label.to_string(), argv(p)));
            }
            let base = exe.strip_suffix(".exe").unwrap_or(exe).to_ascii_lowercase();
            if known.contains(&base) {
                return Some((base, argv(p)));
            }
            if RUNTIMES.contains(&base.as_str()) || base == "cmd" {
                let argv = argv(p);
                if let Some(a) = agent_from_argv(&argv, known).or_else(|| agent_from_package(&argv))
                {
                    return Some((a, argv));
                }
            }
        }
        level = procs
            .iter()
            .filter(|e| level.contains(&e.parent) && !is_console_host(&e.exe))
            .map(|e| e.pid)
            .collect();
        if level.is_empty() {
            break;
        }
    }
    None
}

/// The program a shell is running in front of it: its newest child that is not a console
/// host. `None` when the shell has no child (it is at its prompt).
#[cfg(windows)]
pub fn foreground_child(shell: u32) -> Option<u32> {
    front_of(&win::snapshot(), shell)
}

/// One process of a Windows snapshot.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone)]
pub struct Proc {
    pub pid: u32,
    pub parent: u32,
    pub exe: String,
}

/// Console hosts ConPTY attaches to console programs; never the program the user runs.
#[cfg_attr(not(windows), allow(dead_code))]
fn is_console_host(exe: &str) -> bool {
    exe.eq_ignore_ascii_case("conhost.exe") || exe.eq_ignore_ascii_case("OpenConsole.exe")
}

#[cfg_attr(not(windows), allow(dead_code))]
fn front_of(procs: &[Proc], shell: u32) -> Option<u32> {
    let child = |of: u32| {
        procs
            .iter()
            .rfind(|p| p.parent == of && p.pid != of && !is_console_host(&p.exe))
    };
    let is_bash = |p: &Proc| p.exe.eq_ignore_ascii_case("bash.exe");
    let front = child(shell)?;
    // Git for Windows' `bin\bash.exe` only starts the real bash and waits for it.
    if is_bash(front) && procs.iter().any(|p| p.pid == shell && is_bash(p)) {
        return child(front.pid).map(|p| p.pid);
    }
    Some(front.pid)
}

#[cfg(not(any(target_os = "linux", windows)))]
pub fn agent(_pid: u32, _known: &[String]) -> Option<(String, Vec<String>)> {
    None
}

/// The Windows build number, such as 22631.
#[cfg(windows)]
pub fn windows_build() -> Option<u32> {
    use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
    use windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW;
    let mut v = OSVERSIONINFOW {
        dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: `v` is a valid OSVERSIONINFOW whose size field is set as the API requires.
    let status = unsafe { RtlGetVersion(&mut v) };
    (status >= 0).then_some(v.dwBuildNumber)
}

#[cfg(not(windows))]
pub fn windows_build() -> Option<u32> {
    None
}

/// An agent installed as an npm package and started as `node <package dir>/cli.js`: the
/// package directory (`claude-code`, `codex`, ...) names it when the script name does not.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn agent_from_package(argv: &[String]) -> Option<String> {
    argv.iter().skip(1).take(3).find_map(|a| {
        a.split(['/', '\\'])
            .filter(|seg| !seg.is_empty() && *seg != "node_modules" && !seg.starts_with('@'))
            .find_map(crate::agents::canonical)
            .map(str::to_string)
    })
}

#[cfg_attr(not(any(target_os = "linux", windows)), allow(dead_code))]
pub fn agent_from_argv(argv: &[String], known: &[String]) -> Option<String> {
    let base = |s: &str| {
        let b = s.rsplit(['/', '\\']).next().unwrap_or(s);
        b.strip_suffix(".exe").unwrap_or(b).to_string()
    };
    for (i, a) in argv.iter().enumerate().take(3) {
        if i > 0 && a.starts_with('-') {
            continue;
        }
        if let Some(label) = crate::agents::canonical(a) {
            return Some(label.to_string());
        }
        let b = base(a);
        if known.contains(&b) {
            return Some(b);
        }
        if !RUNTIMES.contains(&b.as_str()) && i == 0 {
            return None;
        }
    }
    None
}

/// Windows process snapshot and command-line reader.
#[cfg(windows)]
mod win {
    use super::Proc;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    use windows_sys::Wdk::System::Threading::{
        NtQueryInformationProcess, ProcessCommandLineInformation,
    };
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE, UNICODE_STRING};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    /// Every process (pid, parent pid, exe name). Status is computed for each session on every
    /// poll, so one snapshot is shared for a short while instead of taken per call.
    pub fn snapshot() -> Vec<Proc> {
        static CACHE: Mutex<Option<(Instant, Vec<Proc>)>> = Mutex::new(None);
        let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, procs)) = cache.as_ref() {
            if at.elapsed() < Duration::from_millis(400) {
                return procs.clone();
            }
        }
        let procs = take_snapshot();
        *cache = Some((Instant::now(), procs.clone()));
        procs
    }

    pub fn take_snapshot() -> Vec<Proc> {
        let mut out = Vec::new();
        // SAFETY: the snapshot handle is checked and closed; the entry is a plain struct whose
        // dwSize is set as the API requires.
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE || snap.is_null() {
                return out;
            }
            let mut e: PROCESSENTRY32W = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            if Process32FirstW(snap, &mut e) != 0 {
                loop {
                    let n = e
                        .szExeFile
                        .iter()
                        .position(|c| *c == 0)
                        .unwrap_or(e.szExeFile.len());
                    out.push(Proc {
                        pid: e.th32ProcessID,
                        parent: e.th32ParentProcessID,
                        exe: String::from_utf16_lossy(&e.szExeFile[..n]),
                    });
                    if Process32NextW(snap, &mut e) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snap);
        }
        out
    }

    /// The process command line split into arguments, or `None` when it cannot be read
    /// (for example a process of another user).
    pub fn command_line(pid: u32) -> Option<Vec<String>> {
        // SAFETY: the process handle is checked and closed; the buffer is 8-byte aligned and
        // sized from the length the first call reports; the UNICODE_STRING it holds points
        // inside that buffer and is read only while the buffer lives.
        let text = unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return None;
            }
            let mut len = 0u32;
            NtQueryInformationProcess(
                h,
                ProcessCommandLineInformation,
                std::ptr::null_mut(),
                0,
                &mut len,
            );
            let min = std::mem::size_of::<UNICODE_STRING>() / 8 + 1;
            let mut buf = vec![0u64; (len as usize).div_ceil(8).max(min)];
            let status = NtQueryInformationProcess(
                h,
                ProcessCommandLineInformation,
                buf.as_mut_ptr().cast(),
                (buf.len() * 8) as u32,
                &mut len,
            );
            CloseHandle(h);
            if status < 0 {
                return None;
            }
            let us = &*(buf.as_ptr() as *const UNICODE_STRING);
            if us.Buffer.is_null() || us.Length == 0 {
                return None;
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(
                us.Buffer,
                us.Length as usize / 2,
            ))
        };
        Some(super::split_command_line(&text))
    }
}

/// Splits a Windows command line into arguments: whitespace separates, double quotes group.
#[cfg_attr(not(windows), allow(dead_code))]
fn split_command_line(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let (mut quoted, mut any) = (false, false);
    for c in s.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            c => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{agent_from_argv, agent_from_package, front_of, split_command_line, Proc};

    #[test]
    fn the_program_in_front_of_a_windows_shell() {
        let p = |pid, parent, exe: &str| Proc {
            pid,
            parent,
            exe: exe.into(),
        };
        let cmd = vec![p(10, 1, "cmd.exe"), p(11, 10, "conhost.exe")];
        assert_eq!(front_of(&cmd, 10), None, "at its prompt");
        let mut busy = cmd.clone();
        busy.push(p(12, 10, "claude.exe"));
        assert_eq!(front_of(&busy, 10), Some(12));
        // Git Bash: the wrapper's bash is the shell itself, not a program it runs.
        let mut git = vec![p(20, 1, "bash.exe"), p(21, 20, "bash.exe")];
        assert_eq!(front_of(&git, 20), None, "at its prompt");
        git.push(p(22, 21, "claude.exe"));
        assert_eq!(front_of(&git, 20), Some(22));
        // A script run by PowerShell in PowerShell is a program, not the prompt.
        let ps = vec![p(30, 1, "powershell.exe"), p(31, 30, "powershell.exe")];
        assert_eq!(front_of(&ps, 30), Some(31));
    }

    #[test]
    fn windows_command_lines_and_npm_agents() {
        let argv = split_command_line(
            r#""C:\Program Files\nodejs\node.exe"  "C:\Users\u\npm\node_modules\@anthropic-ai\claude-code\cli.js" --resume"#,
        );
        assert_eq!(argv.len(), 3);
        assert_eq!(argv[0], r"C:\Program Files\nodejs\node.exe");
        assert_eq!(agent_from_argv(&argv, &[]), None);
        assert_eq!(agent_from_package(&argv).as_deref(), Some("claude"));
        let codex = split_command_line(r"node C:\npm\node_modules\@openai\codex\bin\codex.js");
        assert_eq!(agent_from_argv(&codex, &[]).as_deref(), Some("codex"));
        assert_eq!(
            agent_from_package(&split_command_line("node server.js")),
            None
        );
    }

    #[test]
    fn agents_are_found_directly_or_behind_a_runtime() {
        let known: Vec<String> = ["pi", "opencode"].iter().map(|s| s.to_string()).collect();
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            agent_from_argv(&v(&["/home/u/.opencode/bin/opencode"]), &known).as_deref(),
            Some("opencode")
        );
        assert_eq!(
            agent_from_argv(&v(&["node", "/home/u/.local/bin/pi"]), &known).as_deref(),
            Some("pi")
        );
        assert_eq!(
            agent_from_argv(&v(&["node", "--no-warnings", "/x/pi"]), &known).as_deref(),
            Some("pi")
        );
        assert_eq!(agent_from_argv(&v(&["vim", "pi"]), &known), None);
        assert_eq!(agent_from_argv(&v(&["node", "server.js"]), &known), None);
    }
}
