//! Intégration PTY réelle (Unix uniquement) : bash interactif, écho, resize, exit.
#![cfg(unix)]

use std::time::{Duration, Instant};

use eve_pty::pty::PtySession;

/// Écriture complète via l'API non bloquante (petites données de test).
fn write_all(pty: &mut PtySession, data: &[u8]) {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut off = 0;
    while off < data.len() {
        match pty.try_write_input(&data[off..]) {
            Ok(0) => {
                assert!(Instant::now() < deadline, "écriture PTY bloquée");
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(n) => off += n,
            Err(e) => panic!("écriture PTY: {e}"),
        }
    }
}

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

/// Lit jusqu'à `MARQUEUR-<pid>` en sortie réelle (l'écho de la commande
/// contient le marqueur suivi de `$!`/`$$`, pas de chiffres).
fn read_pid(pty: &mut PtySession, marker: &str, timeout: Duration) -> i32 {
    let deadline = Instant::now() + timeout;
    let mut acc = String::new();
    let mut buf = [0u8; 4096];
    while Instant::now() < deadline {
        for (idx, _) in acc.match_indices(marker) {
            let rest = &acc[idx + marker.len()..];
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if !digits.is_empty() && rest.len() > digits.len() {
                return digits.parse().expect("pid");
            }
        }
        if pty.readable(100) {
            if let Ok(n) = pty.read_available(&mut buf) {
                if n > 0 {
                    acc.push_str(&String::from_utf8_lossy(&buf[..n]));
                }
            }
        }
    }
    panic!("pid après « {marker} » introuvable : {acc:?}");
}

#[test]
fn shell_interactif_echo_et_exit_code() {
    let mut pty = PtySession::spawn(80, 24).expect("spawn PTY");
    write_all(&mut pty, b"echo bonjour-$((40+2))\n");
    read_until(&mut pty, "bonjour-42", Duration::from_secs(10));
    pty.resize(120, 40);
    write_all(&mut pty, b"stty size\n");
    read_until(&mut pty, "40 120", Duration::from_secs(10));
    write_all(&mut pty, b"exit 7\n");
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
    write_all(&mut pty, b"sleep 60\n");
    std::thread::sleep(Duration::from_millis(300));
    let code = pty.terminate(Duration::from_secs(2));
    // SIGHUP (129) ou SIGKILL (137) selon la réaction de bash.
    assert!(code == 129 || code == 137, "code inattendu: {code}");
    assert_eq!(pty.try_wait(), Some(code));
}

#[test]
fn ctrl_c_interrompt_malgre_sigint_ignore_herite() {
    // Régression : agent lancé en arrière-plan => SIGINT ignoré, hérité par
    // fork/exec jusqu'à bash puis transmis à ses enfants ; Ctrl+C doit
    // quand même interrompre la commande au premier plan.
    // SAFETY: signal(SIGINT, SIG_IGN) sans pointeur ; disposition restaurée après le spawn.
    unsafe { libc::signal(libc::SIGINT, libc::SIG_IGN) };
    let mut pty = PtySession::spawn(80, 24).expect("spawn PTY");
    // Restaurer dès le fork fait : ne pas polluer les autres tests du binaire.
    // SAFETY: signal(SIGINT, SIG_DFL) sans pointeur ; restaure la disposition par défaut.
    unsafe { libc::signal(libc::SIGINT, libc::SIG_DFL) };
    write_all(&mut pty, b"echo pret-$((40+2)); sleep 60\n");
    read_until(&mut pty, "pret-42", Duration::from_secs(10));
    std::thread::sleep(Duration::from_millis(300));
    write_all(&mut pty, &[0x03]); // Ctrl+C
    write_all(&mut pty, b"echo apres-$?\n");
    read_until(&mut pty, "apres-130", Duration::from_secs(10));
    write_all(&mut pty, b"exit\n");
}

#[test]
fn terminate_meme_si_shell_sorti_job_groupe_tue() {
    // Régression : shell sorti mais job restant dans son groupe de
    // processus (set +m = pas de job control, même pgrp). terminate doit
    // quand même SIGHUP/SIGKILL le groupe, pas rendre le code tout de suite.
    let mut pty = PtySession::spawn(80, 24).expect("spawn PTY");
    write_all(
        &mut pty,
        b"set +m; (trap '' HUP; exec sleep 60) & echo JOB-$!; exit 3\n",
    );
    let job_pid = read_pid(&mut pty, "JOB-", Duration::from_secs(10));
    // Attendre la sortie du shell (le job, lui, vit toujours).
    let deadline = Instant::now() + Duration::from_secs(10);
    while pty.try_wait().is_none() {
        assert!(Instant::now() < deadline, "shell non terminé");
        std::thread::sleep(Duration::from_millis(20));
    }
    // SAFETY: kill(job_pid, 0) sans pointeur : test d'existence seul, aucun signal envoyé.
    assert_eq!(unsafe { libc::kill(job_pid, 0) }, 0, "job déjà mort ?");
    // Le job ignore SIGHUP : c'est SIGKILL au groupe qui doit le tuer.
    let code = pty.terminate(Duration::from_millis(500));
    assert_eq!(code, 3);
    let deadline = Instant::now() + Duration::from_secs(5);
    // SAFETY: kill(job_pid, 0) sans pointeur : test d'existence seul, aucun signal envoyé.
    while unsafe { libc::kill(job_pid, 0) } == 0 {
        assert!(Instant::now() < deadline, "job survivant après terminate");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn terminate_job_foreground_tue() {
    // Job au premier plan = pgrp distinct du shell : terminate le signale
    // via tcgetpgrp(master), pas seulement le groupe du shell.
    let mut pty = PtySession::spawn(80, 24).expect("spawn PTY");
    write_all(&mut pty, b"bash -c 'echo FG-$$; sleep 60'\n");
    let fg_pid = read_pid(&mut pty, "FG-", Duration::from_secs(10));
    std::thread::sleep(Duration::from_millis(300));
    let code = pty.terminate(Duration::from_secs(2));
    assert!(code == 129 || code == 137, "code inattendu: {code}");
    let deadline = Instant::now() + Duration::from_secs(5);
    // SAFETY: kill(fg_pid, 0) sans pointeur : test d'existence seul, aucun signal envoyé.
    while unsafe { libc::kill(fg_pid, 0) } == 0 {
        assert!(
            Instant::now() < deadline,
            "foreground survivant après terminate"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn pas_de_fd_pty_herite_dans_le_shell() {
    // FD_CLOEXEC avant fork : le shell ne doit voir aucun /dev/ptmx hérité.
    let mut pty = PtySession::spawn(80, 24).expect("spawn PTY");
    write_all(
        &mut pty,
        b"echo FD-$(ls -l /proc/$$/fd | grep -c ptmx)-FAIT
",
    );
    let count = read_pid(&mut pty, "FD-", Duration::from_secs(10));
    assert_eq!(count, 0, "fd ptmx hérité dans le shell");
    write_all(&mut pty, b"exit\n");
}

#[test]
fn try_write_input_non_bloquant_buffer_plein() {
    // Shell occupé (sleep foreground) : le buffer d'entrée finit plein,
    // try_write_input rend 0 vite au lieu de bloquer l'agent.
    let mut pty = PtySession::spawn(80, 24).expect("spawn PTY");
    write_all(&mut pty, b"sleep 60\n");
    std::thread::sleep(Duration::from_millis(300));
    let chunk = vec![b'a'; 8192];
    let start = Instant::now();
    let mut saw_zero = false;
    for _ in 0..512 {
        match pty.try_write_input(&chunk) {
            Ok(0) => {
                saw_zero = true;
                break;
            }
            Ok(_) => {}
            Err(e) => panic!("try_write_input: {e}"),
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "écriture bloquante"
        );
    }
    assert!(saw_zero, "buffer jamais plein en 4 Mio");
    assert!(start.elapsed() < Duration::from_secs(5));
    pty.terminate(Duration::from_secs(2));
}
