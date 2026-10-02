//! Starts the game on a pseudo-terminal of its own: it reads its console
//! from stdin and prints to stdout as it does under tmux, in its own session
//! (so signals to the supervisor's process group don't reach it).

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};

use crate::game::Launch;

pub struct Spawned {
    pub child: Child,
    /// Write console lines here.
    pub input: File,
    /// Read the game's output here.
    pub output: File,
}

pub fn spawn(l: &Launch) -> std::io::Result<Spawned> {
    let (mut master, mut slave) = (0, 0);
    let ws = libc::winsize { ws_row: 50, ws_col: 400, ws_xpixel: 0, ws_ypixel: 0 };
    if unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null(), &ws) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    unsafe {
        // No echo of what we type (we log input ourselves), and plain "\n" line ends.
        let mut t: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(slave, &mut t) == 0 {
            t.c_lflag &= !(libc::ECHO | libc::ECHONL);
            t.c_oflag &= !libc::OPOST;
            libc::tcsetattr(slave, libc::TCSANOW, &t);
        }
        libc::fcntl(master, libc::F_SETFD, libc::FD_CLOEXEC);
        libc::fcntl(slave, libc::F_SETFD, libc::FD_CLOEXEC);
    }
    let master = unsafe { OwnedFd::from_raw_fd(master) };
    let slave = unsafe { OwnedFd::from_raw_fd(slave) };
    let mut cmd = Command::new(&l.program);
    cmd.args(&l.args)
        .env_clear()
        .envs(l.env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .current_dir(&l.cwd)
        .stdin(Stdio::from(slave.try_clone()?))
        .stdout(Stdio::from(slave.try_clone()?))
        .stderr(Stdio::from(slave.try_clone()?));
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            libc::ioctl(0, libc::TIOCSCTTY as _, 0);
            // A clean signal state: the supervisor may have blocked or ignored some.
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::sigprocmask(libc::SIG_SETMASK, &set, std::ptr::null_mut());
            for s in [libc::SIGPIPE, libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
                libc::signal(s, libc::SIG_DFL);
            }
            // Yama (ptrace_scope 1) only lets ancestors attach: let the
            // supervisor's children (gdb for hang dumps) attach too.
            libc::prctl(libc::PR_SET_PTRACER, libc::getppid() as libc::c_ulong, 0, 0, 0);
            Ok(())
        });
    }
    let child = cmd.spawn()?;
    drop(slave);
    let output = File::from(master);
    let input = output.try_clone()?;
    Ok(Spawned { child, input, output })
}

/// Reads output until the game closes its terminal, calling `line` for each line.
pub fn read_lines(mut out: File, mut line: impl FnMut(String)) {
    let mut buf = [0u8; 8192];
    let mut pending: Vec<u8> = Vec::new();
    loop {
        match out.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                pending.extend_from_slice(&buf[..n]);
                while let Some(i) = pending.iter().position(|b| *b == b'\n') {
                    let l: Vec<u8> = pending.drain(..=i).collect();
                    line(String::from_utf8_lossy(&l[..l.len() - 1]).into_owned());
                }
                // A prompt without a newline shouldn't sit forever.
                if pending.len() > 16384 {
                    line(String::from_utf8_lossy(&pending).into_owned());
                    pending.clear();
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            // EIO: every slave side closed (the game exited).
            Err(_) => break,
        }
    }
    if !pending.is_empty() {
        line(String::from_utf8_lossy(&pending).into_owned());
    }
}

pub fn write_line(input: &mut File, line: &str) -> std::io::Result<()> {
    let clean: String = line.chars().filter(|c| *c != '\n' && *c != '\r').collect();
    input.write_all(format!("{clean}\n").as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_on_a_pty() {
        // `sh` reads lines from its terminal and answers.
        let l = Launch {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "tty >/dev/null && echo tty-ok; read x; echo got:$x; echo $CSRS_TEST".into()],
            env: vec![("CSRS_TEST".into(), "env-ok".into()), ("PATH".into(), "/usr/bin:/bin".into())],
            cwd: "/".into(),
            shown: String::new(),
        };
        let mut s = spawn(&l).unwrap();
        write_line(&mut s.input, "hello").unwrap();
        let mut lines = Vec::new();
        read_lines(s.output, |l| lines.push(l));
        let status = s.child.wait().unwrap();
        assert!(status.success());
        assert_eq!(lines, vec!["tty-ok", "got:hello", "env-ok"], "{lines:?}");
    }
}
