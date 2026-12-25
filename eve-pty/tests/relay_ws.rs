//! Intégration relay : auth, agent_offline, doublon, forward validé.
//! Lance le binaire eve-pty-relay sur des ports éphémères, token temporaire.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::{client, Message, WebSocket};

type Ws = WebSocket<TcpStream>;
const TOKEN: &str = "jeton-integration";

struct Relay {
    child: Child,
    browser: String,
    agent: String,
    _token_file: std::path::PathBuf,
}

static RELAY_COUNTER: AtomicUsize = AtomicUsize::new(0);

fn start_relay() -> Relay {
    start_relay_env(&[])
}

/// Extrait (browser, agent) de la ligne de demarrage du relay :
/// "eve-pty-relay: browser 127.0.0.1:PORT, agent 127.0.0.1:PORT, idle 30s"
fn parse_relay_addrs(line: &str) -> Option<(String, String)> {
    let rest = line.strip_prefix("eve-pty-relay: browser ")?;
    let (browser, rest) = rest.split_once(", agent ")?;
    let (agent, _) = rest.split_once(", idle ")?;
    Some((browser.to_string(), agent.to_string()))
}

fn start_relay_env(extra: &[(&str, &str)]) -> Relay {
    // Fichier token unique par demarrage : l'ancien chemin partage par
    // PID etait tronque/supprime par les tests paralleles (Drop), un
    // relay lent a lire son token refusait alors de demarrer.
    let n = RELAY_COUNTER.fetch_add(1, Ordering::SeqCst);
    let token_file =
        std::env::temp_dir().join(format!("eve-pty-test-token-{}-{n}.txt", std::process::id()));
    std::fs::File::create(&token_file)
        .unwrap()
        .write_all(TOKEN.as_bytes())
        .unwrap();
    // Port 0 : le noyau attribue un port libre au bind et le relay
    // annonce l'adresse reelle sur stderr. L'ancien free_port()
    // (bind :0 puis drop) rendait le port au pool avant le bind du
    // relay : un test parallele le recuperait, bind agent impossible
    // (os error 10048), relay mort, "relay non demarre" apres 10 s
    // de poll aveugle (echec CI du 25 dec 2026, reproduit en local).
    let mut child = Command::new(env!("CARGO_BIN_EXE_eve-pty-relay"))
        .env("EVE_PTY_TOKEN_FILE", &token_file)
        .env("EVE_PTY_BROWSER_BIND", "127.0.0.1:0")
        .env("EVE_PTY_AGENT_BIND", "127.0.0.1:0")
        .env("EVE_PTY_IDLE_TIMEOUT_SECS", "30")
        .envs(extra.iter().copied())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("lancer le relay");
    let stderr = child.stderr.take().expect("stderr relay");
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines() {
            match line {
                // Apres la ligne de demarrage le recepteur est ferme :
                // continuer a drainer pour ne jamais bloquer le relay
                // sur un pipe stderr plein.
                Ok(line) => {
                    let _ = tx.send(line);
                }
                Err(_) => break,
            }
        }
    });
    // Attente active bornee sur la disponibilite reelle : la ligne
    // n'est emise qu'apres les deux binds, backlog deja en ecoute.
    // Sortie prematuree du relay = echec immediat avec son log,
    // plus 10 s de poll sur un processus deja mort.
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut log: Vec<String> = Vec::new();
    let (browser, agent) = loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "relay non demarre sous 10 s, log: {log:?}"
        );
        match rx.recv_timeout(remaining) {
            Ok(line) => {
                if let Some(addrs) = parse_relay_addrs(&line) {
                    break addrs;
                }
                log.push(line);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                panic!("relay non demarre sous 10 s, log: {log:?}")
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let status = child.wait().ok();
                panic!("relay termine avant demarrage ({status:?}), log: {log:?}")
            }
        }
    };
    Relay {
        child,
        browser,
        agent,
        _token_file: token_file,
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self._token_file);
    }
}

fn connect(addr: &str) -> Ws {
    let stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let (ws, _) = client(format!("ws://{addr}/").as_str(), stream).unwrap();
    ws
}

fn send(ws: &mut Ws, text: &str) {
    ws.send(Message::text(text.to_string())).unwrap();
    ws.flush().unwrap();
}

fn auth(ws: &mut Ws, role: &str, token: &str) {
    send(
        ws,
        &format!(r#"{{"type":"auth","role":"{role}","token":"{token}"}}"#),
    );
}

/// Lit la prochaine frame texte (ou le code de fermeture) sous 5 s.
fn next(ws: &mut Ws) -> Result<String, CloseCode> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(Instant::now() < deadline, "frame attendue non reçue");
        match ws.read() {
            Ok(Message::Text(t)) => return Ok(t.to_string()),
            Ok(Message::Close(Some(f))) => return Err(f.code),
            Ok(Message::Close(None)) => return Err(CloseCode::Normal),
            Ok(_) => continue,
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                continue
            }
            Err(e) => panic!("lecture WS: {e}"),
        }
    }
}

#[test]
fn browser_sans_agent_recoit_agent_offline() {
    let relay = start_relay();
    let mut browser = connect(&relay.browser);
    auth(&mut browser, "browser", TOKEN);
    assert_eq!(next(&mut browser).unwrap(), r#"{"type":"auth_ok"}"#);
    assert_eq!(
        next(&mut browser).unwrap(),
        r#"{"type":"error","error":"agent_offline"}"#
    );
    assert_eq!(next(&mut browser), Err(CloseCode::Normal));
}

#[test]
fn mauvais_token_fermeture_1008() {
    let relay = start_relay();
    let mut browser = connect(&relay.browser);
    auth(&mut browser, "browser", "mauvais");
    assert_eq!(next(&mut browser), Err(CloseCode::Policy));
}

#[test]
fn forward_valide_et_doublon_refuse() {
    let relay = start_relay();
    let mut agent = connect(&relay.agent);
    auth(&mut agent, "agent", TOKEN);
    assert_eq!(next(&mut agent).unwrap(), r#"{"type":"auth_ok"}"#);

    // Doublon agent refusé.
    let mut agent2 = connect(&relay.agent);
    auth(&mut agent2, "agent", TOKEN);
    assert_eq!(next(&mut agent2), Err(CloseCode::Policy));

    let mut browser = connect(&relay.browser);
    auth(&mut browser, "browser", TOKEN);
    assert_eq!(next(&mut browser).unwrap(), r#"{"type":"auth_ok"}"#);

    send(&mut browser, r#"{"type":"open","cols":80,"rows":24}"#);
    assert_eq!(
        next(&mut agent).unwrap(),
        r#"{"type":"open","cols":80,"rows":24}"#
    );

    send(&mut agent, r#"{"type":"output","data_b64":"aGVsbG8="}"#);
    assert_eq!(
        next(&mut browser).unwrap(),
        r#"{"type":"output","data_b64":"aGVsbG8="}"#
    );

    // Frame invalide du browser : fermeture 1008, rien relayé.
    send(&mut browser, r#"{"type":"open","cols":9999,"rows":24}"#);
    assert_eq!(next(&mut browser), Err(CloseCode::Policy));
}

#[test]
fn slowloris_handshake_ne_bloque_pas_les_autres() {
    // Régression : un client qui ne termine jamais son handshake ne doit
    // ni bloquer l'acceptation des suivants, ni rester connecté au-delà
    // de la deadline totale (400 ms ici via env de test).
    let relay = start_relay_env(&[("EVE_PTY_HANDSHAKE_TIMEOUT_MS", "400")]);
    let mut slow = TcpStream::connect(&relay.browser).unwrap();
    slow.set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    // Début de requête HTTP, jamais terminée (goutte-à-goutte).
    slow.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n").unwrap();

    // Pendant ce temps, un browser légitime passe (agent_offline attendu).
    let mut browser = connect(&relay.browser);
    auth(&mut browser, "browser", TOKEN);
    assert_eq!(next(&mut browser).unwrap(), r#"{"type":"auth_ok"}"#);
    assert_eq!(
        next(&mut browser).unwrap(),
        r#"{"type":"error","error":"agent_offline"}"#
    );

    // Le slowloris est coupé à la deadline totale malgré ses octets.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut buf = [0u8; 64];
    loop {
        match slow.read(&mut buf) {
            Ok(0) => break, // fermé par le relay
            Ok(_) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                let _ = slow.write_all(b"X");
                assert!(Instant::now() < deadline, "slowloris non coupé");
            }
            Err(_) => break, // reset = coupé aussi
        }
    }
}

#[test]
fn plafond_connexions_refuse_au_dela() {
    // 16 connexions pendantes (handshake jamais terminé) saturent le
    // plafond : la suivante est refusée, puis ça remarche après libération.
    let relay = start_relay_env(&[("EVE_PTY_HANDSHAKE_TIMEOUT_MS", "10000")]);
    let mut pending: Vec<TcpStream> = (0..16)
        .map(|_| TcpStream::connect(&relay.browser).unwrap())
        .collect();
    std::thread::sleep(Duration::from_millis(300));
    // 17e : handshake refusé/coupé par le relay.
    let stream = TcpStream::connect(&relay.browser).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    assert!(
        client(format!("ws://{}/", relay.browser).as_str(), stream).is_err(),
        "connexion au-delà du plafond acceptée"
    );
    // Libération : un browser légitime repasse.
    pending.clear();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let stream = TcpStream::connect(&relay.browser).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        if let Ok((mut ws, _)) = client(format!("ws://{}/", relay.browser).as_str(), stream) {
            auth(&mut ws, "browser", TOKEN);
            if next(&mut ws).as_deref() == Ok(r#"{"type":"auth_ok"}"#) {
                break;
            }
        }
        assert!(Instant::now() < deadline, "relay non libéré après plafond");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn backpressure_browser_en_pause_throttle_puis_reprend() {
    // Agent qui inonde, browser qui ne lit pas : le canal borné se
    // remplit et l'agent est throttlé (backpressure TCP), sans
    // fermeture ni file sans limite. Quand le browser reprend, le
    // drainage repart et Ctrl+C traverse toujours.
    let relay = start_relay();
    let mut agent = connect(&relay.agent);
    auth(&mut agent, "agent", TOKEN);
    assert_eq!(next(&mut agent).unwrap(), r#"{"type":"auth_ok"}"#);
    let mut browser = connect(&relay.browser);
    auth(&mut browser, "browser", TOKEN);
    assert_eq!(next(&mut browser).unwrap(), r#"{"type":"auth_ok"}"#);

    // Frames output valides ~56 Kio de texte, plafond très au-delà de
    // tout ce que les buffers (canal 256 + TCP) peuvent absorber.
    let frame = format!(
        r#"{{"type":"output","data_b64":"{}"}}"#,
        "QUFB".repeat(14_000)
    );
    let flood = spawn_flood_agent(agent, frame, 2_000);

    // Browser en pause : le compteur d'envoi agent doit se stabiliser
    // bien avant le plafond (producteur throttlé, pas session fermée).
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut last_sent = 0usize;
    let mut stable_since = Instant::now();
    loop {
        let sent = flood.sent.load(Ordering::SeqCst);
        if sent != last_sent {
            last_sent = sent;
            stable_since = Instant::now();
        }
        if sent > 0 && stable_since.elapsed() > Duration::from_millis(700) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "agent jamais throttlé : {sent} frames envoyées browser en pause"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        last_sent < 2_000,
        "toutes les frames absorbées sans borne : {last_sent}"
    );

    // Reprise du browser : drainage, puis Ctrl+C pendant que l'agent
    // inonde encore.
    let reader = spawn_browser_reader(browser);
    wait_received(&reader, 100);
    let received_before_ctrl = reader.received.load(Ordering::SeqCst);
    let _ = reader.ctrl_tx.send(());

    let (received, saw_exit, saw_close) = reader.handle.join().unwrap();
    let (sent, input_received) = flood.handle.join().unwrap();
    assert!(
        received_before_ctrl >= 100,
        "drainage non repris : {received_before_ctrl} frames reçues"
    );
    assert!(
        input_received,
        "Ctrl+C perdu après pause browser : {sent} envoyées, {received} reçues"
    );
    assert!(saw_exit, "exit agent non reçu par le browser");
    assert!(!saw_close, "session fermée par la backpressure");
}

/// Frame output de la taille d'un chunk PTY agent (8 Kio -> ~11 Kio base64).
fn output_frame_8k() -> String {
    format!(
        r#"{{"type":"output","data_b64":"{}"}}"#,
        "QUFB".repeat(2_730)
    )
}

const CTRL_C_FRAME: &str = r#"{"type":"input","data_b64":"Aw=="}"#;

struct FloodAgent {
    handle: std::thread::JoinHandle<(usize, bool)>,
    sent: Arc<AtomicUsize>,
}

/// Agent qui inonde le relay de frames output (comme `yes`) jusqu'à
/// recevoir le Ctrl+C du browser, puis envoie `exit`. Relit son socket
/// entre les salves pour capter l'input pendant le flood.
fn spawn_flood_agent(mut agent: Ws, frame: String, cap: usize) -> FloodAgent {
    let sent = Arc::new(AtomicUsize::new(0));
    let sent_counter = sent.clone();
    let handle = std::thread::spawn(move || {
        let _ = agent
            .get_ref()
            .set_read_timeout(Some(Duration::from_millis(1)));
        let deadline = Instant::now() + Duration::from_secs(25);
        let mut input_received = false;
        let mut n = 0usize;
        while n < cap && Instant::now() < deadline {
            if agent.send(Message::text(frame.clone())).is_err() || agent.flush().is_err() {
                break;
            }
            n += 1;
            sent_counter.store(n, Ordering::SeqCst);
            // Relire l'input entre les salves : c'est le Ctrl+C qui doit
            // traverser pendant que le flood est encore en cours.
            if n.is_multiple_of(64) {
                match agent.read() {
                    Ok(Message::Text(t)) if t.as_str() == CTRL_C_FRAME => {
                        input_received = true;
                        break;
                    }
                    Ok(Message::Close(_)) => break,
                    Ok(_) => {}
                    Err(tungstenite::Error::Io(e))
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) => {}
                    Err(_) => break,
                }
            }
        }
        if input_received {
            let _ = agent.send(Message::text(r#"{"type":"exit","code":130}"#.to_string()));
            let _ = agent.flush();
        }
        (n, input_received)
    });
    FloodAgent { handle, sent }
}

struct BrowserReader {
    handle: std::thread::JoinHandle<(usize, bool, bool)>,
    received: Arc<AtomicUsize>,
    done: Arc<AtomicBool>,
    ctrl_tx: mpsc::Sender<()>,
}

/// Browser qui lit activement (comme xterm) et envoie Ctrl+C quand le
/// test le lui demande, sans cesser de drainer la sortie.
fn spawn_browser_reader(mut browser: Ws) -> BrowserReader {
    let received = Arc::new(AtomicUsize::new(0));
    let done = Arc::new(AtomicBool::new(false));
    let (ctrl_tx, ctrl_rx) = mpsc::channel::<()>();
    let received_counter = received.clone();
    let done_flag = done.clone();
    let handle = std::thread::spawn(move || {
        let _ = browser
            .get_ref()
            .set_read_timeout(Some(Duration::from_millis(2)));
        let deadline = Instant::now() + Duration::from_secs(25);
        let mut count = 0usize;
        let mut saw_exit = false;
        let mut saw_close = false;
        let mut ctrl_sent = false;
        while Instant::now() < deadline {
            if !ctrl_sent && ctrl_rx.try_recv().is_ok() {
                ctrl_sent = true;
                if browser
                    .send(Message::text(CTRL_C_FRAME.to_string()))
                    .is_err()
                    || browser.flush().is_err()
                {
                    saw_close = true;
                    break;
                }
            }
            match browser.read() {
                Ok(Message::Text(t)) => {
                    if t.starts_with(r#"{"type":"output""#) {
                        count += 1;
                        received_counter.store(count, Ordering::SeqCst);
                    } else if t.starts_with(r#"{"type":"exit""#) {
                        saw_exit = true;
                        break;
                    } else if t.starts_with(r#"{"type":"error""#) {
                        saw_close = true;
                        break;
                    }
                }
                Ok(Message::Close(_)) => {
                    saw_close = true;
                    break;
                }
                Ok(_) => {}
                Err(tungstenite::Error::Io(e))
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(_) => {
                    saw_close = true;
                    break;
                }
            }
        }
        done_flag.store(true, Ordering::SeqCst);
        (count, saw_exit, saw_close)
    });
    BrowserReader {
        handle,
        received,
        done,
        ctrl_tx,
    }
}

/// Attend que le browser ait reçu `target` frames output (ou que son
/// lecteur se termine : fermeture, erreur, deadline).
fn wait_received(reader: &BrowserReader, target: usize) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while reader.received.load(Ordering::SeqCst) < target
        && !reader.done.load(Ordering::SeqCst)
        && Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn flood_agent_lecteur_actif_ctrl_c_transmis() {
    // Régression famine writer : `yes` côté agent, browser qui lit
    // activement. Le relay ne doit ni fermer la session (canal plein)
    // ni perdre le Ctrl+C envoyé pendant le flood.
    let relay = start_relay();
    let mut agent = connect(&relay.agent);
    auth(&mut agent, "agent", TOKEN);
    assert_eq!(next(&mut agent).unwrap(), r#"{"type":"auth_ok"}"#);
    let mut browser = connect(&relay.browser);
    auth(&mut browser, "browser", TOKEN);
    assert_eq!(next(&mut browser).unwrap(), r#"{"type":"auth_ok"}"#);

    let flood = spawn_flood_agent(agent, output_frame_8k(), 100_000);
    let reader = spawn_browser_reader(browser);

    // Flood bien engagé (>> ancien canal de 64) avant d'envoyer Ctrl+C.
    wait_received(&reader, 500);
    let received_before_ctrl = reader.received.load(Ordering::SeqCst);
    let _ = reader.ctrl_tx.send(());

    let (received, saw_exit, saw_close) = reader.handle.join().unwrap();
    let (sent, input_received) = flood.handle.join().unwrap();
    assert!(
        received_before_ctrl >= 500,
        "flood interrompu avant Ctrl+C : {received_before_ctrl} frames reçues, \
         {sent} envoyées, close={saw_close}"
    );
    assert!(
        input_received,
        "Ctrl+C perdu pendant le flood : {sent} frames envoyées, {received} reçues"
    );
    assert!(saw_exit, "exit agent non reçu par le browser");
    assert!(!saw_close, "session fermée par le relay pendant le flood");
    assert!(
        sent < 100_000,
        "l'agent a atteint le plafond sans recevoir Ctrl+C"
    );
}

#[test]
fn demarrages_paralleles_ports_distincts() {
    // Regression CI 25 dec 2026 : 16 demarrages simultanes ne doivent
    // ni collisionner sur un port (ancien free_port bind+drop, TOCTOU)
    // ni partager le fichier token. Tous les relays restent vivants
    // pendant la verification : 32 adresses distinctes, toutes joignables.
    // Plusieurs rounds : les drops entre rounds rouvrent la fenetre de
    // reutilisation des ports ephemeres qui a produit le bind 10048.
    for _round in 0..5 {
        let handles: Vec<_> = (0..16).map(|_| std::thread::spawn(start_relay)).collect();
        let relays: Vec<Relay> = handles
            .into_iter()
            .map(|h| h.join().expect("thread de demarrage relay"))
            .collect();
        let mut addrs: Vec<&str> = relays
            .iter()
            .flat_map(|r| [r.browser.as_str(), r.agent.as_str()])
            .collect();
        addrs.sort_unstable();
        addrs.dedup();
        assert_eq!(
            addrs.len(),
            32,
            "adresses relay en collision entre demarrages paralleles"
        );
        for relay in &relays {
            TcpStream::connect(&relay.browser).expect("browser joignable");
            TcpStream::connect(&relay.agent).expect("agent joignable");
        }
    }
}
