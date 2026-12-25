/**
 * Section Eve Run branchée Eve Core shadow (étape 7, UI Jade).
 * Canal WSS `run` sur la connexion monitor existante (snapshot + delta
 * live queued/deferred/started/output/finished/cancelled), API
 * POST /api/v1/run/commands pour soumettre/annuler. Shadow étiqueté :
 * executor Core shadow + pont session, bascule préparée non appliquée,
 * executor v5 prod intacte ci-dessous, jamais fermée. Aucun polling.
 */
import { useEffect, useMemo, useRef, useState } from "react";
import { Play, Square } from "lucide-react";
import { Panel, ToneBadge } from "./components";
import type { Tone } from "./components";
import {
	RunApiError,
	cancelRun,
	deferredLabel,
	getCoreRunState,
	groupRunsPyramid,
	newRunId,
	runCounts,
	runStatusLabel,
	submitRun,
	subscribeCoreRun,
} from "./lib/eve-core-run";
import type { CoreRun as CoreRunRecord, CoreRunState } from "./lib/eve-core-run";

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
	const outputRef = useRef<HTMLPreElement | null>(null);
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
	const pyramid = useMemo(() => groupRunsPyramid(shown), [shown]);
	const active = shown.filter((r) => r.status === "queued" || r.status === "running");
	const history = shown.filter((r) => r.status !== "queued" && r.status !== "running");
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

	const submit = async (raw: string) => {
		const cmd = raw.trim();
		if (!cmd || busy) return;
		setBusy(true);
		setError(null);
		try {
			const run = await submitRun(cmd, newRunId());
			setSelectedId(run.id);
			followRef.current = true;
			setNotice(`Commande shadow soumise (${run.id}) : ${runStatusLabel(run.status)}${run.deferred_reason ? `, différée : ${deferredLabel(run.deferred_reason)}` : ""}. Executor v5 prod inchangé.`);
			toast("Commande Eve Run shadow soumise.");
		} catch (e) {
			const message = e instanceof RunApiError ? `${e.code} : ${e.message}` : "Soumission shadow échouée.";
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
						aria-label={`Annuler la commande shadow ${run.cmd_redacted}`}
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
		<Panel
			title="Eve Run — Eve Core shadow (étape 7)"
			action={(
				<>
					<ToneBadge tone="warning">Core shadow</ToneBadge>{" "}
					<ToneBadge tone={state.bridgeOnline ? "success" : "warning"}>{bridgeLabel}</ToneBadge>
				</>
			)}
		>
			<p className="muted small vm-note">
				Executor Core <strong>shadow</strong> (pont session, voies parallèles
				{state.lanes !== null ? ` : ${state.lanes}` : ""}) : bascule préparée,
				<strong> non appliquée</strong>. L'executor <strong>v5 prod</strong> reste
				le maître ci-dessous, jamais fermé. Commandes et sorties affichées
				rédigées uniquement.
			</p>
			<p className="muted small" aria-live="polite" data-testid="core-run-status">
				{offline
					? state.subscribed === false
						? "Canal run refusé (scope run:read absent) : provisionnement shadow requis, aucune donnée inventée."
						: "Eve Core déconnecté : derniers runs reçus affichés, soumission indisponible tant que la connexion n'est pas revenue."
					: `${bridgeLabel} · ${counts.queued} en file${counts.deferred ? ` (${counts.deferred} différée${counts.deferred > 1 ? "s" : ""})` : ""} · ${counts.running} en cours · ${counts.finished} terminée${counts.finished > 1 ? "s" : ""} (historique shadow, ${state.runs.length} affichés)`}
			</p>
			{state.lastError && <p className="muted small">{state.lastError}</p>}
			{error && <p className="alert alert-info" role="alert">{error}</p>}
			{notice && <p className="muted small" aria-live="polite">{notice}</p>}

			<div className="vm-presets" role="group" aria-label="Commandes test sûres Eve Run shadow">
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
				<label className="vm-label" htmlFor="eve-run-shadow-input">
					Commande PowerShell à exécuter via le pont shadow (ton PC, session interactive)
				</label>
				<div className="vm-form-row">
					<input
						id="eve-run-shadow-input" data-testid="core-run-input"
						className="vm-input mono"
						value={input}
						onChange={(e) => setInput(e.target.value)}
						autoComplete="off"
						spellCheck={false}
						placeholder="Write-Output 'echo-shadow'"
					/>
					<button type="submit" data-testid="core-run-submit" className="btn btn-accent vm-btn" disabled={offline || busy || !input.trim()}>
						<Play size={16} aria-hidden="true" /> Soumettre (shadow)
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
						aria-label={`Sortie live shadow de ${selected.cmd_redacted}`}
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

			<h3>File et en cours (shadow)</h3>
			{active.length
				? <ul className="rows">{active.map(runRow)}</ul>
				: <p className="muted small">Aucune commande shadow en file ou en cours{state.snapshotReceived ? "" : " (pas encore de snapshot)"}.</p>}

			<h3>Pyramide shadow — exécuté par &gt; voie/tâche &gt; commande</h3>
			{pyramid.length ? (
				<ul className="rows">
					{pyramid.map((group) => (
						<li key={group.executor} className="agent-item">
							<div className="row">
								<span className="row-main">
									<strong>{group.executor}</strong>
									<span className="muted num">{group.total} commande{group.total > 1 ? "s" : ""} shadow</span>
								</span>
							</div>
							{group.lanes.map((lane) => (
								<div key={lane.lane}>
									<p className="muted small">Voie / tâche : <strong>{lane.lane}</strong> ({lane.runs.length})</p>
									<ul className="rows">{lane.runs.map(runRow)}</ul>
								</div>
							))}
						</li>
					))}
				</ul>
			) : (
				<p className="muted small">Aucune donnée run shadow à regrouper{q ? " pour cette recherche" : ""}.</p>
			)}

			<h3>Historique shadow</h3>
			{history.length
				? <ul className="rows">{history.slice(0, 20).map(runRow)}</ul>
				: <p className="muted small">Aucune commande shadow terminée dans l'historique reçu.</p>}
		</Panel>
		</div>
	);
}
