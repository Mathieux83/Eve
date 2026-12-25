/**
 * Fichiers source déclarés des plans (point 4.2, UI Jade) : liste
 * allowlist EVE_CORE_PLANS_FILES, lecture et édition depuis la section
 * Plans. Même discipline que le Panneau Eve : diff montré avant
 * écriture, confirmation explicite séparée, CAS base_sha256 (conflit
 * 409 = recharge + diff, brouillon conservé), garde brouillon à la
 * fermeture/changement de fichier avec retour du focus, backup .bak
 * daté + journal retournés par Core, réimport de l'arbre après écriture.
 */
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Panel, ToneBadge } from "./components";
import {
	fetchPlanSourceFile,
	fetchPlanSourceFiles,
	writePlanSourceFile,
	type PlanSourceContent,
	type PlanSourceFile,
	type PlanSourceWriteResult,
} from "./lib/eve-core-plans";
import {
	PanelApiError,
	diffPanelContent,
	formatPanelBytes,
	newPanelCommandId,
	shortSha,
	validatePanelContent,
} from "./lib/eve-core-panel";

type Phase = "edit" | "diff" | "conflict";
interface DiffBase { content: string; sha256: string; label: string }

export function PlanSourcePanel({ openKey, openNonce, onFiles }: {
	openKey: string | null;
	openNonce: number;
	onFiles: (files: PlanSourceFile[]) => void;
}) {
	const [files, setFiles] = useState<PlanSourceFile[] | null>(null);
	const [listError, setListError] = useState<string | null>(null);
	const [loaded, setLoaded] = useState<PlanSourceContent | null>(null);
	const [draft, setDraft] = useState("");
	const [phase, setPhase] = useState<Phase>("edit");
	const [diffBase, setDiffBase] = useState<DiffBase | null>(null);
	const [conflictCurrent, setConflictCurrent] = useState<PlanSourceContent | null>(null);
	const [notice, setNotice] = useState<string | null>(null);
	const [error, setError] = useState<string | null>(null);
	const [busy, setBusy] = useState(false);
	const [lastWrite, setLastWrite] = useState<PlanSourceWriteResult | null>(null);
	const [confirmClose, setConfirmClose] = useState(false);
	const commandIdRef = useRef<string | null>(null);
	const dirty = loaded !== null && draft !== loaded.content;

	const refreshList = useCallback(async () => {
		try {
			const list = await fetchPlanSourceFiles();
			setFiles(list);
			onFiles(list);
			setListError(null);
		} catch (e) {
			setListError(e instanceof PanelApiError ? `${e.code} : ${e.message}` : "Liste source illisible.");
		}
	}, [onFiles]);
	useEffect(() => { void refreshList(); }, [refreshList]);

	const openFile = useCallback(async (key: string) => {
		setBusy(true);
		setError(null);
		try {
			const file = await fetchPlanSourceFile(key);
			setLoaded(file);
			setDraft(file.content);
			setPhase("edit");
			setDiffBase(null);
			setConflictCurrent(null);
			commandIdRef.current = null;
		} catch (e) {
			setError(e instanceof PanelApiError ? `${e.code} : ${e.message}` : "Lecture source échouée.");
		} finally {
			setBusy(false);
		}
	}, []);

	const requestOpen = useCallback((key: string) => {
		if (dirty && loaded && key !== loaded.source_key) {
			setNotice("Modifications non écrites sur le fichier source ouvert : écris-les (diff + confirmation) ou annule-les avant de changer de fichier. Rien n'est perdu.");
			return;
		}
		setNotice(null);
		void openFile(key);
	}, [dirty, loaded, openFile]);

	// Ouverture demandée depuis le détail d'un plan (bouton Source).
	const handledNonce = useRef(0);
	useEffect(() => {
		if (!openKey || openNonce === handledNonce.current) return;
		handledNonce.current = openNonce;
		requestOpen(openKey);
	}, [openKey, openNonce, requestOpen]);

	const closeEditor = () => {
		const key = loaded?.source_key;
		setLoaded(null);
		setDraft("");
		setPhase("edit");
		setDiffBase(null);
		setConflictCurrent(null);
		setConfirmClose(false);
		commandIdRef.current = null;
		if (key) {
			window.requestAnimationFrame(() => {
				document.querySelector<HTMLButtonElement>(
					`[data-testid='plan-source-open-${key}']`)?.focus();
			});
		}
	};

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
		if (!loaded || !diffBase) return;
		setBusy(true);
		setError(null);
		try {
			const result = await writePlanSourceFile(
				loaded.source_key, draft, diffBase.sha256,
				commandIdRef.current ?? newPanelCommandId());
			setLastWrite(result);
			commandIdRef.current = null;
			await openFile(loaded.source_key);
			await refreshList();
			setNotice(`Écriture confirmée par Eve Core. Backup : ${result.backup_name ?? "aucun (fichier créé)"} · Journal : plans-source-writes.jsonl · Nouveau sha : ${shortSha(result.new_sha256)} · ${formatPanelBytes(result.size)}${result.replayed ? " · rejoué (idempotence, aucune réécriture)" : ""}. Arbre des plans réimporté depuis le fichier.`);
		} catch (e) {
			if (e instanceof PanelApiError && e.status === 409) {
				try {
					const current = await fetchPlanSourceFile(loaded.source_key);
					setConflictCurrent(current);
					setPhase("conflict");
					setError(`Conflit CAS 409 (${e.code}) : ${loaded.file_name} a changé depuis la lecture, rien n'a été écrit. Contenu actuel rechargé ci-dessous, ton brouillon est conservé : compare le diff puis choisis.`);
					await refreshList();
				} catch {
					setError(`Conflit CAS 409 (${e.code}) et recharge impossible : brouillon conservé à l'écran, réessaie la lecture.`);
				}
			} else {
				setError(e instanceof PanelApiError ? `${e.code} : ${e.message}` : "Écriture source échouée.");
			}
		} finally {
			setBusy(false);
		}
	};

	return (
		<div className="stack" data-testid="plan-source">
			<Panel
				title="Fichiers source déclarés des plans"
				action={(
					<button type="button" className="btn panel-action" data-testid="plan-source-refresh"
						onClick={() => void refreshList()} disabled={busy}>
						Relire la liste
					</button>
				)}
			>
				<p className="muted small">
					Allowlist exacte EVE_CORE_PLANS_FILES (aucun chemin libre) : voir et modifier
					le fichier source déclaré d'un plan, écriture seulement après diff montré +
					confirmation, CAS sur le sha lu, backup .bak daté et journal côté Core,
					arbre réimporté après écriture.
				</p>
				{listError && (
					<p className="alert" role="alert" data-testid="plan-source-list-error">
						Liste source : {listError} Aucun fichier inventé : vérifie le provisionnement
						dashboard-pc (panel:read/panel:write) et EVE_CORE_PLANS_FILES.
					</p>
				)}
				{files !== null && files.length === 0 && !listError && (
					<p className="muted" data-testid="plan-source-empty">
						Aucun fichier source déclaré (EVE_CORE_PLANS_FILES vide côté Core) :
						les plans affichés n'ont pas de source éditable ici.
					</p>
				)}
				<ul className="rows">
					{(files ?? []).map((f) => (
						<li key={f.source_key} className="row" data-testid={`plan-source-file-${f.source_key}`}>
							<span className="row-main">
								<strong className="mono">{f.file_name}</strong>
								<span className="muted small mono">
									{f.display_path}
									{f.project_id ? ` · projet ${f.project_id}` : ""}
									{" · "}{formatPanelBytes(f.size)} · sha{" "}
									<span title={f.sha256 ?? undefined}>{shortSha(f.sha256)}</span>
									{f.exists === false ? " · absent sur le PC" : ""}
									{f.error ? ` · erreur ${f.error}` : ""}
								</span>
							</span>
							{loaded?.source_key === f.source_key && <ToneBadge tone="info">ouvert</ToneBadge>}
							<button type="button" className="btn btn-ghost panel-action"
								data-testid={`plan-source-open-${f.source_key}`}
								aria-pressed={loaded?.source_key === f.source_key}
								onClick={() => requestOpen(f.source_key)} disabled={busy}>
								{loaded?.source_key === f.source_key ? "Relire" : "Voir / modifier"}
							</button>
						</li>
					))}
				</ul>
			</Panel>

			{notice && <p className="alert alert-info" role="status" data-testid="plan-source-notice">{notice}</p>}
			{error && <p className="alert" role="alert" data-testid="plan-source-error">{error}</p>}
			{lastWrite && (
				<p className="muted small" data-testid="plan-source-result">
					Dernière écriture source : {lastWrite.file_name} · backup {lastWrite.backup_name ?? "aucun"}
					{" "}· journal plans-source-writes.jsonl · sha {shortSha(lastWrite.base_sha256)} → {shortSha(lastWrite.new_sha256)}
					{" "}· {formatPanelBytes(lastWrite.size)}{lastWrite.replayed ? " · rejouée sans réécriture" : ""}
				</p>
			)}
			{loaded && (
				<Panel title={`${loaded.file_name} — ${loaded.display_path}`}>
					<p className="muted small">
						Base CAS sha <span className="mono" title={loaded.sha256 ?? undefined}>{shortSha(loaded.sha256)}</span>
						{" "}· {formatPanelBytes(loaded.size)} · UTF-8
						{dirty ? " · modifications non écrites" : " · aucun changement local"}
					</p>
					<label className="sr-only" htmlFor="plan-source-editor">Contenu de {loaded.file_name}</label>
					<textarea
						id="plan-source-editor"
						data-testid="plan-source-editor"
						className="core-panel-editor mono"
						value={draft}
						spellCheck={false}
						rows={24}
						onChange={(e) => {
							setDraft(e.target.value);
							if (phase === "diff") setPhase("edit");
							commandIdRef.current = null;
						}}
					/>
					{validation && <p className="alert" role="alert">{validation}</p>}
					<div className="core-panel-actions">
						<button type="button" className="btn" data-testid="plan-source-reload"
							onClick={() => void openFile(loaded.source_key)} disabled={busy}>
							Recharger (abandonne le brouillon)
						</button>
						<button type="button" className="btn" data-testid="plan-source-discard"
							onClick={() => { setDraft(loaded.content); setPhase("edit"); setConflictCurrent(null); setError(null); }}
							disabled={!dirty || busy}>
							Annuler mes modifications
						</button>
						<button type="button" className="btn btn-accent" data-testid="plan-source-diff-btn"
							onClick={showDiff} disabled={!dirty || Boolean(validation) || busy}>
							Voir le diff avant écriture
						</button>
						<button type="button" className="btn" data-testid="plan-source-close"
							onClick={() => (dirty ? setConfirmClose(true) : closeEditor())} disabled={busy}>
							Fermer
						</button>
					</div>

					{confirmClose && (
						<div className="alert" role="alert" data-testid="plan-source-close-guard">
							<p>
								Modifications non écrites sur {loaded.file_name} : fermer
								maintenant perdra le brouillon. Écris-le (diff + confirmation)
								ou confirme la fermeture.
							</p>
							<div className="core-panel-actions">
								<button type="button" className="btn" onClick={() => setConfirmClose(false)}>
									Garder le brouillon
								</button>
								<button type="button" className="btn btn-accent" data-testid="plan-source-close-confirm"
									onClick={closeEditor}>
									Fermer et perdre le brouillon
								</button>
							</div>
						</div>
					)}
					{diff && phase !== "edit" && (
						<div data-testid={phase === "conflict" ? "plan-source-conflict" : "plan-source-diff"}>
							<h3>
								{phase === "conflict"
									? "Conflit CAS — diff contenu actuel rechargé → ton brouillon"
									: `Diff ${diffBase?.label ?? ""} → brouillon`}
								{" "}(+{diff.added} / −{diff.removed} ligne(s))
							</h3>
							<div className="core-panel-diff mono" role="region"
								aria-label={`Diff de ${loaded.file_name}, ${diff.added} ajouts, ${diff.removed} suppressions`}>
								{diff.rows.map((row, i) => (
									<div key={i} className={`core-panel-diff-row core-panel-diff-${row.kind}`}>
										<span className="core-panel-diff-sign" aria-hidden="true">
											{row.kind === "add" ? "+" : row.kind === "del" ? "−" : " "}
										</span>
										<span>{row.text || " "}</span>
									</div>
								))}
							</div>

						{phase === "diff" && (
							<>
								<p className="muted small">
									Confirmation séparée : l'écriture part sur le fichier déclaré du PC
									via Eve Core, backup .bak daté avant écriture, journal
									plans-source-writes.jsonl, refus 409 si le fichier a changé depuis
									la lecture (base sha {shortSha(diffBase?.sha256 ?? null)}), puis
									réimport de l'arbre des plans.
								</p>
								<div className="core-panel-actions">
									<button type="button" className="btn" onClick={() => setPhase("edit")} disabled={busy}>
										Retour à l'édition
									</button>
									<button type="button" className="btn btn-accent" data-testid="plan-source-confirm"
										onClick={() => void confirmWrite()} disabled={busy}>
										{busy ? "Écriture…" : "Confirmer l'écriture de la source"}
									</button>
								</div>
							</>
						)}
						{phase === "conflict" && conflictCurrent && (
							<div className="core-panel-actions">
								<button type="button" className="btn" data-testid="plan-source-conflict-discard"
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
								<button type="button" className="btn btn-accent" data-testid="plan-source-conflict-rebase"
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
