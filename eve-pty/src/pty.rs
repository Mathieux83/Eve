//! PTY réel Unix : openpty + fork + setsid + TIOCSCTTY + bash -i.
//! Environnement nettoyé (env_clear équivalent : clearenv puis liste fixe).

use std::ffi::CString;
use std::io;
use std::os::unix::io::RawFd;
use std::time::{Duration, Instant};

pub struct PtySession {
    master: RawFd,
    pid: libc::pid_t,
    exit_code: Option<i32>,
}

fn winsize(cols: u16, rows: u16) -> libc::winsize {
    libc::winsize {
        ws_col: cols,
        ws_row: rows,
        ws_xpixel: 0,
        ws_ypixel: 0,
    }
}

fn home_and_user() -> (String, String) {
    let home = std::env::var("HOME").unwrap_or_default();
    let user = std::env::var("USER").unwrap_or_default();
    if !home.is_empty() && !user.is_empty() {
        return (home, user);
    }
    unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if !pw.is_null() {
            let h = std::ffi::CStr::from_ptr((*pw).pw_dir)
                .to_string_lossy()
                .into_owned();
            let u = std::ffi::CStr::from_ptr((*pw).pw_name)
                .to_string_lossy()
                .into_owned();
            return (
                if home.is_empty() { h } else { home },
                if user.is_empty() { u } else { user },
            );
        }
    }
    (home, user)
}

impl PtySession {
    pub fn spawn(cols: u16, rows: u16) -> io::Result<Self> {
        let (home, user) = home_and_user();
        let cwd = {
            let ws = format!("{home}/workspace");
            if std::path::Path::new(&ws).is_dir() {
                ws
            } else {
                home.clone()
            }
        };
        let env: Vec<(String, String)> = vec![
            ("HOME".into(), home.clone()),
            ("USER".into(), user.clone()),
            ("LOGNAME".into(), user),
            ("TERM".into(), "xterm-256color".into()),
            (
                "PATH".into(),
                format!("{home}/.local/bin:/usr/local/bin:/usr/bin:/bin"),
            ),
            ("LANG".into(), "C.UTF-8".into()),
            ("SHELL".into(), "/bin/bash".into()),
        ];
        // Préparer les CStrings avant fork : l'enfant ne doit pas allouer.
        let c_env: Vec<(CString, CString)> = env
            .iter()
            .map(|(k, v)| {
                (
                    CString::new(k.as_str()).unwrap(),
                    CString::new(v.as_str()).unwrap(),
                )
            })
            .collect();
        let c_cwd = CString::new(cwd).unwrap_or_else(|_| CString::new("/").unwrap());
        let c_bash = CString::new("/bin/bash").unwrap();
        let c_arg0 = CString::new("bash").unwrap();
        let c_arg1 = CString::new("-i").unwrap();

        let mut master: RawFd = -1;
        let mut slave: RawFd = -1;
        let ws = winsize(cols, rows);
        let rc = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null(),
                &ws,
            )
        };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }

        let pid = unsafe { libc::fork() };
        if pid < 0 {
            let e = io::Error::last_os_error();
            unsafe {
                libc::close(master);
                libc::close(slave);
            }
            return Err(e);
        }
        if pid == 0 {
            unsafe {
                libc::close(master);
                libc::setsid();
                libc::ioctl(slave, libc::TIOCSCTTY, 0);
                libc::dup2(slave, 0);
                libc::dup2(slave, 1);
                libc::dup2(slave, 2);
                if slave > 2 {
                    libc::close(slave);
                }
                libc::clearenv();
                for (k, v) in &c_env {
                    libc::setenv(k.as_ptr(), v.as_ptr(), 1);
                }
                libc::chdir(c_cwd.as_ptr());
                // Agent lancé en arrière-plan : SIGINT/SIGQUIT ignorés, hérités
                // par fork/exec puis transmis par bash à ses enfants (Ctrl+C
                // sans effet). Restaurer SIG_DFL pour les signaux de terminal
                // et de job control, plus SIGPIPE (ignoré par le runtime Rust).
                for sig in [
                    libc::SIGINT,
                    libc::SIGQUIT,
                    libc::SIGHUP,
                    libc::SIGTSTP,
                    libc::SIGTTIN,
                    libc::SIGTTOU,
                    libc::SIGPIPE,
                ] {
                    libc::signal(sig, libc::SIG_DFL);
                }
                let argv = [c_arg0.as_ptr(), c_arg1.as_ptr(), std::ptr::null()];
                libc::execv(c_bash.as_ptr(), argv.as_ptr());
                libc::_exit(127);
            }
        }
        unsafe {
            libc::close(slave);
            let flags = libc::fcntl(master, libc::F_GETFL);
            libc::fcntl(master, libc::F_SETFL, flags | libc::O_NONBLOCK);
            libc::fcntl(master, libc::F_SETFD, libc::FD_CLOEXEC);
        }
        Ok(Self {
            master,
            pid,
            exit_code: None,
        })
    }

    pub fn pid(&self) -> i32 {
        self.pid
    }

    /// Lit ce qui est disponible. Ok(0) = rien pour l'instant ou EOF.
    pub fn read_available(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = unsafe { libc::read(self.master, buf.as_mut_ptr() as *mut _, buf.len()) };
        if n > 0 {
            return Ok(n as usize);
        }
        if n == 0 {
            return Ok(0);
        }
        let e = io::Error::last_os_error();
        match e.raw_os_error() {
            Some(libc::EAGAIN) | Some(libc::EINTR) | Some(libc::EIO) => Ok(0),
            _ => Err(e),
        }
    }

    pub fn readable(&self, timeout_ms: i32) -> bool {
        let mut pfd = libc::pollfd {
            fd: self.master,
            events: libc::POLLIN,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
        rc > 0 && (pfd.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR)) != 0
    }

    pub fn write_input(&mut self, data: &[u8]) -> io::Result<()> {
        let mut off = 0;
        while off < data.len() {
            let n = unsafe {
                libc::write(
                    self.master,
                    data[off..].as_ptr() as *const _,
                    data.len() - off,
                )
            };
            if n > 0 {
                off += n as usize;
                continue;
            }
            let e = io::Error::last_os_error();
            match e.raw_os_error() {
                Some(libc::EINTR) => continue,
                Some(libc::EAGAIN) => {
                    // Buffer plein : attendre brièvement plutôt que perdre.
                    let mut pfd = libc::pollfd {
                        fd: self.master,
                        events: libc::POLLOUT,
                        revents: 0,
                    };
                    unsafe { libc::poll(&mut pfd, 1, 100) };
                }
                Some(libc::EIO) => return Ok(()), // shell parti
                _ => return Err(e),
            }
        }
        Ok(())
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let ws = winsize(cols, rows);
        unsafe { libc::ioctl(self.master, libc::TIOCSWINSZ, &ws) };
    }

    /// Code de sortie si terminé (128+signal), sans bloquer.
    pub fn try_wait(&mut self) -> Option<i32> {
        if let Some(code) = self.exit_code {
            return Some(code);
        }
        let mut status: libc::c_int = 0;
        let rc = unsafe { libc::waitpid(self.pid, &mut status, libc::WNOHANG) };
        if rc == self.pid {
            let code = if libc::WIFEXITED(status) {
                libc::WEXITSTATUS(status)
            } else if libc::WIFSIGNALED(status) {
                128 + libc::WTERMSIG(status)
            } else {
                1
            };
            self.exit_code = Some(code);
            Some(code)
        } else {
            None
        }
    }

    /// SIGHUP au groupe, délai de grâce, puis SIGKILL au groupe. Bloquant borné.
    pub fn terminate(&mut self, grace: Duration) -> i32 {
        if let Some(code) = self.try_wait() {
            return code;
        }
        unsafe { libc::kill(-self.pid, libc::SIGHUP) };
        let deadline = Instant::now() + grace;
        while Instant::now() < deadline {
            if let Some(code) = self.try_wait() {
                return code;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        unsafe { libc::kill(-self.pid, libc::SIGKILL) };
        let mut status: libc::c_int = 0;
        unsafe { libc::waitpid(self.pid, &mut status, 0) };
        let code = if libc::WIFEXITED(status) {
            libc::WEXITSTATUS(status)
        } else if libc::WIFSIGNALED(status) {
            128 + libc::WTERMSIG(status)
        } else {
            1
        };
        self.exit_code = Some(code);
        code
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        if self.exit_code.is_none() {
            unsafe {
                libc::kill(-self.pid, libc::SIGKILL);
                let mut status: libc::c_int = 0;
                libc::waitpid(self.pid, &mut status, 0);
            }
        }
        unsafe { libc::close(self.master) };
    }
}
