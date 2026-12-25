/**
 * Section Eve Run branchée Eve Core (étape 7, allégée point 2.2).
 * Canal WSS `run` sur la connexion monitor existante (snapshot + delta
 * live queued/deferred/started/output/finished/cancelled), API
 * POST /api/v1/run/commands pour soumettre/annuler. Core en parallèle
 * de la v5 : bascule préparée non appliquée, executor v5 prod intacte,
 * jamais fermée. Aucun polling. File/en cours visibles, historique
 * groupé exécuté-par > tâche, rétractable, conteneur scrollable borné.
 */
import { useEffect, useMemo, useRef, useState } from "react";
import { ChevronDown, Play, Square } from "lucide-react";
import { Panel, ToneBadge } from "./components";
import type { Tone } from "./components";
import {
	RunApiError,
	cancelRun,
	deferredLabel,
	getCoreRunState,
	newRunId,
	runCounts,
	runHistoryGroups,
	runStatusLabel,
	submitRun,
	subscribeCoreRun,
} from "./lib/eve-core-run";
import type { CoreRun as CoreRunRecord, CoreRunState } from "./lib/eve-core-run";
import { eveClient, formatPickup, isTauri, type EveRunHistoryEntry } from "./lib/eve-client";
import {
	consumeNavTarget,
	peekNavTarget,
	revealNavTarget,
	subscribeNavTarget,
} from "./lib/nav-target";

const PRESETS = [
	"Write-Output 'echo-shadow'",
	"hostname",
	"1..5 | ForEach-Object { Write-Output \"ligne $_\"; Start-Sleep -Milliseconds 400 }",
	"Start-Sleep -Seconds 20; Write-Output 'fin longue'",
];

const statusTone = (run: CoreRunRecord): Tone => {
	if (run.status === "running") return "info";
	if (run.status === "queued") return run.deferred_reason ? "warning" : "neutral";
	if (run.status === "finished" && run.exit_code === 0) return "success";
	if (run.status === "cancelled" || run.status === "timeout" || run.status === "interrupted") return "warning";
	return "error";
};

const fmtTime = (iso: string | null): string => {
	if (!iso) return "-";
	const date = new Date(iso);
	return Number.isNaN(date.getTime())
		? iso
		: date.toLocaleTimeString("fr-FR", { timeZone: "Europe/Paris" });
};

export function CoreRun({ query, toast }: { query: string; toast: (m: string) => void }) {
	const [state, setState] = useState<CoreRunState>(() => getCoreRunState());
	useEffect(() => subscribeCoreRun(setState), []);
	const [input, setInput] = useState(PRESETS[0]);
	const [selectedId, setSelectedId] = useState<string | null>(null);
	const [notice, setNotice] = useState<string | null>(null);
	const [error, setError] = useState<string | null>(null);
	const [busy, setBusy] = useState(false);
	// Groupes historique rétractables : ouverts par défaut, repliés à la
	// demande ; une recherche rouvre tout pour ne rien masquer.
	const [closedGroups, setClosedGroups] = useState<Set<string>>(new Set());
	const [closedLanes, setClosedLanes] = useState<Set<string>>(new Set());
	const outputRef = useRef<HTMLPreElement | null>(null);
	// Point 3.6 : cible nav run-real (mini-carte historique v5 de la Vue
	// d'ensemble) réparée — consommée ici, entrée v5 réelle relue et
	// surlignée/focus, jamais un clic sans effet.
	const [targeted, setTargeted] = useState<EveRunHistoryEntry | null>(null);
	const [targetNotice, setTargetNotice] = useState<string | null>(null);
	useEffect(() => {
		let alive = true;
		const handle = () => {
			const id = peekNavTarget("run-real");
			if (!id) return;
			if (!isTauri()) {
				setTargetNotice("Commande Eve Run v5 ciblée : historique réel disponible uniquement dans l'exe Eve Dashboard.");
				consumeNavTarget("run-real", id);
				return;
			}
			eveClient
				.eveRunHistory(50)
				.then((entries) => {
					if (!alive) return;
					const entry = entries.find((e) => e.id === id) ?? null;
					setTargeted(entry);
					setTargetNotice(
						entry
							? null
							: `Commande v5 ${id} introuvable dans les 50 dernières entrées de la file Eve Run.`,
					);
					if (entry) {
						window.requestAnimationFrame(() => {
							if (revealNavTarget("run-real", id)) consumeNavTarget("run-real", id);
						});
					} else {
						consumeNavTarget("run-real", id);
					}
				})
				.catch((e: unknown) => {
					if (!alive) return;
					setTargetNotice(`Historique Eve Run v5 illisible : ${String(e instanceof Error ? e.message : e)}`);
					consumeNavTarget("run-real", id);
				});
		};
		handle();
		const unsubscribe = subscribeNavTarget(handle);
		return () => {
			alive = false;
			unsubscribe();
		};
	}, []);
	const followRef = useRef(true);

	const counts = runCounts(state.runs);
	const q = query.trim().toLowerCase();
	const shown = useMemo(
		() => (q
			? state.runs.filter((r) =>
				`${r.cmd_redacted} ${r.submitted_by} ${r.lane ?? ""} ${r.status} ${r.deferred_reason ?? ""}`
					.toLowerCase().includes(q))
			: state.runs),
		[state.runs, q],
	);
	const active = shown.filter((r) => r.status === "queued" || r.status === "running");
	const historyGroups = useMemo(() => runHistoryGroups(shown), [shown]);
	const selected = state.runs.find((r) => r.id === selectedId)
		?? state.runs.find((r) => r.status === "running")
		?? state.runs[0]
		?? null;

	// Sortie live : fenêtre scrollable qui suit le bas tant que
	// l'utilisateur n'a pas remonté manuellement.
	useEffect(() => {
		const el = outputRef.current;
		if (el && followRef.current) el.scrollTop = el.scrollHeight;
	}, [selected?.id, selected?.output]);

	const offline = !state.connected || state.subscribed === false;
	const bridgeLabel = state.bridgeOnline === null
		? "pont inconnu (pas de snapshot)"
		: state.bridgeOnline
			? `pont en ligne${state.bridgePid ? ` (pid ${state.bridgePid})` : ""}`
			: "pont hors ligne";

	const toggleIn = (
		setter: (fn: (prev: Set<string>) => Set<string>) => void,
		id: string,
	) =>
		setter((prev) => {
			const next = new Set(prev);
			if (next.has(id)) next.delete(id);
			else next.add(id);
			return next;
		});

	const submit = async (raw: string) => {
		const cmd = raw.trim();
		if (!cmd || busy) return;
		setBusy(true);
		setError(null);
		try {
			const run = await submitRun(cmd, newRunId());
			setSelectedId(run.id);
			followRef.current = true;
			setNotice(`Commande Core soumise (${run.id}) : ${runStatusLabel(run.status)}${run.deferred_reason ? `, différée : ${deferredLabel(run.deferred_reason)}` : ""}. Executor v5 prod inchangé.`);
			toast("Commande Eve Run Core soumise.");
		} catch (e) {
			const message = e instanceof RunApiError ? `${e.code} : ${e.message}` : "Soumission Core échouée.";
			setError(message);
			toast(message);
		} finally {
			setBusy(false);
		}
	};

	const cancel = async (run: CoreRunRecord) => {
		setError(null);
		try {
			const next = await cancelRun(run.id);
			setNotice(`Annulation demandée (${run.id}) : ${runStatusLabel(next.status)}${next.cancel_requested && next.status === "running" ? " (kill d'arbre par le pont)" : ""}.`);
		} catch (e) {
			setError(e instanceof RunApiError ? `${e.code} : ${e.message}` : "Annulation échouée.");
		}
	};

	const runRow = (run: CoreRunRecord) => (
		<li key={run.id} className="agent-item">
			<div className="row">
				<button
					type="button"
					className="row-main row-btn-inline"
					aria-pressed={selected?.id === run.id}
					onClick={() => { setSelectedId(run.id); followRef.current = true; }}
				>
					<span className="mono ellipsis" title={run.cmd_redacted}>{run.cmd_redacted}</span>
					<span className="muted num">
						{fmtTime(run.submitted_at)} · {run.submitted_by}
						{run.lane ? ` · voie ${run.lane}` : " · sans voie"}
						{run.tags.length ? ` · ${run.tags.join(", ")}` : ""}
						{` · ${run.id}`}
					</span>
				</button>
				<ToneBadge tone={statusTone(run)}>
					{runStatusLabel(run.status)}
					{run.exit_code !== null && run.status !== "queued" && run.status !== "running"
						? ` · code ${run.exit_code}` : ""}
				</ToneBadge>
				{(run.status === "queued" || run.status === "running") && (
					<button
						type="button"
						className="btn btn-ghost"
						aria-label={`Annuler la commande Core ${run.cmd_redacted}`}
						onClick={() => void cancel(run)}
					>
						<Square size={14} aria-hidden="true" /> Annuler
					</button>
				)}
			</div>
			{run.status === "queued" && run.deferred_reason && (
				<p className="muted small">Différée : {deferredLabel(run.deferred_reason)} <span className="mono">({run.deferred_reason})</span></p>
			)}
			{run.cancel_requested && run.status === "running" && (
				<p className="muted small">Annulation en cours (kill d'arbre par le pont session).</p>
			)}
		</li>
	);

	return (
		<div data-testid="core-run">
		{targetNotice && <p className="alert alert-info" role="status">{targetNotice}</p>}
		{targeted && (
			<Panel title="Commande Eve Run v5 ciblée (historique réel)">
				<div
					className="row"
					tabIndex={-1}
					data-nav-target={`run-real:${targeted.id}`}
				>
					<span className="row-main">
						<span className="mono ellipsis" title={targeted.cmd}>{targeted.cmd}</span>
						<span className="muted num">
							{targeted.ts ? new Date(targeted.ts).toLocaleTimeString("fr-FR", { timeZone: "Europe/Paris" }) : "-"} · {formatPickup(targeted.pickup_ms)} · {targeted.id}
						</span>
					</span>
					<ToneBadge tone={targeted.state === "done" ? (targeted.exit_code === 0 ? "success" : "error") : "info"}>
						{targeted.state === "done" ? `code ${targeted.exit_code}` : "en cours"}
					</ToneBadge>
				</div>
			</Panel>
		)}
		<Panel
			title="Eve Run — Eve Core"
			action={(
				<>
					<ToneBadge
						tone="warning"
						title="Executor Core en parallèle de la v5 prod : bascule préparée, non appliquée, executor v5 intacte et jamais fermée."
					>
						Core — parallèle v5
					</ToneBadge>{" "}
					<ToneBadge tone={state.bridgeOnline ? "success" : "warning"}>{bridgeLabel}</ToneBadge>
				</>
			)}
		>
			<p className="muted small vm-note">
				Executor Core <strong>en parallèle de la v5</strong> (pont session, voies parallèles
				{state.lanes !== null ? ` : ${state.lanes}` : ""}) : bascule préparée,
				<strong> non appliquée</strong>. L'executor <strong>v5 prod</strong> reste
				intact, jamais fermé. Commandes et sorties affichées
				rédigées uniquement.
			</p>
			<p className="muted small" aria-live="polite" data-testid="core-run-status">
				{offline
					? state.subscribed === false
						? "Canal run refusé (scope run:read absent) : provisionnement requis, aucune donnée inventée."
						: "Eve Core déconnecté : derniers runs reçus affichés, soumission indisponible tant que la connexion n'est pas revenue."
					: `${bridgeLabel} · ${counts.queued} en file${counts.deferred ? ` (${counts.deferred} différée${counts.deferred > 1 ? "s" : ""})` : ""} · ${counts.running} en cours · ${counts.finished} terminée${counts.finished > 1 ? "s" : ""} (historique Core, ${state.runs.length} affichés)`}
			</p>
			{state.lastError && <p className="muted small">{state.lastError}</p>}
			{error && <p className="alert alert-info" role="alert">{error}</p>}
			{notice && <p className="muted small" aria-live="polite">{notice}</p>}

			<div className="vm-presets" role="group" aria-label="Commandes test sûres Eve Run Core">
				{PRESETS.map((preset) => (
					<button
						key={preset}
						type="button"
						className="chip mono vm-preset"
						disabled={offline || busy}
						onClick={() => { setInput(preset); void submit(preset); }}
					>
						{preset}
					</button>
				))}
			</div>
			<form className="vm-form" onSubmit={(e) => { e.preventDefault(); void submit(input); }}>
				<label className="vm-label" htmlFor="eve-run-core-input">
					Commande PowerShell à exécuter via le pont Core (ton PC, session interactive)
				</label>
				<div className="vm-form-row">
					<input
						id="eve-run-core-input" data-testid="core-run-input"
						className="vm-input mono"
						value={input}
						onChange={(e) => setInput(e.target.value)}
						autoComplete="off"
						spellCheck={false}
						placeholder="Write-Output 'echo-shadow'"
					/>
					<button type="submit" data-testid="core-run-submit" className="btn btn-accent vm-btn" disabled={offline || busy || !input.trim()}>
						<Play size={16} aria-hidden="true" /> Soumettre (Core)
					</button>
				</div>
			</form>

			{selected && (
				<>
					<h3>Sortie live — <span className="mono">{selected.cmd_redacted}</span></h3>
					<p className="muted small">
						{runStatusLabel(selected.status)}
						{selected.exit_code !== null ? ` · code ${selected.exit_code}` : ""}
						{selected.output_truncated ? " · sortie tronquée (queue conservée)" : ""}
						{" · fenêtre scrollable, suivi automatique du bas"}
					</p>
					<pre
						ref={outputRef}
						className="vm-output run-shadow-output" data-testid="core-run-output"
						role="log"
						aria-live="polite"
						aria-label={`Sortie live Core de ${selected.cmd_redacted}`}
						tabIndex={0}
						onScroll={(e) => {
							const el = e.currentTarget;
							followRef.current = el.scrollHeight - el.scrollTop - el.clientHeight < 40;
						}}
					>
						{selected.output || (selected.status === "running" || selected.status === "queued"
							? "(en attente de sortie…)"
							: "(aucune sortie)")}
					</pre>
				</>
			)}

			<h3>File et en cours</h3>
			{active.length
				? <ul className="rows">{active.map(runRow)}</ul>
				: <p className="muted small">Aucune commande Core en file ou en cours{state.snapshotReceived ? "" : " (pas encore de snapshot)"}.</p>}

			<h3>Historique — exécuté par &gt; tâche</h3>
			{historyGroups.length ? (
				<div
					className="run-history-scroll"
					tabIndex={0}
					role="region"
					aria-label="Historique Eve Run Core, groupes exécuté par puis tâche"
				>
					<ul className="rows">
						{historyGroups.map((group, gi) => {
							const groupOpen = q !== "" || !closedGroups.has(group.executor);
							const groupId = `run-history-group-${gi}`;
							return (
								<li key={group.executor} className="agent-item">
									<div className="row">
										<button
											type="button"
											className="row-main row-btn-inline"
											aria-expanded={groupOpen}
											aria-controls={groupId}
											onClick={() => toggleIn(setClosedGroups, group.executor)}
										>
											<strong>
												<ChevronDown size={14} aria-hidden="true" className={groupOpen ? "chev open" : "chev"} />{" "}
												{group.executor}
											</strong>
											<span className="muted num">{group.total} commande{group.total > 1 ? "s" : ""} terminée{group.total > 1 ? "s" : ""}</span>
										</button>
									</div>
									{groupOpen && (
										<div id={groupId}>
											{group.lanes.map((lane, li) => {
												const laneKey = `${group.executor}/${lane.lane}`;
												const laneOpen = q !== "" || !closedLanes.has(laneKey);
												const laneId = `run-history-lane-${gi}-${li}`;
												return (
													<div key={lane.lane}>
														<button
															type="button"
															className="btn btn-ghost"
															aria-expanded={laneOpen}
															aria-controls={laneId}
															onClick={() => toggleIn(setClosedLanes, laneKey)}
														>
															<ChevronDown size={14} aria-hidden="true" className={laneOpen ? "chev open" : "chev"} />{" "}
															Tâche / voie : {lane.lane} ({lane.runs.length})
														</button>
														{laneOpen && (
															<ul className="rows" id={laneId}>{lane.runs.map(runRow)}</ul>
														)}
													</div>
												);
											})}
										</div>
									)}
								</li>
							);
						})}
					</ul>
				</div>
			) : (
				<p className="muted small">Aucune commande Core terminée dans l'historique reçu{q ? " pour cette recherche" : ""}.</p>
			)}
		</Panel>
		</div>
	);
}
