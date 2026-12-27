//! `aheno run` on Windows: heavy commands take turns. A turn is a file opened
//! without sharing, so Windows frees it even if we crash. Nothing here watches
//! memory or slows other jobs.
use std::{
    env,
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io,
    os::windows::fs::OpenOptionsExt,
    path::PathBuf,
    process::{exit, Command},
    thread,
    time::Duration,
};

const HELP: &str = "
  aheno run [options] <command>        run a heavy command when it is its turn
    --slots <n>              heavy jobs allowed at once (default: 1)
    --max-wait <seconds>     accepted, but does nothing: memory is not checked on Windows yet
  aheno help                 this text
  aheno version              the version

  Example: aheno run --slots 2 cargo test
  On Windows only these commands work. Jobs take turns, but nothing is slowed or paused.

";

const ERROR_SHARING_VIOLATION: i32 = 32;

#[link(name = "kernel32")]
extern "system" {
    fn SetConsoleCtrlHandler(handler: Option<unsafe extern "system" fn(u32) -> i32>, add: i32) -> i32;
}

/// Ctrl-C and Ctrl-Break already reach the child through the console. We stay to
/// keep its turn and to pass on its exit code.
unsafe extern "system" fn leave_to_child(event: u32) -> i32 {
    (event <= 1) as i32
}

fn fail(msg: &str) -> ! {
    eprintln!("aheno: {msg}");
    exit(2)
}

fn home() -> PathBuf {
    env::var_os("AHENO_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env::var_os("USERPROFILE").unwrap_or_default()).join(".aheno"))
}

fn try_lock(name: &str) -> io::Result<Option<File>> {
    fs::create_dir_all(home())?;
    let path = home().join(format!("{name}.lock"));
    match OpenOptions::new().create(true).truncate(false).write(true).share_mode(0).open(path) {
        Ok(f) => Ok(Some(f)),
        Err(e) if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION) => Ok(None),
        Err(e) => Err(e),
    }
}

fn free_slot(slots: usize) -> io::Result<Option<File>> {
    for i in 0..slots {
        if let Some(f) = try_lock(&format!("slot-{i}"))? {
            return Ok(Some(f));
        }
    }
    Ok(None)
}

/// Stands in line until it is this job's turn. It ends when the file is closed.
fn turn(slots: usize) -> io::Result<File> {
    let mut told = false;
    let mut wait = |why: &str| {
        if !told {
            eprintln!("aheno: waiting, {why}");
            told = true;
        }
        thread::sleep(Duration::from_millis(100));
    };
    let _line = loop {
        match try_lock("run-line")? {
            Some(f) => break f,
            None => wait("other jobs are ahead"),
        }
    };
    loop {
        match free_slot(slots)? {
            Some(f) => return Ok(f),
            None => wait(&format!("{slots} heavy job(s) already running")),
        }
    }
}

fn run(slots: usize, cmd: &[OsString]) -> io::Result<i32> {
    // A job inside a job already has a turn. Waiting again would deadlock.
    let _turn = match env::var_os("AHENO_JOB") {
        Some(_) => None,
        // Without a place to write nobody can take turns. The command matters more.
        None => turn(slots).map_err(|e| eprintln!("aheno: not waiting for a turn: {}: {e}", home().display())).ok(),
    };
    unsafe { SetConsoleCtrlHandler(Some(leave_to_child), 1) };
    let mut child = match Command::new(&cmd[0]).args(&cmd[1..]).env("AHENO_JOB", "1").spawn() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("aheno: {}: {e}", cmd[0].to_string_lossy());
            return Ok(if e.kind() == io::ErrorKind::NotFound { 127 } else { 126 });
        }
    };
    Ok(child.wait()?.code().unwrap_or(1))
}

/// Takes the options of `run` from the front; returns the slots and the command.
fn options(mut a: &[OsString]) -> (usize, &[OsString]) {
    let mut slots = 1;
    while let Some(flag) = a.first().map(|f| f.to_string_lossy()).filter(|f| f.starts_with("--")) {
        if flag == "--" {
            a = &a[1..];
            break;
        }
        if flag != "--slots" && flag != "--max-wait" {
            fail(&format!("unknown option {flag}"));
        }
        let Some(n) = a.get(1).and_then(|v| v.to_str()?.parse::<u64>().ok()) else { fail(&format!("{flag} needs a number")) };
        if flag == "--slots" {
            slots = usize::try_from(n.max(1)).unwrap_or_else(|_| fail("--slots is too large"));
        }
        a = &a[2..];
    }
    (slots, a)
}

pub fn main() {
    let a: Vec<OsString> = env::args_os().skip(1).collect();
    let words: Vec<_> = a.iter().map(|w| w.to_string_lossy()).collect();
    let words: Vec<&str> = words.iter().map(|w| w.as_ref()).collect();
    match words[..] {
        [] | ["help" | "--help" | "-h"] | ["help", "run"] | ["run", "--help" | "-h", ..] => print!("{HELP}"),
        ["version" | "--version" | "-V"] => println!("aheno {}", env!("CARGO_PKG_VERSION")),
        ["version" | "--version" | "-V", extra, ..] => {
            fail(&format!("version takes nothing after it, but got {extra}. Try: aheno help"))
        }
        ["run", ..] => {
            let (slots, cmd) = options(&a[1..]);
            if cmd.is_empty() {
                fail("run needs a command, for example: aheno run --slots 2 cargo test");
            }
            exit(run(slots, cmd).unwrap_or_else(|e| fail(&e.to_string())))
        }
        ["help" | "--help" | "-h", other, ..] | [other, ..] => {
            fail(&format!("{other} is not supported on Windows. Only aheno run is. Try: aheno help"))
        }
    }
}
