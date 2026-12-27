//! Which processes belong to which agent on Windows. It only looks, and never touches a process.
//!
//! Windows uses process ids again, and keeps the id of a parent that has ended. So a parent
//! only counts if it started before its child.
use std::{collections::HashMap, io, iter::successors, mem::size_of};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, GetLastError, ERROR_INVALID_PARAMETER, ERROR_NO_MORE_FILES, FILETIME, HANDLE, INVALID_HANDLE_VALUE,
    },
    System::{
        Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS},
        ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
        Threading::{
            GetExitCodeProcess, GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
        },
    },
};

const AGENTS: &[&str] = &["claude", "codex", "cursor-agent", "gemini", "opencode", "aider", "goose", "amp"];
/// The exit code of a process that has not ended.
const STILL_ACTIVE: u32 = 259;
/// Longest way up from a process, in case of a circle.
const DEEPEST: usize = 64;

/// `pid` and `start` together name a process for good. `pid` alone does not.
#[derive(Clone, Debug, PartialEq)]
pub struct Process {
    pub pid: u32,
    /// As Windows says it: it may have ended, and its id may belong to another process now.
    /// `Ancestry::parent` checks that.
    pub parent: u32,
    /// The file name without `.exe`, with its upper and lower case. The Claude desktop
    /// app is "Claude" as on a Mac, though its file is called `claude.exe` like the agent's.
    pub name: String,
    /// In 100 ns since 1601 (FILETIME). 0 if Windows does not let us look.
    pub start: u64,
    /// CPU time used so far on all cores, in ns. 0 if Windows does not let us look.
    pub cpu: u64,
    /// Private memory in bytes, also what was moved to the page file. Nothing is counted twice
    /// in a sum. 0 if Windows does not let us look.
    pub memory: u64,
}

/// Closes itself.
struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

/// All rows of the process list: id, parent and name.
fn list() -> io::Result<Vec<(u32, u32, String)>> {
    let handle = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let handle = Handle(handle);
    let mut row = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    let mut out = vec![];
    let mut more = unsafe { Process32FirstW(handle.0, &mut row) };
    while more != 0 {
        out.push((row.th32ProcessID, row.th32ParentProcessID, name(&row.szExeFile)));
        more = unsafe { Process32NextW(handle.0, &mut row) };
    }
    // Half a list would look as if agents had ended.
    let e = io::Error::last_os_error();
    if e.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
        Ok(out)
    } else {
        Err(e)
    }
}

/// Nothing if the process has ended, and `Some(None)` if we may not look at it.
fn open(pid: u32) -> Option<Option<Handle>> {
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if !handle.is_null() {
        return Some(Some(Handle(handle)));
    }
    (unsafe { GetLastError() } != ERROR_INVALID_PARAMETER).then_some(None)
}

fn has_ended(h: &Handle) -> bool {
    let mut code = STILL_ACTIVE;
    unsafe { GetExitCodeProcess(h.0, &mut code) != 0 && code != STILL_ACTIVE }
}

/// Start in 100 ns since 1601, and CPU time in ns.
fn times(h: &Handle) -> Option<(u64, u64)> {
    let zero = FILETIME::default();
    let (mut start, mut end, mut kernel, mut user) = (zero, zero, zero, zero);
    let ok = unsafe { GetProcessTimes(h.0, &mut start, &mut end, &mut kernel, &mut user) };
    (ok != 0).then(|| (ticks(start), (ticks(kernel) + ticks(user)) * 100))
}

fn memory(h: &Handle) -> Option<u64> {
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    let mut m = PROCESS_MEMORY_COUNTERS_EX { cb: size, ..Default::default() };
    // Windows takes the longer struct here too, and knows it by its size.
    let ok = unsafe { K32GetProcessMemoryInfo(h.0, (&mut m as *mut PROCESS_MEMORY_COUNTERS_EX).cast(), size) };
    (ok != 0).then_some(m.PrivateUsage as u64)
}

fn path(h: &Handle) -> Option<String> {
    let mut text = vec![0; 32768];
    let mut len = text.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(h.0, 0, text.as_mut_ptr(), &mut len) };
    (ok != 0).then(|| String::from_utf16_lossy(&text[..len as usize]))
}

/// Installed from the Store package, or by the older installer. The agent that comes with
/// the app is in neither folder.
fn is_desktop_app(path: &str) -> bool {
    let path = path.to_lowercase();
    path.contains(r"\windowsapps\claude_") || path.contains(r"\anthropicclaude\")
}

fn ticks(t: FILETIME) -> u64 {
    (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64
}

fn name(file: &[u16]) -> String {
    let end = file.iter().position(|c| *c == 0).unwrap_or(file.len());
    let name = String::from_utf16_lossy(&file[..end]);
    match name.len().checked_sub(4).and_then(|at| name.split_at_checked(at)) {
        Some((stem, end)) if !stem.is_empty() && end.eq_ignore_ascii_case(".exe") => stem.into(),
        _ => name,
    }
}

/// Every process that runs now. Those we may not look at are in it too, with a start of 0.
pub fn snapshot() -> io::Result<Vec<Process>> {
    // Windows does not use an id again while a handle to its process is open. So we first
    // open all of them, and what the second list says is about the same processes.
    let open: HashMap<u32, Option<Handle>> =
        list()?.into_iter().filter(|r| r.0 != 0).filter_map(|r| Some((r.0, open(r.0)?))).collect();
    let mut out = vec![];
    for (pid, parent, mut name) in list()? {
        // One that is new in the second list has its turn at the next look.
        let Some(handle) = open.get(&pid) else { continue };
        if handle.as_ref().is_some_and(has_ended) {
            continue;
        }
        if name == "claude" && handle.as_ref().and_then(path).is_some_and(|p| is_desktop_app(&p)) {
            name = "Claude".into();
        }
        let (start, cpu) = handle.as_ref().and_then(times).unwrap_or_default();
        let memory = handle.as_ref().and_then(memory).unwrap_or_default();
        out.push(Process { pid, parent, name, start, cpu, memory });
    }
    Ok(out)
}

/// By name only. An agent that runs inside `node` or `python` is not found this way.
pub fn is_agent(p: &Process) -> bool {
    // Case matters: "claude" is the agent, "Claude" is the desktop app.
    p.start != 0 && AGENTS.contains(&p.name.as_str())
}

/// Who started whom, in one snapshot.
pub struct Ancestry<'a> {
    all: &'a [Process],
    by_pid: HashMap<u32, &'a Process>,
}

impl<'a> Ancestry<'a> {
    pub fn new(all: &'a [Process]) -> Self {
        Ancestry { all, by_pid: all.iter().map(|p| (p.pid, p)).collect() }
    }

    /// The process that really started this one, if it still runs. If a start time is
    /// not known, nobody can tell, and the answer is no.
    pub fn parent(&self, p: &Process) -> Option<&'a Process> {
        let up = self.by_pid.get(&p.parent).copied()?;
        (up.pid != p.pid && up.start != 0 && up.start <= p.start).then_some(up)
    }

    /// The agent this process belongs to: the nearest one above it, or itself. An agent
    /// started directly by the same program is a helper of that one.
    pub fn agent(&self, p: &'a Process) -> Option<&'a Process> {
        let nearest = successors(Some(p), |p| self.parent(p)).take(DEEPEST).find(|p| is_agent(p))?;
        successors(Some(nearest), |p| self.parent(p).filter(|up| up.name == p.name)).take(DEEPEST).last()
    }

    /// All agents, without their helpers. The oldest is first.
    pub fn agents(&self) -> Vec<&'a Process> {
        let mut out: Vec<_> = self.all.iter().filter(|p| self.agent(p).is_some_and(|a| a.pid == p.pid)).collect();
        out.sort_by_key(|p| (p.start, p.pid));
        out
    }

    /// The agent, its helpers and everything they started. What another agent below it
    /// started belongs to that one, so each process is counted once.
    pub fn members(&self, agent: &Process) -> Vec<&'a Process> {
        self.all.iter().filter(|p| self.agent(p).is_some_and(|a| (a.pid, a.start) == (agent.pid, agent.start))).collect()
    }
}

/// Report cumulative CPU time, not an instantaneous CPU percentage.
pub fn show() -> io::Result<()> {
    let all = snapshot()?;
    let tree = Ancestry::new(&all);
    println!("  AGENT       PID   PARENT    CPU (s)   PRIVATE (MB)  PROGRAM");
    for agent in tree.agents() {
        for p in tree.members(agent) {
            let parent = tree.parent(p).map_or_else(|| "-".into(), |a| a.pid.to_string());
            println!(
                "{:>7} {:>9} {:>8} {:>10.1} {:>14}  {}",
                agent.pid,
                p.pid,
                parent,
                p.cpu as f64 / 1e9,
                p.memory >> 20,
                p.name
            );
        }
    }
    Ok(())
}

/// Everything here is made up. No test looks at real processes.
#[cfg(test)]
mod tests {
    use super::*;

    fn all(rows: &[(u32, u32, &str, u64)]) -> Vec<Process> {
        let row = |&(pid, parent, name, start): &(u32, u32, &str, u64)| Process {
            pid,
            parent,
            name: name.into(),
            start,
            cpu: 1,
            memory: 10,
        };
        rows.iter().map(row).collect()
    }
    /// The agent of the last row.
    fn agent(rows: &[(u32, u32, &str, u64)]) -> Option<u32> {
        let all = all(rows);
        Ancestry::new(&all).agent(all.last().unwrap()).map(|p| p.pid)
    }

    #[test]
    fn a_job_belongs_to_the_agent_above_it() {
        assert_eq!(agent(&[(8, 4, "claude", 1), (12, 8, "bash", 2), (16, 12, "cargo", 3)]), Some(8));
        assert_eq!(agent(&[(8, 4, "explorer", 1), (12, 8, "pwsh", 2), (16, 12, "cargo", 3)]), None);
        assert_eq!(agent(&[(8, 4, "claude", 1)]), Some(8), "an agent belongs to itself");
    }
    #[test]
    fn a_reused_parent_id_is_not_the_parent() {
        assert_eq!(agent(&[(8, 4, "claude", 9), (12, 8, "cargo", 3)]), None);
        assert_eq!(agent(&[(8, 4, "claude", 1), (12, 8, "bash", 9), (16, 12, "cargo", 3)]), None, "also further up");
        assert_eq!(agent(&[(8, 4, "claude", 3), (12, 8, "cargo", 3)]), Some(8), "started at the same moment");
    }
    #[test]
    fn a_parent_that_has_ended_is_nobody() {
        assert_eq!(agent(&[(8, 4, "claude", 1), (16, 12, "cargo", 3)]), None);
    }
    #[test]
    fn an_unknown_start_proves_nothing() {
        assert_eq!(agent(&[(8, 4, "claude", 0), (12, 8, "cargo", 3)]), None);
        assert_eq!(agent(&[(8, 4, "claude", 1), (12, 8, "cargo", 0)]), None);
        assert_eq!(agent(&[(8, 4, "claude", 0), (12, 8, "cargo", 0)]), None);
    }
    #[test]
    fn a_circle_ends() {
        assert_eq!(agent(&[(8, 12, "bash", 1), (12, 8, "cargo", 1)]), None);
        assert_eq!(agent(&[(8, 8, "claude", 1)]), Some(8));
        assert!(agent(&[(8, 12, "claude", 1), (12, 8, "claude", 1)]).is_some());
    }
    #[test]
    fn each_process_is_counted_for_one_agent() {
        let all = all(&[
            (40, 12, "codex", 5),
            (8, 4, "claude", 1),
            (12, 8, "bash", 2),
            (16, 8, "claude", 3),
            (20, 16, "cargo", 4),
            (44, 40, "rustc", 6),
            (48, 4, "notepad", 7),
        ]);
        let t = Ancestry::new(&all);
        let pids = |v: Vec<&Process>| v.iter().map(|p| p.pid).collect::<Vec<_>>();
        assert_eq!(pids(t.agents()), [8, 40], "the second claude is a helper");
        assert_eq!(pids(t.members(&all[1])), [8, 12, 16, 20]);
        assert_eq!(pids(t.members(&all[0])), [40, 44]);
        let reused = Process { start: 99, ..all[1].clone() };
        assert!(t.members(&reused).is_empty(), "an agent from an earlier look, with an id that was used again");
    }
    #[test]
    fn names_lose_exe_and_keep_their_case() {
        let name = |s: &str| name(&s.encode_utf16().chain([0, 120]).collect::<Vec<_>>());
        assert_eq!(name("claude.exe"), "claude");
        assert_eq!(name("Claude.EXE"), "Claude");
        assert_eq!(name("System"), "System");
        assert_eq!(name(".exe"), ".exe");
        assert_eq!(name("a€€"), "a€€");
        assert!(!is_agent(&all(&[(8, 4, "Claude", 1)])[0]));
    }
    #[test]
    fn the_claude_app_is_not_the_agent() {
        assert!(is_desktop_app(r"C:\Program Files\WindowsApps\Claude_20.1.0.0_x64__abc\app\claude.exe"));
        assert!(is_desktop_app(r"C:\Users\me\AppData\Local\AnthropicClaude\app-1.0.0\claude.exe"));
        assert!(!is_desktop_app(r"C:\Users\me\.local\bin\claude.exe"));
        assert!(!is_desktop_app(r"C:\Users\me\AppData\Roaming\Claude\claude-code\2.0.0\claude.exe"));
        assert_eq!(agent(&[(8, 4, "Claude", 1), (12, 8, "claude", 2), (16, 12, "cargo", 3)]), Some(12));
    }
    #[test]
    fn both_halves_of_a_time_count() {
        assert_eq!(ticks(FILETIME { dwLowDateTime: 5, dwHighDateTime: 2 }), (2 << 32) + 5);
    }
}
