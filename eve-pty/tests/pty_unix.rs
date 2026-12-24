//! Intégration PTY réelle (Unix uniquement) : bash interactif, écho, resize, exit.
#![cfg(unix)]

use std::time::{Duration, Instant};

use eve_pty::pty::PtySession;

fn read_until(pty: &mut PtySession, needle: &str, timeout: Duration) -> String {
    let deadline = Instant::now() + timeout;
    let mut acc = String::new();
    let mut buf = [0u8; 4096];
    while Instant::now() < deadline {
        if pty.readable(100) {
            if let Ok(n) = pty.read_available(&mut buf) {
                if n > 0 {
                    acc.push_str(&String::from_utf8_lossy(&buf[..n]));
                    if acc.contains(needle) {
                        return acc;
                    }
                }
            }
        }
    }
    panic!("« {needle} » introuvable dans la sortie PTY : {acc:?}");
}

#[test]
fn shell_interactif_echo_et_exit_code() {
    let mut pty = PtySession::spawn(80, 24).expect("spawn PTY");
    pty.write_input(b"echo bonjour-$((40+2))\n").unwrap();
    read_until(&mut pty, "bonjour-42", Duration::from_secs(10));
    pty.resize(120, 40);
    pty.write_input(b"stty size\n").unwrap();
    read_until(&mut pty, "40 120", Duration::from_secs(10));
    pty.write_input(b"exit 7\n").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(code) = pty.try_wait() {
            assert_eq!(code, 7);
            break;
        }
        assert!(Instant::now() < deadline, "shell non terminé");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn terminate_tue_le_groupe() {
    let mut pty = PtySession::spawn(80, 24).expect("spawn PTY");
    pty.write_input(b"sleep 60\n").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let code = pty.terminate(Duration::from_secs(2));
    // SIGHUP (129) ou SIGKILL (137) selon la réaction de bash.
    assert!(code == 129 || code == 137, "code inattendu: {code}");
    assert_eq!(pty.try_wait(), Some(code));
}
