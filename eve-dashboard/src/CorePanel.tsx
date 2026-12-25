/**
 * Section Panneau Eve branchée Eve Core shadow (étape 6, UI Jade).
 * Liste/lecture/écriture des 7 fichiers de configuration via l'API Core
 * (agent VM exécutant), canal WSS panel pour snapshot/événements.
 * Garde-fous UI : diff montré avant toute écriture, confirmation
 * explicite séparée, CAS base_sha256 (conflit 409 = recharge + diff,
 * brouillon jamais perdu en silence), backup .bak + journal retournés,
 * état offline honnête, write-queue v5 fallback étiquetée conservée.
 * Shadow uniquement : la prod v5 n'est ni remplacée ni fermée.
 */
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Panel, ToneBadge } from "./components";
import type { Tone } from "./components";
import {
	PanelApiError,
	diffPanelContent,
	fetchPanelFile,
	fetchPanelFiles,
	formatPanelBytes,
	getCorePanelState,
	newPanelCommandId,
	shortSha,
	subscribeCorePanel,
	validatePanelContent,
	writePanelFile,
} from "./lib/eve-core-panel";
import type {
	CorePanelState,
	PanelFileContent,
	PanelFileMeta,
	PanelWriteResult,
} from "./lib/eve-core-panel";

type Phase = "edit" | "diff" | "conflict";

interface DiffBase { content: string; sha256: string; label: string }

export function CorePanel({ query, toast, readOnly = false }: { query: string; toast: (m: string) => void; readOnly?: boolean }) {
	const [panel, setPanel] = useState<CorePanelState>(() => getCorePanelState());
	useEffect(() => subscribeCorePanel(setPanel), []);
	const [apiFiles, setApiFiles] = useState<PanelFileMeta[] | null>(null);
	const [listError, setListError] = useState<string | null>(null);
	const [listLoading, setListLoading] = useState(false);
	const [selected, setSelected] = useState<string | null>(null);
	const [loaded, setLoaded] = useState<PanelFileContent | null>(null);
	const [draft, setDraft] = useState("");
	const [phase, setPhase] = useState<Phase>("edit");
	const [diffBase, setDiffBase] = useState<DiffBase | null>(null);
	const [conflictCurrent, setConflictCurrent] = useState<PanelFileContent | null>(null);
	const [notice, setNotice] = useState<string | null>(null);
	const [error, setError] = useState<string | null>(null);
	const [busy, setBusy] = useState(false);
	const [lastWrite, setLastWrite] = useState<PanelWriteResult | null>(null);
	const [externalSha, setExternalSha] = useState<string | null>(null);
	const [confirmClose, setConfirmClose] = useState(false);
	const commandIdRef = useRef<string | null>(null);
	const ownWriteShaRef = useRef<string | null>(null);
	const fetchedForRef = useRef<string>("");

	const files = apiFiles ?? panel.files;
	const dirty = loaded !== null && draft !== loaded.content;
	const agentOnline = panel.agentOnline
		?? (apiFiles ? true : listError?.includes("panel_agent_offline") ? false : null);
	const offline = !panel.connected || agentOnline === false;

	const refreshList = useCallback(async () => {
		setListLoading(true);
		try {
			const list = await fetchPanelFiles();
			setApiFiles(list);
			setListError(null);
		} catch (e) {
			setListError(e instanceof PanelApiError ? `${e.code} : ${e.message}` : "Liste panneau illisible.");
		} finally {
			setListLoading(false);
		}
	}, []);

	// Liste réelle dès que la connexion Core est là (snapshot WSS donne
	// l'allowlist + agent_online, l'API donne hash/taille par fichier).
	useEffect(() => {
				{readOnly && <p className="muted small">Lecture seule iPhone : liste et contenu si le canal panel est accorde par Core, aucune ecriture.</p>}
		if (!panel.connected || panel.subscribed === false) return;
		const key = `${panel.connected}:${panel.subscribed}:${panel.agentOnline}`;
		if (fetchedForRef.current === key) return;
		fetchedForRef.current = key;
		void refreshList();
	}, [panel.connected, panel.subscribed, panel.agentOnline, refreshList]);

	const openFile = useCallback(async (pathKey: string, keepDraft = false) => {
		setBusy(true);
		setError(null);
		try {
			const file = await fetchPanelFile(pathKey);
			setSelected(pathKey);
			setLoaded(file);
			if (!keepDraft) setDraft(file.content);
			setPhase("edit");
			setDiffBase(null);
			setConflictCurrent(null);
			setExternalSha(null);
			commandIdRef.current = null;
			return file;
		} catch (e) {
			setError(e instanceof PanelApiError ? `${e.code} : ${e.message}` : "Lecture panneau échouée.");
			return null;
		} finally {
			setBusy(false);
		}
	}, []);

	// Point 3.3 : fermeture de l'éditeur, garde brouillon avec
	// confirmation explicite, retour du focus au bouton d'ouverture.
	const closeEditor = () => {
		const pathKey = loaded?.path_key;
		setLoaded(null);
		setSelected(null);
		setDraft("");
		setPhase("edit");
		setDiffBase(null);
		setConflictCurrent(null);
		setExternalSha(null);
		setConfirmClose(false);
		commandIdRef.current = null;
		if (pathKey) {
			window.requestAnimationFrame(() => {
				document
					.querySelector<HTMLButtonElement>(`[data-testid='core-panel-open-${pathKey}']`)
					?.focus();
			});
		}
	};
	const requestClose = () => {
		if (dirty) setConfirmClose(true);
		else closeEditor();
	};

	const requestOpen = (pathKey: string) => {
		if (dirty && pathKey !== selected) {
			setNotice("Modifications non écrites sur le fichier ouvert : écris-les (diff + confirmation) ou annule-les avant de changer de fichier. Rien n'est perdu.");
			return;
		}
		setNotice(null);
		void openFile(pathKey);
	};

	// Événement WSS : fichier ouvert modifié ailleurs.
	useEffect(() => {
		const event = panel.lastEvent;
		if (!event || event.type !== "file_changed" || !loaded) return;
		if (event.path_key !== loaded.path_key || !event.new_sha256) return;
		if (event.new_sha256 === loaded.sha256 || event.new_sha256 === ownWriteShaRef.current) return;
		if (draft === loaded.content) {
			setNotice(`${loaded.file_name} modifié ailleurs (sha ${shortSha(event.new_sha256)}) : contenu rechargé automatiquement, aucune modification locale à perdre.`);
			void openFile(loaded.path_key);
			void refreshList();
		} else {
			setExternalSha(event.new_sha256);
		}
		// eslint-disable-next-line react-hooks/exhaustive-deps
	}, [panel.lastEvent]);

	const validation = dirty ? validatePanelContent(draft) : null;
	const diff = useMemo(() => {
		if (phase === "diff" && diffBase) return diffPanelContent(diffBase.content, draft);
		if (phase === "conflict" && conflictCurrent) return diffPanelContent(conflictCurrent.content, draft);
		return null;
	}, [phase, diffBase, conflictCurrent, draft]);

	const showDiff = () => {
		if (!loaded?.sha256) return;
		setDiffBase({ content: loaded.content, sha256: loaded.sha256, label: "contenu lu (base CAS)" });
		commandIdRef.current = newPanelCommandId();
		setPhase("diff");
		setError(null);
	};

	const confirmWrite = async () => {
		if (!loaded || !diffBase || offline) return;
		setBusy(true);
		setError(null);
		try {
			const result = await writePanelFile(
				loaded.path_key, draft, diffBase.sha256,
				commandIdRef.current ?? newPanelCommandId(),
			);
			ownWriteShaRef.current = result.new_sha256;
			setLastWrite(result);
			commandIdRef.current = null;
			toast(`Panneau shadow : ${loaded.file_name} écrit, backup ${result.backup_name ?? "aucun"}.`);
			await openFile(loaded.path_key);
			await refreshList();
			setNotice(`Écriture shadow confirmée par l'agent VM. Backup : ${result.backup_name ?? "aucun (fichier créé)"} · Journal : eve-file-writes.jsonl · Nouveau sha : ${shortSha(result.new_sha256)} · ${formatPanelBytes(result.size)}${result.replayed ? " · rejoué (idempotence, aucune réécriture)" : ""}.`);
		} catch (e) {
			if (e instanceof PanelApiError && e.status === 409) {
				// Conflit CAS : rien n'a été écrit. Recharge + diff, brouillon gardé.
				try {
					const current = await fetchPanelFile(loaded.path_key);
					setConflictCurrent(current);
					setPhase("conflict");
					setError(`Conflit CAS 409 (${e.code}) : ${loaded.file_name} a changé depuis la lecture, rien n'a été écrit. Contenu actuel rechargé ci-dessous, ton brouillon est conservé : compare le diff puis choisis.`);
					await refreshList();
				} catch {
					setError(`Conflit CAS 409 (${e.code}) et recharge impossible : brouillon conservé à l'écran, réessaie la lecture.`);
				}
			} else {
				setError(e instanceof PanelApiError ? `${e.code} : ${e.message}` : "Écriture panneau échouée.");
			}
		} finally {
			setBusy(false);
		}
	};

	const agentBadge: { tone: Tone; label: string } = agentOnline === true
		? { tone: "success", label: "Agent VM en ligne" }
		: agentOnline === false
			? { tone: "error", label: "Agent VM hors ligne" }
			: { tone: "neutral", label: "Agent VM : état inconnu" };
	const shownFiles = files.filter((f) =>
		!query || `${f.file_name} ${f.display_path} ${f.path_key}`.toLowerCase().includes(query.toLowerCase()));

	return (
		<div className='stack' data-testid='core-panel'>
			<Panel
				title='Panneau Eve — fichiers de configuration (Core shadow)'
				action={(
					<button type='button' className='btn panel-action' data-testid='core-panel-refresh'
						onClick={() => void refreshList()} disabled={listLoading}>
						{listLoading ? "Lecture…" : "Relire la liste"}
					</button>
				)}
			>
				<div className='core-panel-badges'>
					<ToneBadge tone='info'>Core shadow — pas la prod v5</ToneBadge>
					<span data-testid='core-panel-agent'><ToneBadge tone={agentBadge.tone}>{agentBadge.label}</ToneBadge></span>
					<ToneBadge tone={panel.connected ? "success" : "error"}>
						{panel.connected ? "Core connecté (WSS panel)" : "Core déconnecté"}
					</ToneBadge>
					<ToneBadge tone='warning'>write-queue v5 : fallback conservé</ToneBadge>
				</div>
				<p className='muted small'>
					7 fichiers exacts de l'allowlist, lus/écrits par l'agent VM via Eve Core shadow.
					Écriture seulement après diff montré + confirmation, CAS sur le sha lu,
					backup .bak daté et journal eve-file-writes.jsonl côté VM, UTF-8 explicite.
					Le retrait de la write-queue v5 attend une preuve complète et le go de Mathieux.
				</p>
				{panel.subscribed === false && (
					<p className='alert' role='alert'>
						Canal panel non accorde par Eve Core (scopes de cet appareil) : lecture panneau indisponible, aucune donnee inventee.
						{panel.lastError ? ` (${panel.lastError})` : ""}. Provisionnement shadow requis, aucune donnée inventée.
					</p>
				)}
				{offline && panel.subscribed !== false && (
					<p className='alert' role='alert' data-testid='core-panel-offline'>
						{!panel.connected
							? "Déconnecté d'Eve Core : liste et contenu affichés peuvent être périmés, écriture désactivée."
							: "Agent VM hors ligne : lecture/écriture panneau indisponibles (503), écriture désactivée. La write-queue v5 reste le fallback."}
					</p>
				)}
				{listError && <p className='alert' role='alert'>Liste panneau : {listError}</p>}
				{panel.lastEvent && (
					<p className='muted small' data-testid='core-panel-last-event'>
						Dernier événement WSS : panel.{panel.lastEvent.type} · {panel.lastEvent.path_key}
						{panel.lastEvent.new_sha256 ? ` · nouveau sha ${shortSha(panel.lastEvent.new_sha256)}` : ""}
						{panel.lastEvent.current_sha256 ? ` · sha actuel ${shortSha(panel.lastEvent.current_sha256)}` : ""}
						{panel.lastEvent.backup_name ? ` · backup ${panel.lastEvent.backup_name}` : ""}
					</p>
				)}
				<ul className='rows'>
					{shownFiles.map((f) => (
						<li key={f.path_key} className='row' data-testid={`core-panel-file-${f.path_key}`}>
							<span className='row-main'>
								<strong className='mono'>{f.file_name}</strong>
								<span className='muted small mono'>
									{f.display_path} · {formatPanelBytes(f.size)} · sha{" "}
									<span title={f.sha256 ?? undefined}>{shortSha(f.sha256)}</span>
									{f.exists === false ? " · absent sur la VM" : ""}
									{f.error ? ` · erreur ${f.error}` : ""}
								</span>
							</span>
							{selected === f.path_key && <ToneBadge tone='info'>ouvert</ToneBadge>}
							<button type='button' className='btn btn-ghost panel-action'
								data-testid={`core-panel-open-${f.path_key}`}
								aria-pressed={selected === f.path_key}
								onClick={() => requestOpen(f.path_key)} disabled={busy}>
								{selected === f.path_key ? "Relire" : "Ouvrir"}
							</button>
						</li>
					))}
				</ul>
				{!shownFiles.length && <p className='muted'>Aucun fichier de l'allowlist ne correspond à la recherche.</p>}
			</Panel>

			{notice && <p className='alert alert-info' role='status' data-testid='core-panel-notice'>{notice}</p>}
			{error && <p className='alert' role='alert' data-testid='core-panel-error'>{error}</p>}
			{externalSha && loaded && (
				<p className='alert' role='alert' data-testid='core-panel-external'>
					{loaded.file_name} a été modifié ailleurs (sha {shortSha(externalSha)}) pendant ton édition.
					Ton brouillon n'est pas écrasé : l'écriture partira en conflit CAS 409, ou recharge le fichier pour repartir du contenu actuel.
				</p>
			)}
			{lastWrite && (
				<p className='muted small' data-testid='core-panel-result'>
					Dernière écriture shadow : {lastWrite.path_key} · backup {lastWrite.backup_name ?? "aucun"}
					{" "}· journal eve-file-writes.jsonl · sha {shortSha(lastWrite.base_sha256)} → {shortSha(lastWrite.new_sha256)}
					{" "}· {formatPanelBytes(lastWrite.size)}{lastWrite.replayed ? " · rejouée sans réécriture" : ""}
				</p>
			)}

			{loaded && (
				<Panel title={`${loaded.file_name} — ${loaded.display_path}`}>
					<p className='muted small'>
						Base CAS sha <span className='mono' title={loaded.sha256 ?? undefined}>{shortSha(loaded.sha256)}</span>
						{" "}· {formatPanelBytes(loaded.size)} · UTF-8
						{dirty ? " · modifications non écrites" : " · aucun changement local"}
					</p>
					<label className='sr-only' htmlFor='core-panel-editor'>Contenu de {loaded.file_name}</label>
					<textarea
						id='core-panel-editor'
						data-testid='core-panel-editor'
						className='core-panel-editor mono'
						value={draft}
						readOnly={readOnly}
						spellCheck={false}
						rows={24}
						onChange={(e) => {
							setDraft(e.target.value);
							if (phase === "diff") setPhase("edit");
							commandIdRef.current = null;
						}}
					/>
					{validation && <p className='alert' role='alert'>{validation}</p>}
					<div className='core-panel-actions'>
						<button type='button' className='btn' data-testid='core-panel-reload'
							onClick={() => void openFile(loaded.path_key)} disabled={busy}>
							Recharger (abandonne le brouillon)
						</button>
						<button type='button' className='btn' data-testid='core-panel-discard'
							onClick={() => { setDraft(loaded.content); setPhase("edit"); setConflictCurrent(null); setError(null); }}
							disabled={readOnly || !dirty || busy}>
							Annuler mes modifications
						</button>
						<button type='button' className='btn btn-accent' data-testid='core-panel-diff-btn'
							onClick={showDiff} disabled={readOnly || !dirty || Boolean(validation) || busy}>
							Voir le diff avant écriture
						</button>
						<button type='button' className='btn' data-testid='core-panel-close'
							onClick={requestClose} disabled={busy}>
							Fermer
						</button>
					</div>
					{confirmClose && (
						<div className='alert' role='alert' data-testid='core-panel-close-guard'>
							<p>
								Modifications non écrites sur {loaded.file_name} : fermer
								maintenant perdra le brouillon. Écris-le (diff + confirmation)
								ou confirme la fermeture.
							</p>
							<div className='core-panel-actions'>
								<button type='button' className='btn' onClick={() => setConfirmClose(false)}>
									Garder le brouillon
								</button>
								<button type='button' className='btn btn-accent' data-testid='core-panel-close-confirm'
									onClick={closeEditor}>
									Fermer et perdre le brouillon
								</button>
							</div>
						</div>
					)}

					{diff && phase !== "edit" && (
						<div data-testid={phase === "conflict" ? "core-panel-conflict" : "core-panel-diff"}>
							<h3>
								{phase === "conflict"
									? "Conflit CAS — diff contenu actuel rechargé → ton brouillon"
									: `Diff ${diffBase?.label ?? ""} → brouillon`}
								{" "}(+{diff.added} / −{diff.removed} ligne(s))
							</h3>
							<div className='core-panel-diff mono' role='region'
								aria-label={`Diff de ${loaded.file_name}, ${diff.added} ajouts, ${diff.removed} suppressions`}>
								{diff.rows.map((row, i) => (
									<div key={i} className={`core-panel-diff-row core-panel-diff-${row.kind}`}>
										<span className='core-panel-diff-sign' aria-hidden='true'>
											{row.kind === "add" ? "+" : row.kind === "del" ? "−" : " "}
										</span>
										<span>{row.text || " "}</span>
									</div>
								))}
							</div>
							{phase === "diff" && (
								<>
									<p className='muted small'>
										Confirmation séparée : l'écriture part en shadow via l'agent VM,
										backup .bak daté avant écriture, journal eve-file-writes.jsonl,
										refus 409 si le fichier a changé depuis la lecture (base sha {shortSha(diffBase?.sha256 ?? null)}).
									</p>
									<div className='core-panel-actions'>
										<button type='button' className='btn' onClick={() => setPhase("edit")} disabled={busy}>
											Retour à l'édition
										</button>
										<button type='button' className='btn btn-accent' data-testid='core-panel-confirm'
											onClick={() => void confirmWrite()} disabled={readOnly || busy || offline}>
											{busy ? "Écriture…" : "Confirmer l'écriture (shadow)"}
										</button>
									</div>
									{offline && <p className='muted small'>Écriture désactivée hors ligne : reconnecte Core / l'agent VM puis reconfirme.</p>}
								</>
							)}
							{phase === "conflict" && conflictCurrent && (
								<div className='core-panel-actions'>
									<button type='button' className='btn' data-testid='core-panel-conflict-discard'
										onClick={() => {
											setLoaded(conflictCurrent);
											setDraft(conflictCurrent.content);
											setConflictCurrent(null);
											setPhase("edit");
											setError(null);
											setNotice("Brouillon abandonné, contenu actuel chargé.");
										}} disabled={busy}>
										Repartir du contenu actuel (abandonner mon brouillon)
									</button>
									<button type='button' className='btn btn-accent' data-testid='core-panel-conflict-rebase'
										onClick={() => {
											if (!conflictCurrent.sha256) return;
											setLoaded(conflictCurrent);
											setDiffBase({ content: conflictCurrent.content, sha256: conflictCurrent.sha256, label: "contenu actuel rechargé après conflit" });
											setConflictCurrent(null);
											commandIdRef.current = newPanelCommandId();
											setPhase("diff");
											setError(null);
										}} disabled={busy}>
										Écrire mon brouillon sur la nouvelle base (diff + confirmation)
									</button>
								</div>
							)}
						</div>
					)}
				</Panel>
			)}
		</div>
	);
}
