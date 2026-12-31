//! Run `mind` on a pseudo-terminal and read what its screen shows, for what only
//! a terminal brings out: the TUI, and the modes and the screen it leaves behind.

use super::*;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::process::CommandExt;
use std::process::{Child, ExitStatus};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const ROWS: usize = 30;
const COLS: usize = 100;

/// How long a test waits for something to show. A loaded machine is slow; a
/// screen that never shows it is the failure.
const PATIENCE: Duration = Duration::from_secs(60);

/// `mind` running on a terminal of its own. Dropping it ends the process.
pub struct Term {
    child: Child,
    leader: File,
    /// Held open so that the terminal outlives the process on it.
    _follower: File,
    modes: [libc::tcflag_t; 4],
    output: mpsc::Receiver<Vec<u8>>,
    screen: Screen,
    /// Whether the alternate screen was ever entered.
    pub used_alternate: bool,
}

impl Term {
    /// Start `mind <args>` in the sandbox.
    pub fn start(sb: &Sandbox, args: &[&str], envs: &[(&str, &str)]) -> Term {
        let (leader, follower) = open_pty();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mind"));
        cmd.args(args)
            .current_dir(&sb.base)
            .env("MIND_HOME", &sb.mind_home)
            .env("CLAUDE_HOME", &sb.claude_home)
            .env("TERM", "xterm-256color")
            .env("LC_ALL", "C.UTF-8")
            .envs(envs.iter().copied())
            .stdin(follower.try_clone().unwrap())
            .stdout(follower.try_clone().unwrap())
            .stderr(follower.try_clone().unwrap());
        // SAFETY: `setsid` and `ioctl` are async-signal-safe.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let modes = modes_of(&leader);
        let child = cmd.spawn().expect("spawn mind on a terminal");
        let (tx, output) = mpsc::channel();
        let mut reader = leader.try_clone().unwrap();
        std::thread::spawn(move || {
            let mut buf = [0; 4096];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        Term {
            child,
            leader,
            _follower: follower,
            modes,
            output,
            screen: Screen::new(),
            used_alternate: false,
        }
    }

    /// Type `keys`.
    pub fn keys(&mut self, keys: &str) {
        self.leader.write_all(keys.as_bytes()).unwrap();
    }

    /// Wait until the screen shows every one of `texts`.
    pub fn shows(&mut self, texts: &[&str]) {
        self.wait_for(&format!("{texts:?}"), |screen| {
            let text = screen.text();
            texts.iter().all(|t| text.contains(t))
        });
    }

    /// Move the selection to the first row that holds `label`, by `key`.
    pub fn select(&mut self, label: &str, key: &str) {
        for _ in 0..ROWS {
            self.wait_for("a selected row", |s| s.selected().is_some());
            let row = self.screen.selected().unwrap();
            if row.contains(label) {
                return;
            }
            self.keys(key);
            self.wait_for("another selected row", |s| {
                s.selected().is_some_and(|now| now != row)
            });
        }
        panic!("no row {label:?} on:\n{}", self.screen.text());
    }

    /// Wait for the process to end, and for the last of its output.
    pub fn exit(&mut self) -> ExitStatus {
        let deadline = Instant::now() + PATIENCE;
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            assert!(
                Instant::now() < deadline,
                "still running, showing:\n{}",
                self.screen.text()
            );
            self.read(Duration::from_millis(20));
        };
        while self.read(Duration::from_millis(200)) {}
        status
    }

    /// Assert that the terminal is as it was before `mind` started on it.
    pub fn assert_restored(&self) {
        assert!(!self.screen.alternate, "left in the alternate screen");
        assert!(!self.changed_modes(), "the terminal's modes");
    }

    /// Whether the terminal is in other modes than before `mind` started.
    pub fn changed_modes(&self) -> bool {
        modes_of(&self.leader) != self.modes
    }

    /// The text on the screen now.
    pub fn text(&self) -> String {
        self.screen.text()
    }

    fn wait_for(&mut self, what: &str, seen: impl Fn(&Screen) -> bool) {
        let deadline = Instant::now() + PATIENCE;
        while !seen(&self.screen) {
            assert!(
                Instant::now() < deadline,
                "never showed {what}; the screen:\n{}",
                self.screen.text()
            );
            self.read(Duration::from_millis(100));
        }
    }

    /// Take in the output that arrives within `wait`. False when none did.
    fn read(&mut self, wait: Duration) -> bool {
        let Ok(bytes) = self.output.recv_timeout(wait) else {
            return false;
        };
        self.screen.feed(&bytes);
        self.used_alternate |= self.screen.alternate;
        true
    }
}

impl Drop for Term {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn open_pty() -> (File, File) {
    let mut size: libc::winsize = unsafe { std::mem::zeroed() };
    size.ws_row = ROWS as _;
    size.ws_col = COLS as _;
    let (mut leader, mut follower) = (-1, -1);
    // SAFETY: openpty fills the two fds; each is owned by a File below. A
    // `*mut` size serves both signatures: macOS takes `*mut`, Linux `*const`.
    unsafe {
        let rc = libc::openpty(
            &mut leader,
            &mut follower,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &raw mut size,
        );
        assert_eq!(rc, 0, "openpty: {}", std::io::Error::last_os_error());
        // Else a `mind` another test starts now would hold this terminal open.
        for fd in [leader, follower] {
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        }
        (File::from_raw_fd(leader), File::from_raw_fd(follower))
    }
}

/// The input, output, control, and local modes of a terminal, read from its
/// leader: macOS revokes the follower when the session on it ends.
fn modes_of(leader: &File) -> [libc::tcflag_t; 4] {
    // SAFETY: `tcgetattr` only fills the struct it is given.
    unsafe {
        let mut t: libc::termios = std::mem::zeroed();
        let rc = libc::tcgetattr(leader.as_raw_fd(), &mut t);
        assert_eq!(rc, 0, "tcgetattr: {}", std::io::Error::last_os_error());
        [t.c_iflag, t.c_oflag, t.c_cflag, t.c_lflag]
    }
}

/// What a terminal shows after the sequences `mind` and crossterm write. Every
/// character takes one column, so a test keeps to those that do.
struct Screen {
    cells: Vec<Vec<char>>,
    row: usize,
    col: usize,
    alternate: bool,
    /// The normal screen, while the alternate one shows.
    normal: Vec<Vec<char>>,
    /// Bytes of a sequence or a character that has not fully arrived.
    rest: Vec<u8>,
}

impl Screen {
    fn new() -> Screen {
        Screen {
            cells: vec![vec![' '; COLS]; ROWS],
            row: 0,
            col: 0,
            alternate: false,
            normal: Vec::new(),
            rest: Vec::new(),
        }
    }

    fn text(&self) -> String {
        let lines = self.cells.iter().map(|row| {
            let line: String = row.iter().collect();
            line.trim_end().to_string()
        });
        lines.collect::<Vec<_>>().join("\n")
    }

    /// The row the selection mark is on.
    fn selected(&self) -> Option<String> {
        let text = self.text();
        let row = text.lines().find(|line| line.contains('\u{276f}'));
        row.map(str::to_string)
    }

    fn feed(&mut self, bytes: &[u8]) {
        self.rest.extend_from_slice(bytes);
        let rest = std::mem::take(&mut self.rest);
        let valid = match std::str::from_utf8(&rest) {
            Ok(text) => text.len(),
            Err(e) => e.valid_up_to(),
        };
        let text = std::str::from_utf8(&rest[..valid]).unwrap();
        let mut at = 0;
        while let Some(c) = text[at..].chars().next() {
            if c != '\u{1b}' {
                self.put(c);
                at += c.len_utf8();
                continue;
            }
            let Some(len) = sequence_len(&text[at..]) else {
                break;
            };
            self.sequence(&text[at..at + len]);
            at += len;
        }
        self.rest = rest[at..].to_vec();
    }

    fn put(&mut self, c: char) {
        match c {
            '\r' => self.col = 0,
            '\n' => self.line_feed(),
            '\u{8}' => self.col = self.col.saturating_sub(1),
            c if c.is_control() => {}
            c => {
                if self.col == COLS {
                    self.col = 0;
                    self.line_feed();
                }
                self.cells[self.row][self.col] = c;
                self.col += 1;
            }
        }
    }

    fn line_feed(&mut self) {
        if self.row + 1 < ROWS {
            self.row += 1;
        } else {
            self.cells.remove(0);
            self.cells.push(vec![' '; COLS]);
        }
    }

    fn sequence(&mut self, sequence: &str) {
        let Some(body) = sequence.strip_prefix("\u{1b}[") else {
            return;
        };
        let (params, last) = body.split_at(body.len() - 1);
        let number = |i: usize| -> usize {
            let param = params.split(';').nth(i);
            param.and_then(|p| p.parse().ok()).unwrap_or(0)
        };
        let count = number(0).max(1);
        match (params, last) {
            ("?1049", "h") => {
                let blank = vec![vec![' '; COLS]; ROWS];
                self.normal = std::mem::replace(&mut self.cells, blank);
                self.alternate = true;
            }
            ("?1049", "l") if self.alternate => {
                self.cells = std::mem::take(&mut self.normal);
                self.alternate = false;
            }
            (_, "H") => {
                self.row = count.min(ROWS) - 1;
                self.col = number(1).clamp(1, COLS) - 1;
            }
            (_, "A") => self.row = self.row.saturating_sub(count),
            (_, "B") => self.row = (self.row + count).min(ROWS - 1),
            (_, "C") => self.col = (self.col + count).min(COLS - 1),
            (_, "D") => self.col = self.col.saturating_sub(count),
            (_, "G") => self.col = count.min(COLS) - 1,
            (_, "K") => {
                let from = if number(0) == 0 { self.col } else { 0 };
                self.cells[self.row][from.min(COLS)..].fill(' ');
            }
            (_, "J") => {
                if number(0) == 0 {
                    self.cells[self.row][self.col.min(COLS)..].fill(' ');
                    let below = self.cells.iter_mut().skip(self.row + 1);
                    below.for_each(|row| row.fill(' '));
                } else {
                    self.cells.iter_mut().for_each(|row| row.fill(' '));
                }
            }
            _ => {}
        }
    }
}

/// The length of the escape sequence `text` starts with, `None` when its end has
/// not arrived.
fn sequence_len(text: &str) -> Option<usize> {
    let second = text[1..].chars().next()?;
    if second != '[' {
        return Some(1 + second.len_utf8());
    }
    let end = text[2..].find(|c: char| ('@'..='~').contains(&c))?;
    Some(2 + end + 1)
}
