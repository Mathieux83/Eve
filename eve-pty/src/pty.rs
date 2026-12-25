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
    // SAFETY: getpwuid retourne un buffer statique ou null (verifie,
    // champs pw_dir/pw_name null verifies) copie immediatement en
    // String ; appele depuis le thread manager unique avant fork,
    // jamais en concurrence avec un autre getpwuid.
    unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if !pw.is_null() && !(*pw).pw_dir.is_null() && !(*pw).pw_name.is_null() {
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
        // SAFETY: master/slave pointeurs locaux valides, name/termios
        // null acceptes par openpty, ws pointeur valide ; rc verifie.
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
        // FD_CLOEXEC avant fork : ni master ni slave ne fuient dans le shell
        // (dup2 vers 0/1/2 efface le flag sur les descripteurs standards).
        // SAFETY: master/slave descripteurs valides juste ouverts.
        unsafe {
            libc::fcntl(master, libc::F_SETFD, libc::FD_CLOEXEC);
            libc::fcntl(slave, libc::F_SETFD, libc::FD_CLOEXEC);
            let flags = libc::fcntl(master, libc::F_GETFL);
            libc::fcntl(master, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }

        // SAFETY: getpid sans pointeur ; fork : l'enfant n'utilise que
        // des CStrings preparees avant fork et _exit si exec echoue
        // (limite connue : clearenv/setenv non async-signal-safe stricts).
        let parent_pid = unsafe { libc::getpid() };
        let pid = unsafe { libc::fork() };
        if pid < 0 {
            let e = io::Error::last_os_error();
            // SAFETY: master/slave valides, fermes une fois sur echec fork.
            unsafe {
                libc::close(master);
                libc::close(slave);
            }
            return Err(e);
        }
        if pid == 0 {
            // SAFETY: enfant apres fork, descripteurs valides, CStrings
            // preparees avant fork, _exit(127) si execv echoue ; limite
            // clearenv/setenv notee au fork ci-dessus.
            unsafe {
                libc::close(master);
                // Zero orphelin : si l'agent meurt (meme SIGKILL), le
                // shell recoit SIGHUP. Garde anti-course : parent deja
                // mort entre fork et prctl = sortie immediate.
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGHUP);
                if libc::getppid() != parent_pid {
                    libc::_exit(129);
                }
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
        // SAFETY: slave valide, ferme une fois cote parent apres fork.
        unsafe { libc::close(slave) };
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
        // SAFETY: master possede ; buf slice valide, longueur exacte passee.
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
        // SAFETY: pfd local valide, nfds = 1 exact.
        let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
        rc > 0 && (pfd.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR)) != 0
    }

    /// Écriture non bloquante : retourne le nombre d'octets acceptés
    /// (0 si le buffer du PTY est plein). Ne bloque jamais l'appelant :
    /// à lui de mettre le reste en file bornée (InputQueue).
    pub fn try_write_input(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.is_empty() {
            return Ok(0);
        }
        // SAFETY: master possede ; data slice valide, longueur exacte passee.
        let n = unsafe { libc::write(self.master, data.as_ptr() as *const _, data.len()) };
        if n >= 0 {
            return Ok(n as usize);
        }
        let e = io::Error::last_os_error();
        match e.raw_os_error() {
            Some(libc::EAGAIN) | Some(libc::EINTR) => Ok(0),
            _ => Err(e),
        }
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let ws = winsize(cols, rows);
        // SAFETY: master possede ; ws winsize local, pointeur valide.
        unsafe { libc::ioctl(self.master, libc::TIOCSWINSZ, &ws) };
    }

    /// Code de sortie si terminé (128+signal), sans bloquer.
    pub fn try_wait(&mut self) -> Option<i32> {
        if let Some(code) = self.exit_code {
            return Some(code);
        }
        let mut status: libc::c_int = 0;
        // SAFETY: pid enfant possede, status pointeur local ; exit_code
        // memorise evite tout double reap.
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

    /// Groupes à signaler : groupe du shell + groupe au premier plan du
    /// terminal (job control : chaque job foreground a son propre pgrp,
    /// distinct de celui du shell). tcgetpgrp sur le master donne le
    /// foreground du slave sous Linux ; inaccessible = shell seul.
    fn process_groups(&self) -> Vec<libc::pid_t> {
        let mut groups = vec![self.pid];
        // SAFETY: master possede, aucun pointeur ecrit.
        let fg = unsafe { libc::tcgetpgrp(self.master) };
        if fg > 0 && fg != self.pid {
            groups.push(fg);
        }
        groups
    }

    fn signal_groups(groups: &[libc::pid_t], sig: libc::c_int) {
        for g in groups {
            // SAFETY: groupes > 0 verifies (pid fork, foreground > 0).
            unsafe { libc::kill(-*g, sig) };
        }
    }

    fn groups_alive(groups: &[libc::pid_t]) -> bool {
        groups.iter().any(|g| {
            // SAFETY: groupes > 0 verifies, signal 0 = test d'existence.
            let rc = unsafe { libc::kill(-*g, 0) };
            rc == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
        })
    }

    /// SIGHUP puis SIGKILL aux groupes shell + foreground, même si le shell
    /// est déjà sorti (jobs restants dans son groupe ou au premier plan).
    /// Limite honnête : un job d'arrière-plan dans son propre pgrp, ni
    /// foreground ni groupe du shell, qui ignore SIGHUP ou a fait setsid,
    /// peut survivre — voir spec. Bloquant borné (grâce + reap).
    pub fn terminate(&mut self, grace: Duration) -> i32 {
        let mut groups = self.process_groups();
        Self::signal_groups(&groups, libc::SIGHUP);
        let deadline = Instant::now() + grace;
        loop {
            // Le foreground peut changer pendant la grâce (job qui sort,
            // shell qui reprend la main) : suivre les nouveaux groupes.
            for g in self.process_groups() {
                if !groups.contains(&g) {
                    groups.push(g);
                    Self::signal_groups(&[g], libc::SIGHUP);
                }
            }
            if self.try_wait().is_some() && !Self::groups_alive(&groups) {
                break;
            }
            if Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if self.exit_code.is_none() || Self::groups_alive(&groups) {
            for g in self.process_groups() {
                if !groups.contains(&g) {
                    groups.push(g);
                }
            }
            Self::signal_groups(&groups, libc::SIGKILL);
        }
        let code = match self.exit_code {
            Some(code) => code,
            None => {
                let mut status: libc::c_int = 0;
                // SAFETY: pid enfant possede, status local ; reap apres SIGKILL groupes.
                let rc = unsafe { libc::waitpid(self.pid, &mut status, 0) };
                let code = if rc == self.pid && libc::WIFEXITED(status) {
                    libc::WEXITSTATUS(status)
                } else if rc == self.pid && libc::WIFSIGNALED(status) {
                    128 + libc::WTERMSIG(status)
                } else {
                    1
                };
                self.exit_code = Some(code);
                code
            }
        };
        // Laisser SIGKILL faire effet (borné) pour ne pas rendre la main
        // avec des groupes encore vivants.
        let kill_deadline = Instant::now() + Duration::from_secs(1);
        while Self::groups_alive(&groups) && Instant::now() < kill_deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        code
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        // Même shell déjà sorti : tuer les groupes restants, puis reaper.
        let groups = self.process_groups();
        Self::signal_groups(&groups, libc::SIGKILL);
        if self.exit_code.is_none() {
            let mut status: libc::c_int = 0;
            // SAFETY: pid enfant possede non reape (exit_code None), status local.
            unsafe { libc::waitpid(self.pid, &mut status, 0) };
        }
        // SAFETY: master possede, ferme exactement une fois par Drop.
        unsafe { libc::close(self.master) };
    }
}

/// File d'entrée bornée vers le PTY. L'écriture master est non bloquante ;
/// ce qui ne passe pas attend ici, plafonné. En débordement, le bulk est
/// jeté mais les octets de contrôle (Ctrl+C, Ctrl+D, Ctrl+Z, Ctrl+\\) sont
/// conservés : l'utilisateur garde toujours la main pour interrompre.
pub struct InputQueue {
    buf: Vec<u8>,
    off: usize,
}

pub const INPUT_QUEUE_CAP: usize = 64 * 1024;
const CONTROL_BYTES: [u8; 4] = [0x03, 0x04, 0x1a, 0x1c];
const CONTROL_RESERVE: usize = 1024;

impl Default for InputQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl InputQueue {
    pub fn new() -> Self {
        Self {
            buf: Vec::new(),
            off: 0,
        }
    }

    pub fn pending_len(&self) -> usize {
        self.buf.len() - self.off
    }

    pub fn is_empty(&self) -> bool {
        self.pending_len() == 0
    }

    pub fn pending(&self) -> &[u8] {
        &self.buf[self.off..]
    }

    pub fn consume(&mut self, n: usize) {
        self.off = (self.off + n).min(self.buf.len());
        if self.off == self.buf.len() {
            self.buf.clear();
            self.off = 0;
        }
    }

    pub fn clear(&mut self) {
        self.buf.clear();
        self.off = 0;
    }

    /// Ajoute des données ; retourne le nombre d'octets jetés (débordement).
    pub fn enqueue(&mut self, data: &[u8]) -> usize {
        if self.off > 0 {
            self.buf.drain(..self.off);
            self.off = 0;
        }
        let space = INPUT_QUEUE_CAP.saturating_sub(self.buf.len());
        if data.len() <= space {
            self.buf.extend_from_slice(data);
            return 0;
        }
        self.buf.extend_from_slice(&data[..space]);
        let mut dropped = 0;
        let mut kept_control = 0;
        for b in &data[space..] {
            if CONTROL_BYTES.contains(b) && kept_control < CONTROL_RESERVE {
                self.buf.push(*b);
                kept_control += 1;
            } else {
                dropped += 1;
            }
        }
        dropped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_queue_bornee_controle_preserve() {
        let mut q = InputQueue::new();
        let bulk = vec![b'a'; INPUT_QUEUE_CAP];
        assert_eq!(q.enqueue(&bulk), 0);
        assert_eq!(q.pending_len(), INPUT_QUEUE_CAP);
        // Pleine : le bulk est jeté, Ctrl+C passe quand même.
        let mut more = vec![b'b'; 1000];
        more.push(0x03);
        more.extend_from_slice(b"echo x\n");
        let dropped = q.enqueue(&more);
        assert_eq!(dropped, 1000 + 7);
        assert_eq!(q.pending()[INPUT_QUEUE_CAP], 0x03);
        assert_eq!(q.pending_len(), INPUT_QUEUE_CAP + 1);
    }

    #[test]
    fn input_queue_consume_et_reenqueue() {
        let mut q = InputQueue::new();
        q.enqueue(b"abcdef");
        q.consume(2);
        assert_eq!(q.pending(), b"cdef");
        q.enqueue(b"gh");
        assert_eq!(q.pending(), b"cdefgh");
        q.consume(100);
        assert!(q.is_empty());
        q.enqueue(b"x");
        assert_eq!(q.pending(), b"x");
    }
}
