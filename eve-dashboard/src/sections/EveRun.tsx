import { formatSimDuration, nowTime } from "./shared";
import { useCallback } from "react";
import { useEffect } from "react";
import { useRef } from "react";
import { useState } from "react";
import { Bot } from "lucide-react";
import { ChevronDown } from "lucide-react";
import { Copy } from "lucide-react";
import { Play } from "lucide-react";
import { commands } from "../data";
import { runPlans } from "../data";
import type { RunCommand } from "../data";
import type { RunCommandStatus } from "../data";
import type { RunLane } from "../data";
import type { RunPlanCard } from "../data";
import { EmptyState } from "../components";
import { Panel } from "../components";
import { ProgressBar } from "../components";
import { StatusBadge } from "../components";
import { ToneBadge } from "../components";
import { CoreRun } from "../CoreRun";
import { consumeNavTarget } from "../lib/nav-target";
import { peekNavTarget } from "../lib/nav-target";
import { revealNavTarget } from "../lib/nav-target";
import { eveClient } from "../lib/eve-client";
import { formatPickup } from "../lib/eve-client";
import { isTauri } from "../lib/eve-client";
import type { EveRunHistoryEntry } from "../lib/eve-client";
import type { Props } from "./shared";
import { match } from "./shared";
import { runStatusMeta } from "./shared";
import { laneProgress } from "./shared";
import { runPlanProgress } from "./shared";
import { runCounters } from "./shared";
import { runPlanMatches } from "./shared";
import { laneStatus } from "./shared";
import { useNavHighlight } from "./shared";

function OutputBlock({
	id,
	output,
	error = false,
	className = "",
	copied,
	copy,
}: {
	id: string;
	output: string;
	error?: boolean;
	className?: string;
	copied: string | null;
	copy: (id: string, text: string, label?: string) => void;
}) {
	const lineCount = output.split("\n").length;
	const sizeKb = (new TextEncoder().encode(output).length / 1024)
		.toFixed(1)
		.replace(".", ",");
	const copyId = `${id}-output`;
	return (
		<div className={`output-block ${className}`} id={id}>
			<div className='output-head'>
				<span className='muted small num'>
					{lineCount} lignes · {sizeKb} Ko
				</span>
				<button
					type='button'
					className='btn btn-ghost run-action-btn'
					aria-label='Copier toute la sortie'
					onClick={() => copy(copyId, output, "Sortie")}
				>
					<Copy size={15} aria-hidden='true' />
					{copied === copyId ? "Copié" : "Copier la sortie"}
				</button>
			</div>
			<pre
				className={`output${error ? " output-error" : ""}`}
				tabIndex={0}
				aria-label='Sortie de la commande, zone défilante'
			>
				{output}
			</pre>
		</div>
	);
}

function RunCommandNode({
	command,
	openOutput,
	toggleOutput,
	copied,
	copy,
	highlight,
}: {
	command: RunCommand;
	openOutput: boolean;
	toggleOutput: (id: string) => void;
	copied: string | null;
	copy: (id: string, text: string, label?: string) => void;
	highlight: string | null;
}) {
	const meta = runStatusMeta[command.status];
	return (
		<li className='pyramid-node run-command'>
			<div
				className={`pyramid-row run-row${highlight === command.id ? " nav-highlight" : ""}`}
				data-nav-target={`run-command:${command.id}`}
				tabIndex={-1}
				role='group'
				aria-label={`Exécuté par ${command.worker} — ${command.task} — ${command.command}`}
			>
				<span className='pyramid-toggle-spacer' aria-hidden='true' />
				<span className='pyramid-main'>
					<span className='run-executor'>
						<Bot size={15} aria-hidden='true' />
						<span>
							Exécuté par <strong>{command.worker}</strong>
						</span>
						<span className='muted small run-meta'>
							· <span className='num'>{command.time}</span> ·{" "}
							<span className='num'>{command.duration}</span> · code{" "}
							<span className='num'>
								{command.exitCode === null ? "—" : command.exitCode}
							</span>
						</span>
					</span>
					<span className='pyramid-task'>{command.task}</span>
					<strong className='mono run-command-name' title={command.command}>
						{command.command}
					</strong>
					<span className='pyramid-progress-row'>
						<ProgressBar
							value={command.progress}
							label={`Progression de la commande ${command.command}`}
						/>
						<strong className='num pyramid-pct'>{command.progress} %</strong>
					</span>
				</span>
				<ToneBadge tone={meta.tone}>{meta.label}</ToneBadge>
				<span className='run-actions'>
					<button
						type='button'
						className='btn btn-ghost run-action-btn'
						aria-label={`Copier la commande ${command.command}`}
						onClick={() => copy(command.id, command.command)}
					>
						<Copy size={15} aria-hidden='true' />
						{copied === command.id ? "Copié" : "Copier"}
					</button>
					<button
						type='button'
						className='btn btn-ghost run-action-btn'
						aria-expanded={openOutput}
						aria-controls={`run-output-${command.id}`}
						aria-label={`${openOutput ? "Masquer" : "Voir"} la sortie de la commande ${command.command}`}
						onClick={() => toggleOutput(command.id)}
					>
						{openOutput ? "Masquer la sortie" : "Voir la sortie"}
						<ChevronDown
							size={16}
							aria-hidden='true'
							className={openOutput ? "chev open" : "chev"}
						/>
					</button>
				</span>
			</div>
			{openOutput && (
				<OutputBlock
					id={`run-output-${command.id}`}
					output={command.output}
					error={command.status === "failed"}
					className='run-output-block'
					copied={copied}
					copy={copy}
				/>
			)}
		</li>
	);
}

function RunLaneNode({
	lane,
	expanded,
	toggleLane,
	openOutputs,
	toggleOutput,
	copied,
	copy,
	highlight,
}: {
	lane: RunLane;
	expanded: Set<string>;
	toggleLane: (id: string) => void;
	openOutputs: Set<string>;
	toggleOutput: (id: string) => void;
	copied: string | null;
	copy: (id: string, text: string, label?: string) => void;
	highlight: string | null;
}) {
	const open = expanded.has(lane.id);
	const pct = laneProgress(lane);
	const meta = runStatusMeta[laneStatus(lane)];
	const count = (s: RunCommandStatus) =>
		lane.commands.filter((c) => c.status === s).length;
	return (
		<li className='pyramid-node'>
			<div className='pyramid-row'>
				<button
					type='button'
					className='btn pyramid-toggle'
					aria-expanded={open}
					aria-controls={`run-commands-${lane.id}`}
					aria-label={`${open ? "Replier" : "Déplier"} ${lane.name}`}
					onClick={() => toggleLane(lane.id)}
				>
					<ChevronDown
						size={16}
						aria-hidden='true'
						className={open ? "chev open" : "chev"}
					/>
				</button>
				<span className='pyramid-main'>
					<strong className='pyramid-name'>{lane.name}</strong>
					<span className='pyramid-task'>{lane.task}</span>
					<span className='muted small run-meta'>
						<span className='num'>{count("pending")}</span> en attente ·{" "}
						<span className='num'>{count("running")}</span> en cours ·{" "}
						<span className='num'>{count("done")}</span> terminée
						{count("done") > 1 ? "s" : ""} ·{" "}
						<span className='num'>{count("failed")}</span> échouée
						{count("failed") > 1 ? "s" : ""}
					</span>
					<span className='pyramid-progress-row'>
						<ProgressBar
							value={pct}
							label={`Progression de la voie ${lane.name}`}
						/>
						<strong className='num pyramid-pct'>{pct} %</strong>
					</span>
				</span>
				<ToneBadge tone={meta.tone}>{meta.label}</ToneBadge>
			</div>
			{open && (
				<ul className='pyramid-children' id={`run-commands-${lane.id}`}>
					{lane.commands.map((c) => (
						<RunCommandNode
							key={c.id}
							command={c}
							openOutput={openOutputs.has(c.id)}
							toggleOutput={toggleOutput}
							copied={copied}
							copy={copy}
							highlight={highlight}
						/>
					))}
				</ul>
			)}
		</li>
	);
}

function RunPlanCardView({
	plan,
	expanded,
	toggleLane,
	openOutputs,
	toggleOutput,
	copied,
	copy,
	highlight,
}: {
	plan: RunPlanCard;
	expanded: Set<string>;
	toggleLane: (id: string) => void;
	openOutputs: Set<string>;
	toggleOutput: (id: string) => void;
	copied: string | null;
	copy: (id: string, text: string, label?: string) => void;
	highlight: string | null;
}) {
	const pct = runPlanProgress(plan);
	const counters = runCounters(plan);
	const titleId = `run-title-${plan.id}`;
	return (
		<article className='panel pyramid-card' aria-labelledby={titleId}>
			<div className='pyramid-head'>
				<h3 id={titleId} className='pyramid-title'>
					{plan.title}
				</h3>
				<StatusBadge status={plan.status} />
			</div>
			<p className='pyramid-task run-plan-task'>{plan.task}</p>
			<div className='row-between pyramid-progress-label'>
				<span className='muted'>Progression du plan (agrégat des voies)</span>
				<strong className='num'>{pct} %</strong>
			</div>
			<ProgressBar value={pct} label={`Progression de ${plan.title}`} />
			<ul className='run-counters' aria-label={`Compteurs de commandes du plan ${plan.title}`}>
				{(Object.keys(runStatusMeta) as RunCommandStatus[]).map((s) => (
					<li key={s}>
						<ToneBadge tone={runStatusMeta[s].tone}>
							<span className='num'>{counters[s]}</span>{" "}
							{runStatusMeta[s].label.toLowerCase()}
							{counters[s] > 1 && (s === "done" || s === "failed")
								? "s"
								: ""}
						</ToneBadge>
					</li>
				))}
			</ul>
			<ul className='pyramid-tree run-tree'>
				{plan.lanes.map((lane) => (
					<RunLaneNode
						key={lane.id}
						lane={lane}
						expanded={expanded}
						toggleLane={toggleLane}
						openOutputs={openOutputs}
						toggleOutput={toggleOutput}
						copied={copied}
						copy={copy}
						highlight={highlight}
					/>
				))}
			</ul>
		</article>
	);
}

type RealRun = {
	id: string; command: string; state: 'pending' | 'done' | 'error';
	exitCode: number | null; output: string; pickupMs: number | null;
	time: string; durationMs: number | null; detail?: string;
};

const RUN_PRESETS = ['hostname', 'whoami', 'Write-Output "café prototype"', 'Write-Output "échec prototype"; exit 7'];

/**
 * Lanceur Eve Run réel (point 1.4) : enqueue dans la file-queue existante
 * via le seam, l'executor v5 seul claim et exécute (aucun second executor).
 * Plusieurs envois simultanés sont acceptés : la sérialisation est celle
 * de l'executor unique, visible dans les pickups mesurés.
 */
function EveRunReal({ toast }: { toast: Props['toast'] }) {
	const [input, setInput] = useState('hostname');
	const [runs, setRuns] = useState<RealRun[]>([]);
	const [history, setHistory] = useState<EveRunHistoryEntry[]>([]);
	const [detail, setDetail] = useState(isTauri()
		? 'Lanceur réel : la commande part dans la file Eve Run de ton PC (lane eve-dashboard), exécutée par l\'executor Eve Console v5.'
		: 'Lanceur réel disponible uniquement dans l\'exe Eve Dashboard ; dans le navigateur, rien n\'est exécuté.');
	const timers = useRef<number[]>([]);
	useEffect(() => () => { timers.current.forEach(t => window.clearInterval(t)); }, []);

	const [highlight, setHighlight] = useState<string | null>(null);
	useEffect(() => {
		const id = peekNavTarget('run-real');
		if (!id || !history.some(h => h.id === id)) return;
		setHighlight(id);
		let raf2 = 0;
		const raf1 = requestAnimationFrame(() => {
			raf2 = requestAnimationFrame(() => {
				if (revealNavTarget('run-real', id)) consumeNavTarget('run-real', id);
			});
		});
		const timer = window.setTimeout(() => setHighlight(null), 2800);
		return () => {
			cancelAnimationFrame(raf1);
			cancelAnimationFrame(raf2);
			window.clearTimeout(timer);
		};
	}, [history]);
	const loadHistory = useCallback(() => {
		if (!isTauri()) return;
		eveClient.eveRunHistory(8).then(setHistory).catch(() => { /* détail porté par le lanceur */ });
	}, []);
	useEffect(loadHistory, [loadHistory]);

	const poll = useCallback((id: string, startedAt: number) => {
		const timer = window.setInterval(() => {
			eveClient.eveRunResult(id).then(result => {
				if (result.state !== 'done') return;
				window.clearInterval(timer);
				setRuns(list => list.map(r => r.id === id ? {
					...r, state: 'done', exitCode: result.exit_code,
					output: result.output + (result.output_truncated ? '\n[sortie tronquée à 64 Kio]' : ''),
					pickupMs: result.pickup_ms, durationMs: performance.now() - startedAt,
				} : r));
				loadHistory();
			}).catch((e: unknown) => {
				window.clearInterval(timer);
				setRuns(list => list.map(r => r.id === id
					? { ...r, state: 'error', detail: String(e instanceof Error ? e.message : e) } : r));
			});
		}, 500);
		timers.current.push(timer);
		window.setTimeout(() => window.clearInterval(timer), 180_000);
	}, [loadHistory]);

	const execute = (raw: string) => {
		const command = raw.trim();
		if (!command) return;
		setInput(command);
		const startedAt = performance.now();
		eveClient.eveRunEnqueue(command).then(enqueued => {
			setRuns(list => [{
				id: enqueued.id, command, state: 'pending' as const, exitCode: null, output: '',
				pickupMs: null, time: nowTime(), durationMs: null,
			}, ...list].slice(0, 8));
			setDetail(`Commande enqueue (${enqueued.id}, lane ${enqueued.lane}) : en attente de l\'executor v5.`);
			poll(enqueued.id, startedAt);
		}).catch((e: unknown) => {
			const message = String(e instanceof Error ? e.message : e);
			setDetail(message);
			toast(message);
		});
	};

	const pending = runs.filter(r => r.state === 'pending').length;
	return <Panel title="Lanceur Eve Run — executor v5 prod (réel)" action={isTauri()
		? <ToneBadge tone="success">v5 prod intacte</ToneBadge>
		: <ToneBadge tone="warning">Exe uniquement</ToneBadge>}>
		<p className="muted small vm-note">{detail}</p>
		<div className="vm-presets" role="group" aria-label="Exemples de commandes réelles">
			{RUN_PRESETS.map(preset => <button key={preset} type="button" className="chip mono vm-preset" onClick={() => execute(preset)}>{preset}</button>)}
		</div>
		<form className="vm-form" onSubmit={e => { e.preventDefault(); execute(input); }}>
			<label className="vm-label" htmlFor="eve-run-input">Commande PowerShell à exécuter sur ton PC (réel)</label>
			<div className="vm-form-row">
				<input id="eve-run-input" className="vm-input mono" value={input} onChange={e => setInput(e.target.value)} autoComplete="off" spellCheck={false} placeholder="hostname" />
				<button type="submit" className="btn btn-accent vm-btn" disabled={!input.trim()}><Play size={16} aria-hidden="true" />Exécuter</button>
			</div>
		</form>
		<p className="muted small vm-status" aria-live="polite">
			{pending > 0 ? `${pending} commande${pending > 1 ? 's' : ''} en attente ou en cours d'exécution (executor unique v5).` : 'Aucune commande réelle en cours.'}
		</p>
		{runs.length > 0 && <>
			<h3>Commandes réelles de cette session</h3>
			<ul className="rows">{runs.map(r => <li key={r.id} className="agent-item">
				<div className="row">
					<span className="row-main">
						<span className="mono ellipsis" title={r.command}>{r.command}</span>
						<span className="muted num">{r.time} · {formatPickup(r.pickupMs)}{r.durationMs !== null ? ` · total ${formatSimDuration(r.durationMs)}` : ''} · {r.id}</span>
					</span>
					{r.state === 'pending' && <ToneBadge tone="info">en cours</ToneBadge>}
					{r.state === 'done' && <ToneBadge tone={r.exitCode === 0 ? 'success' : 'error'}>code {r.exitCode}</ToneBadge>}
					{r.state === 'error' && <ToneBadge tone="error">erreur</ToneBadge>}
				</div>
				{r.state === 'done' && <pre className={`output${r.exitCode ? ' output-error' : ''}`}>{r.output || '(aucune sortie)'}</pre>}
				{r.state === 'error' && <p className="muted small">{r.detail}</p>}
			</li>)}</ul>
		</>}
		{history.length > 0 && <>
			<h3>Historique réel du prototype (file Eve Run)</h3>
			<ul className="rows">{history.map(h => <li key={h.id} className={`row${highlight === h.id ? ' nav-highlight' : ''}`} data-nav-target={`run-real:${h.id}`} tabIndex={-1}>
				<span className="row-main">
					<span className="mono ellipsis" title={h.cmd}>{h.cmd}</span>
					<span className="muted num">{h.ts ? new Date(h.ts).toLocaleTimeString('fr-FR') : '-'} · {formatPickup(h.pickup_ms)} · {h.id}</span>
				</span>
				{h.state === 'done'
					? <ToneBadge tone={h.exit_code === 0 ? 'success' : 'error'}>code {h.exit_code}</ToneBadge>
					: <ToneBadge tone="info">en cours</ToneBadge>}
			</li>)}</ul>
		</>}
	</Panel>;
}

export function EveRun({ query, setQuery, toast }: Props) {
	const [view, setView] = useState<"pyramid" | "list">("pyramid");
	const [open, setOpen] = useState<string | null>("c3");
	const [copied, setCopied] = useState<string | null>(null);
	const [expanded, setExpanded] = useState<Set<string>>(
		() => new Set(runPlans.flatMap((p) => p.lanes.map((l) => l.id))),
	);
	const [openOutputs, setOpenOutputs] = useState<Set<string>>(
		() =>
			new Set(
				runPlans.flatMap((p) =>
					p.lanes.flatMap((l) =>
						l.commands
							.filter(
								(c) => c.status === "failed" || c.id === "run-tpl-build",
							)
							.map((c) => c.id),
					),
				),
			),
	);
	const highlight = useNavHighlight("run-command", (id) => {
		setView("pyramid");
		const lane = runPlans
			.flatMap((p) => p.lanes)
			.find((l) => l.commands.some((c) => c.id === id));
		if (lane) setExpanded((prev) => new Set([...prev, lane.id]));
	});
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
	const list = commands.filter((c) =>
		match(query, c.command, c.worker, c.lane),
	);
	const shownPlans = runPlans.filter((p) => runPlanMatches(p, query));
	const copy = async (id: string, text: string, label = "Commande") => {
		try {
			await navigator.clipboard.writeText(text);
			setCopied(id);
			toast(`${label} copiée dans le presse-papiers.`);
		} catch {
			toast("Copie impossible ici : sélectionnez le texte manuellement.");
		}
		window.setTimeout(() => setCopied(null), 2000);
	};
	return (
		<div className='stack'>
			<CoreRun query={query} toast={toast} />
			<EveRunReal toast={toast} />
			<div className='pyramid-toolbar'>
				<div
					className='filter-bar'
					role='group'
					aria-label='Choisir la vue Eve Run'
				>
					<button
						type='button'
						className={`chip pyramid-view-btn${view === "pyramid" ? " active" : ""}`}
						aria-pressed={view === "pyramid"}
						onClick={() => setView("pyramid")}
					>
						Pyramide
					</button>
					<button
						type='button'
						className={`chip pyramid-view-btn${view === "list" ? " active" : ""}`}
						aria-pressed={view === "list"}
						onClick={() => setView("list")}
					>
						Liste
					</button>
				</div>
				{view === "pyramid" && (
					<span className='pyramid-actions'>
						<button
							type='button'
							className='btn pyramid-action-btn'
							onClick={() => {
								setExpanded(
									new Set(runPlans.flatMap((p) => p.lanes.map((l) => l.id))),
								);
								setOpenOutputs(
									new Set(
										runPlans.flatMap((p) =>
											p.lanes.flatMap((l) => l.commands.map((c) => c.id)),
										),
									),
								);
							}}
						>
							Tout déplier
						</button>
						<button
							type='button'
							className='btn pyramid-action-btn'
							onClick={() => {
								setExpanded(new Set());
								setOpenOutputs(new Set());
							}}
						>
							Tout replier
						</button>
					</span>
				)}
			</div>
			<p className='muted small'>
				Pyramide et Liste ci-dessous : nouveautés fictives du template
				(sortie longue incluse), aucun branchement de suivi réel. Réels :
				Eve Run Core shadow (étape 7, en haut) et le lanceur executor v5 prod.
			</p>
			{view === "pyramid" ? (
				shownPlans.length ? (
					shownPlans.map((p) => (
						<RunPlanCardView
							key={p.id}
							plan={p}
							expanded={expanded}
							toggleLane={(id) => toggleIn(setExpanded, id)}
							openOutputs={openOutputs}
							toggleOutput={(id) => toggleIn(setOpenOutputs, id)}
							copied={copied}
							copy={copy}
							highlight={highlight}
						/>
					))
				) : (
					<Panel title='Plans actifs Eve Run'>
						<EmptyState
							title='Aucun plan actif ne correspond'
							detail='Essayez un autre terme de recherche.'
							onReset={() => setQuery("")}
						/>
					</Panel>
				)
			) : (
				<Panel
					title='Historique des commandes (nouveauté fictive)'
					action={
						<span className='muted small num'>
							{list.length} commande{list.length > 1 ? "s" : ""}
						</span>
					}
				>
					{list.length ? (
						<ul className='rows'>
							{list.map((c) => (
								<li key={c.id} className='agent-item'>
									<div className='row'>
										<button
											type='button'
											className='row-main row-btn-inline'
											aria-expanded={open === c.id}
											aria-controls={`command-output-${c.id}`}
											onClick={() => setOpen(open === c.id ? null : c.id)}
										>
											<span className='mono ellipsis' title={c.command}>
												{c.command}
											</span>
											<span className='muted'>
												{c.lane} · {c.worker} · {c.time} · {c.duration}
											</span>
										</button>
										<ToneBadge tone={c.exitCode === 0 ? "success" : "error"}>
											code {c.exitCode}
										</ToneBadge>
										<button
											type='button'
											className='btn btn-ghost'
											aria-label={`Copier la commande ${c.command}`}
											onClick={() => copy(c.id, c.command)}
										>
											<Copy size={15} aria-hidden='true' />
											{copied === c.id ? "Copié" : "Copier"}
										</button>
									</div>
									{open === c.id && (
										<OutputBlock
											id={`command-output-${c.id}`}
											output={c.output}
											error={c.exitCode !== 0}
											copied={copied}
											copy={copy}
										/>
									)}
								</li>
							))}
						</ul>
					) : (
						<EmptyState
							title='Aucune commande ne correspond'
							detail='Essayez un autre terme de recherche.'
							onReset={() => setQuery("")}
						/>
					)}
				</Panel>
			)}
		</div>
	);
}
