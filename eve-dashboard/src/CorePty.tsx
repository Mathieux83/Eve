/**
 * Shell PTY branché Eve Core shadow (étape 8, UI Jade).
 * Canal WSS `pty` sur la connexion monitor existante (connexion
 * contrôleur unique, sortie unicast directe vers xterm hors état
 * React), commandes pty.open/input/resize/close, rattachement par
 * session_id conservé localement (même shell + rejeu scrollback
 * après coupure/app fermée), état agent honnête (snapshot WSS +
 * GET /api/v1/pty à l'activation, aucun polling). Shadow étiqueté :
 * relay 8767/8768 conservé en fallback (onglet relay), v5 intacte
 * et jamais fermée, iPhone aucun accès PTY. Déconnecter = pty.close
 * (le shell se termine) ; une coupure sans déconnecter laisse la
 * session vivante côté agent pour rattachement.
 */
import { useCallback, useEffect, useRef, useState } from "react";
import { Plug, PlugZap, RotateCcw, Square } from "lucide-react";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import "@xterm/xterm/css/xterm.css";
import { ToneBadge } from "./components";
import type { Tone } from "./components";
import { ptyTermThemes, ptyTouchKeys } from "./PtyTerminal";
import type { PtyTheme } from "./PtyTerminal";
import {
	applyPtySnapshot,
	clampPtyDims,
	encodePtyInput,
	fetchPtySnapshot,
	getCorePtyState,
	isValidPtySessionId,
	newPtySessionId,
	sendCorePtyCommand,
	subscribeCorePty,
	subscribePtyOutput,
} from "./lib/eve-core-pty";
import type { CorePtyState, CorePtyTarget } from "./lib/eve-core-pty";

const SESSION_KEY = "eve-core-pty-session";
const TARGET_KEY = "eve-core-pty-target";

function storedTarget(): CorePtyTarget {
	try {
		return window.localStorage.getItem(TARGET_KEY) === "pc" ? "pc" : "vm";
	} catch {
		return "vm";
	}
}
function storedSessionId(target: CorePtyTarget): string | null {
	try {
		const id = window.localStorage.getItem(`${SESSION_KEY}-${target}`)
			?? (target === "vm" ? window.localStorage.getItem(SESSION_KEY) : null);
		return id && isValidPtySessionId(id) ? id : null;
	} catch {
		return null;
	}
}
function storeSessionId(id: string | null, target: CorePtyTarget): void {
	try {
		if (id) window.localStorage.setItem(`${SESSION_KEY}-${target}`, id);
		else window.localStorage.removeItem(`${SESSION_KEY}-${target}`);
	} catch {
		/* stockage indisponible : rattachement intra-session seulement */
	}
}

let commandSeq = 0;
const commandId = (kind: string) => `ptyui-${kind}-${Date.now()}-${++commandSeq}`;

export function CorePty({ theme, active }: { theme: PtyTheme; active: boolean }) {
	const [state, setState] = useState<CorePtyState>(() => getCorePtyState());
	useEffect(() => subscribeCorePty(setState), []);
	const [target, setTarget] = useState<CorePtyTarget>(() => storedTarget());
	const [sessionId, setSessionId] = useState<string | null>(() => storedSessionId(storedTarget()));
	const [attached, setAttached] = useState(false);
	const [connecting, setConnecting] = useState(false);
	const [notice, setNotice] = useState<string | null>(null);
	const [error, setError] = useState<string | null>(null);
	const hostRef = useRef<HTMLDivElement>(null);
	const termRef = useRef<Terminal | null>(null);
	const fitRef = useRef<FitAddon | null>(null);
	const sessionRef = useRef<string | null>(sessionId);
	const attachedRef = useRef(false);
	const lastSizeRef = useRef<{ cols: number; rows: number } | null>(null);
	sessionRef.current = sessionId;
	attachedRef.current = attached;

	const session = state.sessions.find((s) => s.session_id === sessionId) ?? null;
	const liveSessions = state.sessions.filter((s) => s.state !== "exited");
	const offline = !state.connected || state.subscribed === false;
	const agentOffline = state.agentOnline === false;
	const pcOffline = state.pcBridgeOnline === false;
	const executorOffline = target === "pc" ? pcOffline : agentOffline;

	const sendInput = useCallback((data: string) => {
		const id = sessionRef.current;
		if (!id || !attachedRef.current) return;
		// Entrée backend bornée à 32 Kio par commande : découper les collages.
		for (let i = 0; i < data.length; i += 8192) {
			sendCorePtyCommand(
				"pty.input",
				{ session_id: id, data_b64: encodePtyInput(data.slice(i, i + 8192)) },
				commandId("input"),
			);
		}
	}, []);

	const fitTerminal = useCallback((): { cols: number; rows: number } | null => {
		const term = termRef.current;
		const fit = fitRef.current;
		const host = hostRef.current;
		if (!term || !fit || !host || host.clientWidth === 0 || host.clientHeight === 0) return null;
		try {
			fit.fit();
		} catch {
			return null;
		}
		return clampPtyDims(term.cols, term.rows);
	}, []);

	const fitAndNotify = useCallback(() => {
		const size = fitTerminal();
		if (!size) return;
		const last = lastSizeRef.current;
		const id = sessionRef.current;
		if (attachedRef.current && id && (!last || last.cols !== size.cols || last.rows !== size.rows)) {
			lastSizeRef.current = size;
			sendCorePtyCommand(
				"pty.resize",
				{ session_id: id, cols: size.cols, rows: size.rows },
				commandId("resize"),
			);
		}
	}, [fitTerminal]);

	/* xterm créé une fois ; sortie unicast écrite directement. */
	useEffect(() => {
		const host = hostRef.current;
		if (!host) return;
		const term = new Terminal({
			cursorBlink: true,
			fontFamily: '"Cascadia Mono", Consolas, monospace',
			fontSize: 13,
			lineHeight: 1.25,
			scrollback: 5000,
			theme: ptyTermThemes[theme],
			allowProposedApi: true,
		});
		const fit = new FitAddon();
		term.loadAddon(fit);
		term.open(host);
		termRef.current = term;
		fitRef.current = fit;
		const dataSub = term.onData(sendInput);
		const observer = new ResizeObserver(() => fitAndNotify());
		observer.observe(host);
		const offOutput = subscribePtyOutput((chunk) => {
			if (chunk.session_id === sessionRef.current) term.write(chunk.bytes);
		});
		fitAndNotify();
		return () => {
			observer.disconnect();
			dataSub.dispose();
			offOutput();
			// Fermeture app/onglet : aucun pty.close ici, la session
			// survit côté agent (détachement contrôleur) pour rattachement.
			term.dispose();
			termRef.current = null;
			fitRef.current = null;
		};
		// eslint-disable-next-line react-hooks/exhaustive-deps
	}, []);

	useEffect(() => {
		if (termRef.current) termRef.current.options.theme = ptyTermThemes[theme];
	}, [theme]);

	/* Onglet ré-affiché : refit + snapshot API (agent/sessions frais). */
	useEffect(() => {
		if (!active) return;
		const raf = window.requestAnimationFrame(() => fitAndNotify());
		let cancelled = false;
		fetchPtySnapshot()
			.then((snap) => {
				if (!cancelled) applyPtySnapshot(snap);
			})
			.catch((e: unknown) => {
				// Hors ligne, la bannière Core suffit : pas d'erreur doublon.
				if (!cancelled && getCorePtyState().connected) {
					setError(e instanceof Error ? e.message : "Snapshot PTY Core illisible.");
				}
			});
		return () => {
			cancelled = true;
			window.cancelAnimationFrame(raf);
		};
	}, [active, fitAndNotify]);

	/* Session confirmée ouverte par le backend : contrôleur attaché. */
	useEffect(() => {
		if (!connecting || !session) return;
		if (session.state === "open") {
			setConnecting(false);
			setAttached(true);
			setError(null);
			setNotice(
				(state.lastReattached
					? `Session rattachée (même shell, pid ${session.pid ?? "?"}, scrollback rejoué).`
					: `Session Core ouverte (pid ${session.pid ?? "?"}).`)
					+ " Shadow : relay fallback conservé, v5 intacte.",
			);
			termRef.current?.focus();
			fitAndNotify();
		} else if (session.state === "exited") {
			setConnecting(false);
			setAttached(false);
			storeSessionId(null, target);
			setSessionId(null);
			setError(
				`Session terminée${session.exit_code !== null ? ` (code ${session.exit_code})` : ""}`
					+ `${session.exit_reason ? ` : ${session.exit_reason}` : ""}. Reconnecter ouvre un nouveau shell.`,
			);
		}
	}, [connecting, session, state.lastReattached, fitAndNotify]);

	/* Erreur backend pendant une ouverture : sortir de l'attente. */
	useEffect(() => {
		if (connecting && state.lastError) {
			setConnecting(false);
			setAttached(false);
			setError(state.lastError);
		}
	}, [connecting, state.lastError]);

	/* Coupure WSS : contrôleur détaché côté Core, session conservée. */
	useEffect(() => {
		if (!state.connected && attached) {
			setAttached(false);
			setNotice(
				"Connexion Core coupée : session conservée côté agent. "
					+ "Reconnecter rattache le même shell (scrollback rejoué).",
			);
		}
	}, [state.connected, attached]);

	const connect = useCallback(
		(wantedId?: string, wantedTarget?: CorePtyTarget) => {
			if (connecting || attached) return;
			const useTarget = wantedTarget ?? target;
			if (useTarget !== target) setTarget(useTarget);
			const id = wantedId ?? (useTarget === target ? sessionRef.current : storedSessionId(useTarget)) ?? newPtySessionId();
			setSessionId(id);
			sessionRef.current = id;
			storeSessionId(id, useTarget);
			setError(null);
			setNotice(null);
			setConnecting(true);
			termRef.current?.reset();
			const term = termRef.current;
			const size = fitTerminal() ?? clampPtyDims(term?.cols ?? 80, term?.rows ?? 24);
			lastSizeRef.current = size;
			const sent = sendCorePtyCommand(
				"pty.open",
				{ session_id: id, target: useTarget, cols: size.cols, rows: size.rows },
				commandId("open"),
			);
			if (!sent) {
				setConnecting(false);
				setError(
					"Transport Core indisponible (WSS fermé ou non provisionné) : "
						+ "PTY Core shadow hors ligne, relay fallback dans l'onglet voisin.",
				);
			}
		},
		[connecting, attached, fitTerminal, target],
	);

	const switchTarget = useCallback((next: CorePtyTarget) => {
		if (attached || connecting || next === target) return;
		setTarget(next);
		try { window.localStorage.setItem(TARGET_KEY, next); } catch { /* ignore */ }
		const id = storedSessionId(next);
		setSessionId(id);
		sessionRef.current = id;
		setError(null);
		setNotice(null);
		termRef.current?.reset();
	}, [attached, connecting, target]);

	const disconnect = useCallback(() => {
		const id = sessionRef.current;
		if (id) {
			sendCorePtyCommand("pty.close", { session_id: id }, commandId("close"));
		}
		setAttached(false);
		setConnecting(false);
		storeSessionId(null, target);
		setSessionId(null);
		sessionRef.current = null;
		lastSizeRef.current = null;
		setNotice("Session Core fermée (shell terminé). Relay fallback et v5 inchangés.");
		termRef.current?.write("\r\n[session Core fermée par toi]\r\n");
	}, []);

	const executorLabel = target === "pc"
		? state.pcBridgeOnline === null
			? "pont session PC inconnu (pas de snapshot)"
			: state.pcBridgeOnline
				? "pont session PC en ligne (ConPTY, aucune fenetre)"
				: "pont session PC hors ligne"
		: null;
	const agentLabel =
		state.agentOnline === null
			? "agent VM inconnu (pas de snapshot)"
			: state.agentOnline
				? `agent VM en ligne${state.agentClientId ? ` (${state.agentClientId})` : ""}`
				: "agent VM hors ligne";
	const statusLabel = attached
		? "Connecté (Core shadow)"
		: connecting
			? "Connexion…"
			: offline
				? "Core hors ligne"
				: agentOffline
					? "Agent hors ligne"
					: "Déconnecté";
	const statusTone: Tone = attached
		? "success"
		: connecting
			? "info"
			: offline || agentOffline
				? "error"
				: "neutral";
	const canConnect = !attached && !connecting && !offline && !executorOffline;

	return (
		<div className="pty">
			<p className="muted small vm-note">
				Shell PTY <strong>{target === "pc" ? "PowerShell reel sur ton PC via ConPTY (pont session, shadow)" : "reel sur ta VM via Eve Core (shadow)"}</strong> : canal{" "}
				<span className="mono">pty</span> du WSS Core, controleur unique, ce que tu tapes
				s'execute pour de vrai. {target === "pc" ? "Aucune fenetre visible sur le PC : le terminal vit ici, en arriere-plan cote pont." : "Le relay 8767/8768 reste le fallback (onglet Shell PTY relay)."} v5 intacte, aucun acces iPhone au PTY. Rien n'est ouvert tant
				que tu n'as pas clique Connecter.
			</p>
			<div className="vm-form-row" role="group" aria-label="Cible du terminal PTY">
				<button type="button" className={target === "vm" ? "btn btn-accent vm-btn" : "btn vm-btn"} disabled={attached || connecting} onClick={() => switchTarget("vm")} aria-pressed={target === "vm"}>Terminal VM</button>
				<button type="button" className={target === "pc" ? "btn btn-accent vm-btn" : "btn vm-btn"} disabled={attached || connecting} onClick={() => switchTarget("pc")} aria-pressed={target === "pc"}>Terminal PC (ConPTY)</button>
			</div>
			{state.subscribed === false && (
				<p className="alert alert-warning" role="alert">
					Canal pty refusé : scope pty:read absent pour ce client (provisionnement shadow
					requis, sans rotation de jeton). Le relay fallback reste utilisable.
				</p>
			)}
			{!state.connected && (
				<p className="alert alert-warning" role="alert">
					Eve Core hors ligne : PTY Core indisponible. Utilise l'onglet relay fallback en
					attendant ; une session déjà ouverte survit côté agent pour rattachement.
				</p>
			)}
			{state.connected && executorOffline && (
				<p className="alert alert-warning" role="alert">
					{target === "pc"
						? "Pont session PC hors ligne : aucun shell PC possible (heartbeat absent). Le terminal VM et le relay restent utilisables."
						: "Agent VM hors ligne : aucun nouveau shell Core possible. Relay 8767/8768 conserve en fallback dans l'onglet voisin."}
				</p>
			)}
			<div className="vm-form-row">
				{!attached && !connecting && (
					<button
						type="button"
						className="btn btn-accent vm-btn"
						disabled={!canConnect}
						onClick={() => connect()}
					>
						<Plug size={16} aria-hidden="true" />
						{sessionId ? "Reconnecter / rattacher (Core shadow)" : "Connecter (Core shadow)"}
					</button>
				)}
				{(attached || connecting) && (
					<button type="button" className="btn vm-btn vm-stop" onClick={disconnect}>
						<Square size={15} aria-hidden="true" />
						Déconnecter (fermer le shell)
					</button>
				)}
				{sessionId && !attached && !connecting && (
					<button
						type="button"
						className="btn vm-btn"
						disabled={!canConnect}
						onClick={() => connect(newPtySessionId())}
					>
						<RotateCcw size={15} aria-hidden="true" />
						Nouveau shell
					</button>
				)}
			</div>
			<p className="pty-status" role="status" aria-live="polite">
				<ToneBadge tone={statusTone}>{statusLabel}</ToneBadge>
				<span className="muted small">
					{executorLabel ?? agentLabel}
					{session
						? ` · session ${session.session_id} (${session.state}`
							+ `${session.pid !== null ? `, pid ${session.pid}` : ""}, ${session.cols}×${session.rows})`
						: sessionId
							? ` · session à rattacher ${sessionId}`
							: " · aucune session"}
					{state.relayFallback ? ` · relay fallback ${state.relayFallback}` : ""}
				</span>
				{attached && <PlugZap size={14} aria-hidden="true" className="pty-live" />}
			</p>
			{notice && <p className="muted small pty-help">{notice}</p>}
			{state.lastNotice && !notice && (
				<p className="muted small pty-help">{state.lastNotice}</p>
			)}
			{(error || state.lastError) && (
				<p className="alert alert-warning" role="alert">
					{error ?? state.lastError}
				</p>
			)}
			{liveSessions.length > 0 && (
				<ul className="rows" aria-label="Sessions PTY Core vivantes">
					{liveSessions.map((s) => (
						<li key={s.session_id} className="row">
							<span className="row-main">
								<strong className="mono">{s.session_id}</strong>
								<span className="muted">
									{s.state}
									{s.pid !== null ? ` · pid ${s.pid}` : ""} · {s.cols}×{s.rows} ·{" "}
									{s.controller_attached ? "contrôleur attaché" : "détachée (rattachable)"}
								</span>
							</span>
							{s.session_id !== sessionId && (
								<button
									type="button"
									className="btn vm-btn"
									disabled={attached || connecting || offline || s.controller_attached || (s.target === "pc" ? pcOffline : agentOffline)}
									onClick={() => connect(s.session_id, s.target === "pc" ? "pc" : "vm")}
								>
									Rattacher
								</button>
							)}
						</li>
					))}
				</ul>
			)}
			<div
				ref={hostRef}
				className="pty-host"
				role="application"
				aria-label={target === "pc" ? "Terminal PowerShell PC ConPTY Eve Core shadow, sans fenetre visible. Clique puis tape tes commandes." : "Terminal shell PTY Eve Core shadow. Clique puis tape tes commandes ; Ctrl+C, Ctrl+Z et Ctrl+L sont envoyés au shell VM."}
				onClick={() => termRef.current?.focus()}
			/>
			<div className="pty-keys" role="group" aria-label="Touches tactiles du terminal Core">
				{ptyTouchKeys.map((k) => (
					<button
						key={k.label}
						type="button"
						className="chip mono pty-key"
						aria-label={k.aria}
						disabled={!attached}
						onMouseDown={(e) => e.preventDefault()}
						onClick={() => {
							sendInput(k.seq);
							termRef.current?.focus();
						}}
					>
						{k.label}
					</button>
				))}
			</div>
			<p className="muted small pty-help">
				Déconnecter ferme le shell (pty.close). Fermer l'app ou perdre le WSS détache
				seulement le contrôleur : la session reste vivante côté agent (idle détaché borné)
				et « Reconnecter / rattacher » rouvre le même shell avec rejeu du scrollback, sans
				second shell. Un seul contrôleur à la fois : une autre connexion attachée = refus
				typé single_controller.
			</p>
		</div>
	);
}
