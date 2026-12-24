import { useCallback, useEffect, useRef, useState } from "react";
import type { KeyboardEvent } from "react";
import {
	Bot,
	ChevronDown,
	Copy,
	Play,
	Search,
	Square,
	TriangleAlert,
} from "lucide-react";
import {
	agentPlans,
	commands,
	configEntries,
	configFiles,
	gauges,
	lanes,
	metrics,
	nextSteps,
	plans,
	runPlans,
	skills,
	tools,
} from "./data";
import type {
	Agent,
	AgentPlanCard,
	AgentStatus,
	AgentTreeNode,
	PlanNode,
	PlanStatus,
	RunCommand,
	RunCommandStatus,
	RunLane,
	RunPlanCard,
} from "./data";
import {
	EmptyState,
	Gauge,
	Kpi,
	Panel,
	ProgressBar,
	Sparkline,
	StatusBadge,
	Toggle,
	ToneBadge,
	formatDuration,
} from "./components";
import type { Tone } from "./components";
import { PtyTerminal } from "./PtyTerminal";
import { CoreAgents } from "./CoreAgents";
import { eveClient, formatPickup, isTauri } from "./lib/eve-client";
import type { EveRunHistoryEntry } from "./lib/eve-client";

export type AgentFilter = AgentStatus | "all";
type Props = {
	query: string;
	setQuery: (q: string) => void;
	toast: (m: string) => void;
	go: (s: "agents" | "run" | "monitoring") => void;
	alerts: boolean;
	setAlerts: (v: boolean) => void;
	dense: boolean;
	setDense: (v: boolean) => void;
	chatPref: boolean;
	setChatPref: (v: boolean) => void;
	onSeeBlocked: () => void;
	agentFilter: AgentFilter;
	setAgentFilter: (f: AgentFilter) => void;
	openAgent: string | null;
	setOpenAgent: (id: string | null) => void;
	theme: "dark" | "light";
	/** Sous-Agents via eve-client : réel (Tauri) ou mock étiqueté. Pyramides : nouveautés fictives. */
	agents: Agent[];
	agentsDetail: string;
	agentsReal: boolean;
};
const match = (q: string, ...parts: string[]) =>
	!q.trim() || parts.join(" ").toLowerCase().includes(q.trim().toLowerCase());
/** Priorité d'affichage : bloqués, puis échecs, en cours, terminés. */
const priority: Record<AgentStatus, number> = {
	blocked: 0,
	failed: 1,
	running: 2,
	done: 3,
};
const byPriority = (a: Agent, b: Agent) =>
	priority[a.status] - priority[b.status];
const refreshToast = (toast: Props["toast"]) => () =>
	toast("Mesures fictives : aucun rafraîchissement réel dans le template.");

/** Avancement agrégé : un parent vaut la moyenne arrondie de ses enfants directs, une feuille son champ progress (backend de suivi futur). */
const nodeProgress = (n: AgentTreeNode): number =>
	n.children?.length
		? Math.round(n.children.reduce((acc, c) => acc + nodeProgress(c), 0) / n.children.length)
		: n.progress;
const flattenNodes = (n: AgentTreeNode): AgentTreeNode[] => [
	n,
	...(n.children ?? []).flatMap(flattenNodes),
];

/** Vue Pyramide (Eve Run) : plan → voies → commandes, mêmes plans actifs que Sous-Agents. */
const runStatusMeta: Record<RunCommandStatus, { label: string; tone: Tone }> = {
	pending: { label: "En attente", tone: "neutral" },
	running: { label: "En cours", tone: "info" },
	done: { label: "Terminée", tone: "success" },
	failed: { label: "Échouée", tone: "error" },
};
/** Agrégats recalculés par l'UI : voie = moyenne de ses commandes, plan = moyenne de ses voies. */
const laneProgress = (lane: RunLane): number =>
	lane.commands.length
		? Math.round(
				lane.commands.reduce((acc, c) => acc + c.progress, 0) /
					lane.commands.length,
			)
		: 0;
const runPlanProgress = (plan: RunPlanCard): number =>
	plan.lanes.length
		? Math.round(
				plan.lanes.reduce((acc, l) => acc + laneProgress(l), 0) /
					plan.lanes.length,
			)
		: 0;
const runCounters = (plan: RunPlanCard): Record<RunCommandStatus, number> => {
	const counters: Record<RunCommandStatus, number> = {
		pending: 0,
		running: 0,
		done: 0,
		failed: 0,
	};
	for (const lane of plan.lanes)
		for (const c of lane.commands) counters[c.status] += 1;
	return counters;
};
const runPlanMatches = (plan: RunPlanCard, q: string): boolean =>
	match(q, plan.title, plan.task) ||
	plan.lanes.some(
		(lane) =>
			match(q, lane.name, lane.task) ||
			lane.commands.some((c) =>
				match(
					q,
					c.command,
					c.task,
					c.worker,
					runStatusMeta[c.status].label,
				),
			),
	);
const laneStatus = (lane: RunLane): RunCommandStatus =>
	lane.commands.some((c) => c.status === "running")
		? "running"
		: lane.commands.some((c) => c.status === "failed")
			? "failed"
			: lane.commands.some((c) => c.status === "pending")
				? "pending"
				: "done";


/**
 * Navigation ciblée depuis la Vue d'ensemble : le clic sur une mini-carte
 * mémorise l'élément exact (nœud agent ou commande Eve Run), puis la section
 * cible, au montage, force la vue Pyramide, déplie les ancêtres, scrolle
 * jusqu'à l'élément, le surligne temporairement et lui donne le focus.
 * État module (pas de backend) : les sections sont démontées à la navigation.
 */
type NavTargetKind = "agent-node" | "run-command";
let pendingNavTarget: { kind: NavTargetKind; id: string } | null = null;
const requestNavTarget = (kind: NavTargetKind, id: string) => {
	pendingNavTarget = { kind, id };
};
function useNavHighlight(kind: NavTargetKind, reveal: (id: string) => void) {
	const [highlight, setHighlight] = useState<string | null>(null);
	const revealRef = useRef(reveal);
	revealRef.current = reveal;
	useEffect(() => {
		if (pendingNavTarget?.kind !== kind) return;
		const { id } = pendingNavTarget;
		revealRef.current(id);
		setHighlight(id);
		let raf2 = 0;
		const raf1 = requestAnimationFrame(() => {
			raf2 = requestAnimationFrame(() => {
				// Consommé seulement ici : en StrictMode (dev), le premier
				// montage est nettoyé avant ce frame, le second rejoue.
				if (pendingNavTarget?.id === id) pendingNavTarget = null;
				const el = document.querySelector<HTMLElement>(
					`[data-nav-target="${kind}:${id}"]`,
				);
				if (!el) return;
				const reduced = window.matchMedia(
					"(prefers-reduced-motion: reduce)",
				).matches;
				el.scrollIntoView({
					behavior: reduced ? "auto" : "smooth",
					block: "center",
				});
				el.focus({ preventScroll: true });
			});
		});
		const timer = window.setTimeout(() => setHighlight(null), 2800);
		return () => {
			cancelAnimationFrame(raf1);
			cancelAnimationFrame(raf2);
			window.clearTimeout(timer);
		};
	}, [kind]);
	return highlight;
}

export function Overview({
	query,
	setQuery,
	toast,
	go,
	alerts,
	onSeeBlocked,
	agents,
	agentsReal,
}: Props) {
	const running = agents.filter((a) => a.status === "running").length;
	const doneAgents = agents.filter((a) => a.status === "done");
	const failed = agents.filter((a) => a.status === "failed").length;
	const blockedAgents = agents.filter((a) => a.status === "blocked");
	const blocked = blockedAgents[0];
	const avgDone = doneAgents.length
		? doneAgents.reduce((s, a) => s + a.durationSec, 0) / doneAgents.length
		: 0;
	const shownPlans = agentPlans.filter(
		(p) =>
			match(query, p.title, p.root.task) ||
			flattenNodes(p.root).some((n) => match(query, n.name, n.role, n.task)),
	);
	const shownRunPlans = runPlans.filter((p) => runPlanMatches(p, query));
	const shownLanes = lanes.filter((l) =>
		match(query, l.name, l.state, l.detail),
	);
	const shownSteps = nextSteps.filter((s) => match(query, s.label, s.detail));
	return (
		<div className='stack'>
			{alerts && blocked && (
				<div className='alert'>
					<TriangleAlert size={18} aria-hidden='true' />
					<p>
						<strong>
							{blockedAgents.length} agent{blockedAgents.length > 1 ? "s" : ""}{" "}
							bloqué{blockedAgents.length > 1 ? "s" : ""} :
						</strong>{" "}
						{blocked.name} — {blocked.lastStep.toLowerCase()}.
					</p>
					<button type='button' className='btn' onClick={onSeeBlocked}>
						Voir le blocage
					</button>
				</div>
			)}
			<div className='kpi-grid'>
				<Kpi
					label='Agents en cours'
					value={String(running)}
					detail={agentsReal ? `${agents.length} agents suivis (réel)` : "données fictives (mock)"}
				/>
				<Kpi
					label='Terminés aujourd’hui'
					value={String(doneAgents.length)}
					detail={agentsReal ? "statuts réels terminés" : "rapports validés (fictif)"}
				/>
				<Kpi
					label='Échecs'
					value={String(failed)}
					detail={`${blockedAgents.length} bloqué${blockedAgents.length > 1 ? "s" : ""} en plus`}
					tone={failed > 0 ? "error" : undefined}
				/>
				<Kpi
					label='Durée moyenne'
					value={formatDuration(avgDone)}
					detail='par agent terminé'
				/>
			</div>
			<div className='grid-2'>
				<Panel
					title='Plans actifs — mini-pyramide (nouveauté fictive)'
					action={
						<button
							type='button'
							className='btn btn-ghost panel-action'
							onClick={() => go("agents")}
						>
							Tout voir
						</button>
					}
				>
					{shownPlans.length ? (
						<ul className='rows'>
							{shownPlans.map((plan) => {
								const nodes = flattenNodes(plan.root);
								const pct = nodeProgress(plan.root);
								const count = (s: AgentStatus) =>
									nodes.filter((n) => n.status === s).length;
								return (
									<li key={plan.id}>
										<button
											type='button'
											className='row-btn mini-pyramid-row'
											onClick={() => {
										requestNavTarget("agent-node", plan.root.id);
										go("agents");
									}}
											aria-label={`Voir ${plan.root.name} du plan ${plan.title} dans Sous-Agents (pyramide)`}
										>
											<span className='mini-pyramid-main'>
												<span className='mini-pyramid-head'>
													<strong className='mini-pyramid-title'>{plan.title}</strong>
													<StatusBadge status={plan.status} />
												</span>
												<span className='muted small'>
													<span className='num'>{count("running")}</span> en cours ·{" "}
													<span className='num'>{count("blocked")}</span> bloqué
													{count("blocked") > 1 ? "s" : ""} ·{" "}
													<span className='num'>{count("done")}</span> terminé
													{count("done") > 1 ? "s" : ""}
													{count("failed") ? (
														<>
															{" "}· <span className='num'>{count("failed")}</span> échec
															{count("failed") > 1 ? "s" : ""}
														</>
													) : null}
												</span>
												<span className='mini-pyramid-task'>{plan.root.task}</span>
												<span className='pyramid-progress-row'>
													<ProgressBar
														value={pct}
														label={`Progression du plan ${plan.title}`}
													/>
													<strong className='num pyramid-pct'>{pct} %</strong>
												</span>
											</span>
										</button>
									</li>
								);
							})}
						</ul>
					) : (
						<EmptyState
							title='Aucun plan actif ne correspond'
							detail='Essayez un autre terme de recherche.'
							onReset={() => setQuery("")}
						/>
					)}
				</Panel>
				<Panel
					title='Eve Run — plans actifs (nouveauté fictive)'
					action={
						<button
							type='button'
							className='btn btn-ghost panel-action'
							onClick={() => go("run")}
						>
							Tout voir
						</button>
					}
				>
					{shownRunPlans.length ? (
						<ul className='rows'>
							{shownRunPlans.map((plan) => {
								const pct = runPlanProgress(plan);
								const counters = runCounters(plan);
								const current = plan.lanes
									.flatMap((l) => l.commands)
									.find((c) => c.status === "running");
								return (
									<li key={plan.id}>
										<button
											type='button'
											className='row-btn mini-pyramid-row'
											onClick={() => {
										const target = current ?? plan.lanes[0]?.commands[0];
										if (target) requestNavTarget("run-command", target.id);
										go("run");
									}}
											aria-label={`Voir ${current ? `la commande en cours de ${current.worker}` : "la première commande"} du plan ${plan.title} dans Eve Run (pyramide)`}
										>
											<span className='mini-pyramid-main'>
												<span className='mini-pyramid-head'>
													<strong className='mini-pyramid-title'>
														{plan.title}
													</strong>
													<StatusBadge status={plan.status} />
												</span>
												<span className='muted small'>
													<span className='num'>{counters.pending}</span> en
													attente · <span className='num'>{counters.running}</span>{" "}
													en cours · <span className='num'>{counters.done}</span>{" "}
													terminée{counters.done > 1 ? "s" : ""} ·{" "}
													<span className='num'>{counters.failed}</span> échouée
													{counters.failed > 1 ? "s" : ""}
												</span>
												<span className='mini-pyramid-task'>
													{current ? (
														<>
															<strong>Exécuté par {current.worker}</strong> · En cours :{" "}
															{current.task} — <span className='mono'>{current.command}</span>
														</>
													) : (
														"Aucune commande en cours"
													)}
												</span>
												<span className='pyramid-progress-row'>
													<ProgressBar
														value={pct}
														label={`Progression Eve Run du plan ${plan.title}`}
													/>
													<strong className='num pyramid-pct'>{pct} %</strong>
												</span>
											</span>
										</button>
									</li>
								);
							})}
						</ul>
					) : (
						<EmptyState
							title='Aucun plan Eve Run ne correspond'
							detail='Essayez un autre terme de recherche.'
							onReset={() => setQuery("")}
						/>
					)}
				</Panel>
			</div>
			<Panel
				title='Monitoring VM (aperçu)'
				action={
					<span className='panel-actions'>
						<button
							type='button'
							className='btn btn-ghost panel-action'
							onClick={refreshToast(toast)}
						>
							Rafraîchir
						</button>
						<button
							type='button'
							className='btn btn-ghost panel-action'
							onClick={() => go("monitoring")}
						>
							Détail
						</button>
					</span>
				}
			>
				<div className='gauge-grid'>
					{gauges.slice(0, 3).map((g) => (
						<Gauge
							key={g.label}
							label={g.label}
							value={g.value}
							detail={g.detail}
						/>
					))}
				</div>
				<p className='muted small gauge-foot'>
					{metrics.freshness} · données fictives du template.
				</p>
			</Panel>
			<div className='grid-2'>
				<Panel
					title='Voies Eve Run (fictif)'
					action={
						<button
							type='button'
							className='btn btn-ghost panel-action'
							onClick={() => go("run")}
						>
							Tout voir
						</button>
					}
				>
					{shownLanes.length ? (
						<ul className='rows'>
							{shownLanes.map((l) => (
								<li key={l.name} className='row'>
									<span className='row-main'>
										<strong>{l.name}</strong>
										<span className='muted ellipsis' title={l.detail}>
											{l.detail}
										</span>
									</span>
									<ToneBadge tone={l.state === "Libre" ? "success" : "info"}>
										{l.state}
									</ToneBadge>
								</li>
							))}
						</ul>
					) : (
						<p className='muted'>Aucune voie ne correspond à la recherche.</p>
					)}
				</Panel>
				<Panel title='Prochaines étapes'>
					{shownSteps.length ? (
						<ul className='rows'>
							{shownSteps.map((s) => (
								<li key={s.label} className='row'>
									<span className='row-main'>
										<strong className='ellipsis' title={s.label}>
											{s.label}
										</strong>
										<span className='muted ellipsis' title={s.detail}>
											{s.detail}
										</span>
									</span>
								</li>
							))}
						</ul>
					) : (
						<p className='muted'>Aucune étape ne correspond à la recherche.</p>
					)}
				</Panel>
			</div>
		</div>
	);
}
const filters: { id: AgentFilter; label: string }[] = [
	{ id: "all", label: "Tous" },
	{ id: "running", label: "En cours" },
	{ id: "done", label: "Terminés" },
	{ id: "failed", label: "Échecs" },
	{ id: "blocked", label: "Bloqués" },
];

/** Vue Pyramide : une carte par plan actif, coordinateur → superviseurs → workers. */
const countNodes = (n: AgentTreeNode): { total: number; done: number } =>
	(n.children ?? []).reduce(
		(acc, c) => {
			const sub = countNodes(c);
			return { total: acc.total + sub.total, done: acc.done + sub.done };
		},
		{ total: 1, done: n.status === "done" ? 1 : 0 },
	);
const collectIds = (n: AgentTreeNode): string[] => [
	n.id,
	...(n.children ?? []).flatMap(collectIds),
];
/** Chemin d'ancêtres (racine incluse, cible exclue) pour déplier avant scroll ciblé. */
const agentAncestors = (
	n: AgentTreeNode,
	id: string,
	trail: string[] = [],
): string[] | null =>
	n.id === id
		? trail
		: (n.children ?? []).reduce<string[] | null>(
				(acc, c) => acc ?? agentAncestors(c, id, [...trail, n.id]),
				null,
			);
const nodeMatches = (n: AgentTreeNode, q: string): boolean =>
	match(q, n.name, n.role, n.task) || (n.children ?? []).some((c) => nodeMatches(c, q));

function PyramidNode({
	node,
	expanded,
	toggle,
	highlight,
}: {
	node: AgentTreeNode;
	expanded: Set<string>;
	toggle: (id: string) => void;
	highlight: string | null;
}) {
	const hasChildren = !!node.children?.length;
	const open = expanded.has(node.id);
	const pct = nodeProgress(node);
	return (
		<li className='pyramid-node'>
			<div
				className={`pyramid-row${highlight === node.id ? " nav-highlight" : ""}`}
				data-nav-target={`agent-node:${node.id}`}
				tabIndex={-1}
				role='group'
				aria-label={`${node.name} — ${node.task}`}
			>
				{hasChildren ? (
					<button
						type='button'
						className='btn pyramid-toggle'
						aria-expanded={open}
						aria-controls={`pyramid-children-${node.id}`}
						aria-label={`${open ? "Replier" : "Déplier"} ${node.name}`}
						onClick={() => toggle(node.id)}
					>
						<ChevronDown
							size={16}
							aria-hidden='true'
							className={open ? "chev open" : "chev"}
						/>
					</button>
				) : (
					<span className='pyramid-toggle-spacer' aria-hidden='true' />
				)}
				<span className='pyramid-main'>
					<strong className='pyramid-name'>{node.name}</strong>
					<span className='muted small'>
						{node.role} · début <span className='num'>{node.started}</span>
					</span>
					<span className='pyramid-task'>{node.task}</span>
					<span className='pyramid-progress-row'>
						<ProgressBar value={pct} label={`Progression de la tâche de ${node.name}`} />
						<strong className='num pyramid-pct'>{pct} %</strong>
					</span>
				</span>
				<StatusBadge status={node.status} />
			</div>
			{hasChildren && open && (
				<ul className='pyramid-children' id={`pyramid-children-${node.id}`}>
					{node.children!.map((c) => (
						<PyramidNode
								key={c.id}
								node={c}
								expanded={expanded}
								toggle={toggle}
								highlight={highlight}
							/>
					))}
				</ul>
			)}
		</li>
	);
}

function PyramidCard({
	plan,
	expanded,
	toggle,
	highlight,
}: {
	plan: AgentPlanCard;
	expanded: Set<string>;
	toggle: (id: string) => void;
	highlight: string | null;
}) {
	const { total, done } = countNodes(plan.root);
	const pct = nodeProgress(plan.root);
	const titleId = `pyramid-title-${plan.id}`;
	return (
		<article className='panel pyramid-card' aria-labelledby={titleId}>
			<div className='pyramid-head'>
				<h3 id={titleId} className='pyramid-title'>
					{plan.title}
				</h3>
				<StatusBadge status={plan.status} />
			</div>
			<div className='row-between pyramid-progress-label'>
				<span className='muted'>
					Progression du plan (agrégat des nœuds) ·{" "}
					<span className='num'>
						{done}/{total}
					</span>{" "}
					nœuds terminés
				</span>
				<strong className='num'>{pct} %</strong>
			</div>
			<ProgressBar value={pct} label={`Progression de ${plan.title}`} />
			<ul className='pyramid-tree'>
				<PyramidNode
					node={plan.root}
					expanded={expanded}
					toggle={toggle}
					highlight={highlight}
				/>
			</ul>
		</article>
	);
}

export function Agents({
	query,
	setQuery,
	toast,
	agentFilter,
	setAgentFilter,
	openAgent,
	setOpenAgent,
	agents,
	agentsDetail,
	agentsReal,
}: Props) {
	const [view, setView] = useState<"pyramid" | "list">("pyramid");
	const [expanded, setExpanded] = useState<Set<string>>(
		() => new Set(agentPlans.flatMap((p) => collectIds(p.root))),
	);
	const toggleNode = (id: string) =>
		setExpanded((prev) => {
			const next = new Set(prev);
			if (next.has(id)) next.delete(id);
			else next.add(id);
			return next;
		});
	const highlight = useNavHighlight("agent-node", (id) => {
		setView("pyramid");
		const plan = agentPlans.find((p) =>
			flattenNodes(p.root).some((n) => n.id === id),
		);
		if (plan)
			setExpanded(
				(prev) =>
					new Set([
						...prev,
						...(agentAncestors(plan.root, id) ?? []),
						id,
					]),
			);
	});
	const shownPlans = agentPlans.filter(
		(p) => match(query, p.title) || nodeMatches(p.root, query),
	);
	const list = agents
		.filter(
			(a) =>
				(agentFilter === "all" || a.status === agentFilter) &&
				match(query, a.name, a.task, a.worktree, a.branch),
		)
		.sort(byPriority);
	const reset = () => {
		setAgentFilter("all");
		setQuery("");
	};
	return (
		<div className='stack'>
			<CoreAgents />
			<p className='muted small'>
				{agentsDetail} Pyramide template ci-dessous : nouveauté fictive, aucun
				branchement de suivi réel. Liste :{" "}
				{agentsReal ? "agents réels en lecture seule." : "repli mock étiqueté."}
			</p>
			<div className='pyramid-toolbar'>
				<div
					className='filter-bar'
					role='group'
					aria-label='Choisir la vue des sous-agents'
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
							onClick={() =>
								setExpanded(
									new Set(agentPlans.flatMap((p) => collectIds(p.root))),
								)
							}
						>
							Tout déplier
						</button>
						<button
							type='button'
							className='btn pyramid-action-btn'
							onClick={() => setExpanded(new Set())}
						>
							Tout replier
						</button>
					</span>
				)}
			</div>
			{view === "pyramid" ? (
				shownPlans.length ? (
					shownPlans.map((p) => (
						<PyramidCard
							key={p.id}
							plan={p}
							expanded={expanded}
							toggle={toggleNode}
							highlight={highlight}
						/>
					))
				) : (
					<Panel title='Plans actifs'>
						<EmptyState
							title='Aucun plan actif ne correspond'
							detail='Essayez un autre terme de recherche.'
							onReset={() => setQuery("")}
						/>
					</Panel>
				)
			) : (
				<>
			<div
				className='filter-bar'
				role='group'
				aria-label='Filtrer les agents par statut'
			>
				{filters.map((f) => {
					const n =
						f.id === "all"
							? agents.length
							: agents.filter((a) => a.status === f.id).length;
					return (
						<button
							key={f.id}
							type='button'
							className={`chip${agentFilter === f.id ? " active" : ""}`}
							aria-pressed={agentFilter === f.id}
							onClick={() => setAgentFilter(f.id)}
						>
							{f.label} <span className='num muted'>{n}</span>
						</button>
					);
				})}
			</div>
			<Panel
				title={agentsReal ? "Agents (réel)" : "Agents (mock étiqueté)"}
				action={
					<span className='muted small num'>
						{list.length} agent{list.length > 1 ? "s" : ""}
					</span>
				}
			>
				{list.length ? (
					<ul className='rows'>
						{list.map((a) => (
							<li key={a.id} className='agent-item'>
								<button
									type='button'
									className='row row-btn'
									aria-expanded={openAgent === a.id}
									aria-controls={`agent-detail-${a.id}`}
									onClick={() => setOpenAgent(openAgent === a.id ? null : a.id)}
								>
									<span className='row-main'>
										<strong className='ellipsis' title={a.name}>
											{a.name}
										</strong>
										<span className='muted ellipsis' title={a.task}>
											{a.task}
										</span>
									</span>
									<span className='muted num nowrap'>
										{formatDuration(a.durationSec)}
									</span>
									<StatusBadge status={a.status} />
									<ChevronDown
										size={16}
										aria-hidden='true'
										className={openAgent === a.id ? "chev open" : "chev"}
									/>
								</button>
								{openAgent === a.id && (
									<div className='detail' id={`agent-detail-${a.id}`}>
										<div className='row-between'>
											<span className='muted'>Progression</span>
											<strong className='num'>{a.progress} %</strong>
										</div>
										<ProgressBar
											value={a.progress}
											label={`Progression de ${a.name}`}
										/>
										<dl className='kv'>
											<div>
												<dt>Tâche</dt>
												<dd>{a.task}</dd>
											</div>
											<div>
												<dt>Dernière étape</dt>
												<dd>{a.lastStep}</dd>
											</div>
											<div>
												<dt>Parent</dt>
												<dd>{a.parent}</dd>
											</div>
											<div>
												<dt>Démarré à</dt>
												<dd className='num'>{a.started}</dd>
											</div>
											<div>
												<dt>Durée</dt>
												<dd className='num'>{formatDuration(a.durationSec)}</dd>
											</div>
											<div>
												<dt>{agentsReal ? "Worktree" : "Worktree (fictif)"}</dt>
												<dd className='mono'>{a.worktree}</dd>
											</div>
											<div>
												<dt>{agentsReal ? "Branche" : "Branche (fictive)"}</dt>
												<dd className='mono'>{a.branch}</dd>
											</div>
										</dl>
										<button
											type='button'
											className='btn'
											onClick={() =>
												toast(
													agentsReal
										? `Journal de « ${a.name} » non branché au prototype : Sous-Agents en lecture seule.`
										: `Action simulée : journal de « ${a.name} » (template, aucune donnée réelle).`,
												)
											}
										>
											Voir le journal
										</button>
									</div>
								)}
							</li>
						))}
					</ul>
				) : (
					<EmptyState
						title='Aucun agent dans ce filtre'
						detail='Le filtre et la recherche ne donnent aucun résultat.'
						onReset={reset}
					/>
				)}
			</Panel>
				</>
			)}
		</div>
	);
}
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
	return <Panel title="Lanceur Eve Run (réel)" action={isTauri()
		? <ToneBadge tone="success">Executor v5</ToneBadge>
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
			<ul className="rows">{history.map(h => <li key={h.id} className="row">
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
				(sortie longue incluse), aucun branchement de suivi réel. Seul le
				lanceur ci-dessus est réel.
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
type VmRun = {
	id: number;
	command: string;
	exitCode: number;
	duration: string;
	time: string;
	stopped?: boolean;
};
const VM_PRESETS = ["hostname", "uptime", "df -h", "free -h", "sleep 10"];
const VM_RUNNING_LINE = "Exécution simulée en cours…";
/** Résultats 100 % fictifs : aucune commande réelle n'est exécutée dans le template. */
function simulatedResult(command: string): {
	output: string;
	exitCode: number;
	delayMs: number;
} {
	const key = command.trim().replace(/\s+/g, " ").toLowerCase();
	const sleep = key.match(/^sleep (\d{1,2})$/);
	if (sleep)
		return {
			output: "(attente simulée terminée)",
			exitCode: 0,
			delayMs: Math.min(Number(sleep[1]), 15) * 1000,
		};
	switch (key) {
		case "hostname":
			return { output: "eve-vm-template", exitCode: 0, delayMs: 700 };
		case "uptime":
			return {
				output:
					" 11:58:04 up 6 days,  4:12,  1 user,  load average: 1,24, 0,98, 0,76",
				exitCode: 0,
				delayMs: 800,
			};
		case "df -h":
		case "df":
			return {
				output:
					"Sys. de fichiers  Taille  Util.  Dispo  Uti%  Monté sur\n/dev/vda1           100G    71G    29G   71%  /\ntmpfs               3,0G   1,2M   3,0G    1%  /run",
				exitCode: 0,
				delayMs: 900,
			};
		case "free -h":
		case "free":
			return {
				output:
					"               total   utilisé   libre   partagé  tamp/cache  disponible\nMem:           6,0Gi     3,5Gi   0,8Gi     0,1Gi       1,7Gi       2,5Gi\nSwap:          4,0Gi     0,5Gi   3,5Gi",
				exitCode: 0,
				delayMs: 900,
			};
		case "whoami":
			return {
				output: "eve (utilisateur fictif du template)",
				exitCode: 0,
				delayMs: 700,
			};
		default:
			return {
				output:
					"commande non reconnue dans la simulation : " +
					command.trim() +
					"\nEssayez hostname, uptime, df -h, free -h ou sleep 10.",
				exitCode: 127,
				delayMs: 700,
			};
	}
}
const formatSimDuration = (ms: number) =>
	(ms / 1000).toFixed(1).replace(".", ",") + " s";
const nowTime = () =>
	new Date().toLocaleTimeString("fr-FR", {
		hour: "2-digit",
		minute: "2-digit",
		second: "2-digit",
	});

/** Onglet Commandes : exécution entièrement simulée, données fictives. */
function VmSimulation() {
	const [input, setInput] = useState("hostname");
	const [output, setOutput] = useState(
		"$ hostname\neve-vm-template\n$ uptime\n 10:21:04 up 6 days,  4:12,  1 user,  load average: 1,24, 0,98, 0,76",
	);
	const [history, setHistory] = useState<VmRun[]>([
		{ id: 2, command: "uptime", exitCode: 0, duration: "0,4 s", time: "10:21" },
		{
			id: 1,
			command: "hostname",
			exitCode: 0,
			duration: "0,3 s",
			time: "10:21",
		},
	]);
	const [running, setRunning] = useState<string | null>(null);
	const timer = useRef<number | null>(null);
	const startedAt = useRef(0);
	const nextId = useRef(3);
	useEffect(
		() => () => {
			if (timer.current !== null) window.clearTimeout(timer.current);
		},
		[],
	);
	const record = (command: string, exitCode: number, stopped = false) => {
		const entry: VmRun = {
			id: nextId.current++,
			command,
			exitCode,
			duration: formatSimDuration(performance.now() - startedAt.current),
			time: nowTime(),
			stopped,
		};
		setHistory((h) => [entry, ...h].slice(0, 8));
	};
	const execute = (raw: string) => {
		const command = raw.trim();
		if (!command || running) return;
		setInput(command);
		setRunning(command);
		setOutput((prev) => prev + "\n$ " + command + "\n" + VM_RUNNING_LINE);
		startedAt.current = performance.now();
		const result = simulatedResult(command);
		timer.current = window.setTimeout(() => {
			timer.current = null;
			setOutput((prev) =>
				prev.replace(
					"\n" + VM_RUNNING_LINE,
					result.output ? "\n" + result.output : "",
				),
			);
			record(command, result.exitCode);
			setRunning(null);
		}, result.delayMs);
	};
	const stop = () => {
		if (!running || timer.current === null) return;
		window.clearTimeout(timer.current);
		timer.current = null;
		setOutput((prev) =>
			prev.replace(
				"\n" + VM_RUNNING_LINE,
				"\n^C\nExécution simulée arrêtée par l’utilisateur.",
			),
		);
		record(running, 130, true);
		setRunning(null);
	};
	return (
		<>
			<p className='muted small vm-note'>
				Simulation du template : aucune commande réelle n’est exécutée, sorties
				et durées fictives. Exemples sûrs ci-dessous, ou saisie libre reconnue
				par la simulation.
			</p>
			<div
				className='vm-presets'
				role='group'
				aria-label='Exemples de commandes simulées'
			>
				{VM_PRESETS.map((p) => (
					<button
						key={p}
						type='button'
						className='chip mono vm-preset'
						disabled={running !== null}
						onClick={() => execute(p)}
					>
						{p}
						{p === "sleep 10" ? " (longue)" : ""}
					</button>
				))}
			</div>
			<form
				className='vm-form'
				onSubmit={(e) => {
					e.preventDefault();
					execute(input);
				}}
			>
				<label className='vm-label' htmlFor='vm-console-input'>
					Commande à exécuter (simulation)
				</label>
				<div className='vm-form-row'>
					<input
						id='vm-console-input'
						className='vm-input mono'
						value={input}
						onChange={(e) => setInput(e.target.value)}
						disabled={running !== null}
						autoComplete='off'
						spellCheck={false}
						placeholder='hostname'
						aria-describedby='vm-console-output'
					/>
					<button
						type='submit'
						className='btn btn-accent vm-btn'
						disabled={running !== null || !input.trim()}
					>
						<Play size={16} aria-hidden='true' />
						Exécuter
					</button>
					{running !== null && (
						<button type='button' className='btn vm-btn vm-stop' onClick={stop}>
							<Square size={15} aria-hidden='true' />
							Arrêter
						</button>
					)}
				</div>
			</form>
			<p className='muted small vm-status' aria-live='polite'>
				{running !== null
					? "Exécution simulée en cours : " + running
					: "Console simulée prête."}
			</p>
			<pre
				id='vm-console-output'
				className='vm-output'
				role='log'
				aria-live='polite'
				aria-label='Sortie de la console VM (simulation)'
				tabIndex={0}
			>
				{output}
			</pre>
			<h3>Historique des commandes simulées</h3>
			<ul className='rows'>
				{history.map((r) => (
					<li key={r.id} className='row vm-history-row'>
						<span className='row-main'>
							<span className='mono ellipsis' title={r.command}>
								{r.command}
							</span>
							<span className='muted num'>
								{r.time} · durée {r.duration}
								{r.stopped ? " · arrêtée" : ""}
							</span>
						</span>
						<ToneBadge tone={r.exitCode === 0 ? "success" : "error"}>
							code {r.exitCode}
						</ToneBadge>
					</li>
				))}
			</ul>
		</>
	);
}

type VmTab = "commandes" | "pty";
const VM_TABS: { id: VmTab; label: string }[] = [
	{ id: "commandes", label: "Commandes (simulation)" },
	{ id: "pty", label: "Shell PTY (réel)" },
];

/** Carte Monitoring VM : simulation existante et shell PTY réel, en onglets. Les deux restent montés (historique et session préservés). */
export function VmConsole({ theme }: { theme: "dark" | "light" }) {
	const [tab, setTab] = useState<VmTab>("commandes");
	const tabRefs = useRef<(HTMLButtonElement | null)[]>([]);
	const selectTab = (index: number, focus = false) => {
		const next = VM_TABS[(index + VM_TABS.length) % VM_TABS.length];
		setTab(next.id);
		if (focus) tabRefs.current[VM_TABS.indexOf(next)]?.focus();
	};
	const onTabKey = (e: KeyboardEvent, index: number) => {
		if (e.key === "ArrowRight") {
			e.preventDefault();
			selectTab(index + 1, true);
		} else if (e.key === "ArrowLeft") {
			e.preventDefault();
			selectTab(index - 1, true);
		} else if (e.key === "Home") {
			e.preventDefault();
			selectTab(0, true);
		} else if (e.key === "End") {
			e.preventDefault();
			selectTab(VM_TABS.length - 1, true);
		}
	};
	return (
		<Panel
			title='Console VM'
			action={
				tab === "pty" ? (
					<ToneBadge tone='success'>Shell réel</ToneBadge>
				) : (
					<ToneBadge tone='warning'>Simulation du template</ToneBadge>
				)
			}
		>
			<div
				className='vm-tabs'
				role='tablist'
				aria-label='Console VM : simulation ou shell réel'
			>
				{VM_TABS.map((t, i) => (
					<button
						key={t.id}
						type='button'
						role='tab'
						id={"vm-tab-" + t.id}
						ref={(el) => {
							tabRefs.current[i] = el;
						}}
						className={"chip vm-tab" + (tab === t.id ? " active" : "")}
						aria-selected={tab === t.id}
						aria-controls={"vm-panel-" + t.id}
						tabIndex={tab === t.id ? 0 : -1}
						onClick={() => selectTab(i)}
						onKeyDown={(e) => onTabKey(e, i)}
					>
						{t.label}
					</button>
				))}
			</div>
			<div
				role='tabpanel'
				id='vm-panel-commandes'
				aria-labelledby='vm-tab-commandes'
				hidden={tab !== "commandes"}
			>
				<VmSimulation />
			</div>
			<div
				role='tabpanel'
				id='vm-panel-pty'
				aria-labelledby='vm-tab-pty'
				hidden={tab !== "pty"}
			>
				<PtyTerminal theme={theme} active={tab === "pty"} />
			</div>
		</Panel>
	);
}
export function Monitoring({ query, setQuery, toast, theme }: Props) {
	const shownGauges = gauges.filter((g) => match(query, g.label, g.detail));
	const showCpu = match(query, "CPU", "Historique CPU");
	const showRam = match(query, "RAM", "Historique RAM");
	const nothing = shownGauges.length === 0 && !showCpu && !showRam;
	return (
		<div className='stack'>
			<p className='muted'>
				{metrics.freshness} · données fictives du template.
			</p>
			{nothing ? (
				<Panel title='Ressources de la VM'>
					<EmptyState
						title='Aucune jauge ne correspond'
						detail='Essayez CPU, RAM, Disque ou Swap.'
						onReset={() => setQuery("")}
					/>
				</Panel>
			) : (
				<>
					<Panel
						title='Ressources de la VM'
						action={
							<button
								type='button'
								className='btn btn-ghost panel-action'
								onClick={refreshToast(toast)}
							>
								Rafraîchir
							</button>
						}
					>
						{shownGauges.length ? (
							<div className='gauge-grid'>
								{shownGauges.map((g) => (
									<Gauge
										key={g.label}
										label={g.label}
										value={g.value}
										detail={g.detail}
									/>
								))}
							</div>
						) : (
							<p className='muted'>
								Aucune jauge ne correspond à la recherche.
							</p>
						)}
						<dl className='kv gauge-foot'>
							<div>
								<dt>Uptime</dt>
								<dd className='num'>{metrics.uptime}</dd>
							</div>
							<div>
								<dt>Load average</dt>
								<dd className='num'>{metrics.load}</dd>
							</div>
							<div>
								<dt>Processus</dt>
								<dd className='num'>{metrics.processes}</dd>
							</div>
							<div>
								<dt>GPU</dt>
								<dd>Aucun GPU détecté sur la VM</dd>
							</div>
						</dl>
					</Panel>
					{(showCpu || showRam) && (
						<div className='grid-2'>
							{showCpu && (
								<Panel title='Historique CPU'>
									<Sparkline
										data={metrics.cpuHistory}
										label='Historique CPU fictif'
									/>
									<p className='muted small'>
										Trait de seuil à 85 % · dernière heure (fictif)
									</p>
								</Panel>
							)}
							{showRam && (
								<Panel title='Historique RAM'>
									<Sparkline
										data={metrics.ramHistory}
										label='Historique RAM fictif'
									/>
									<p className='muted small'>
										Trait de seuil à 85 % · dernière heure (fictif)
									</p>
								</Panel>
							)}
						</div>
					)}
				</>
			)}
			<VmConsole theme={theme} />
		</div>
	);
}
export function PanelSection({
	query,
	setQuery,
	toast,
	alerts,
	setAlerts,
	dense,
	setDense,
	chatPref,
	setChatPref,
}: Props) {
	const entries: [string, string][] = [
		...configEntries,
		[
			"Chat ouvert au démarrage",
			chatPref
				? "Oui (préférence enregistrée)"
				: "Non (préférence enregistrée)",
		],
		["Densité", dense ? "Compacte" : "Selon variante"],
		["Alertes de blocage", alerts ? "Activées" : "Désactivées"],
	];
	const shownEntries = entries.filter(([k, v]) => match(query, k, v));
	const shownFiles = configFiles.filter((f) => match(query, f));
	const shownSkills = skills.filter((s) =>
		match(query, s.name, s.detail, s.status),
	);
	const shownTools = tools.filter((t) => match(query, t.name, t.version));
	const nothing =
		!shownEntries.length &&
		!shownFiles.length &&
		!shownSkills.length &&
		!shownTools.length;
	const skillTone = (status: string): Tone =>
		status === "Actif" ? "success" : "neutral";
	return (
		<div className='stack'>
			<p className='alert alert-info'>
				{isTauri()
					? "Panneau en lecture seule : valeurs fictives du template, aucun fichier de configuration lu ni modifié. Sous-Agents (Liste), Eve Run (lanceur) et chat sont réels ; pyramides fictives étiquetées."
					: "Template en lecture seule : valeurs fictives, aucun fichier réel lu ni modifié. Les réglages ci-dessous agissent sur l’interface du template."}
			</p>
			{nothing && (
				<Panel title='Panneau Eve'>
					<EmptyState
						title='Aucun élément ne correspond'
						detail='Essayez un autre terme de recherche.'
						onReset={() => setQuery("")}
					/>
				</Panel>
			)}
			<div className='grid-2'>
				<Panel title='Configuration (lecture)'>
					{shownEntries.length ? (
						<dl className='kv'>
							{shownEntries.map(([k, v]) => (
								<div key={k}>
									<dt>{k}</dt>
									<dd>{v}</dd>
								</div>
							))}
						</dl>
					) : (
						<p className='muted'>
							Aucune entrée de configuration ne correspond.
						</p>
					)}
					<h3>Fichiers de configuration</h3>
					{shownFiles.length ? (
						<ul className='rows'>
							{shownFiles.map((f) => (
								<li key={f} className='row'>
									<span className='mono'>{f}</span>
									<button
										type='button'
										className='btn btn-ghost panel-action'
										onClick={() =>
											toast(`Lecture simulée de ${f} : contenu non affiché.`)
										}
									>
										Ouvrir
									</button>
								</li>
							))}
						</ul>
					) : (
						<p className='muted'>Aucun fichier ne correspond.</p>
					)}
				</Panel>
				<div className='stack'>
					<Panel title='Réglages'>
						<ul className='rows'>
							<li className='row'>
								<span className='row-main'>
									<strong>Chat ouvert au démarrage</strong>
									<span className='muted'>
										Préférence enregistrée, effet au prochain chargement
									</span>
								</span>
								<Toggle
									label='Chat ouvert au démarrage'
									checked={chatPref}
									onChange={(v) => {
										setChatPref(v);
										toast(
											`Chat au démarrage : ${v ? "ouvert" : "fermé"} au prochain chargement.`,
										);
									}}
								/>
							</li>
							<li className='row'>
								<span className='row-main'>
									<strong>Alertes de blocage</strong>
									<span className='muted'>
										Bandeau vue d’ensemble et pastille du haut
									</span>
								</span>
								<Toggle
									label='Alertes de blocage'
									checked={alerts}
									onChange={(v) => {
										setAlerts(v);
										toast(
											`Alertes de blocage : ${v ? "activées" : "désactivées"}.`,
										);
									}}
								/>
							</li>
							<li className='row'>
								<span className='row-main'>
									<strong>Densité compacte</strong>
									<span className='muted'>
										Paddings et hauteurs réduits immédiatement
									</span>
								</span>
								<Toggle
									label='Densité compacte'
									checked={dense}
									onChange={(v) => {
										setDense(v);
										toast(
											`Densité compacte : ${v ? "activée" : "désactivée"}.`,
										);
									}}
								/>
							</li>
						</ul>
					</Panel>
					<Panel title='Skills installés'>
						{shownSkills.length ? (
							<ul className='rows'>
								{shownSkills.map((s) => (
									<li key={s.name} className='row'>
										<span className='row-main'>
											<span className='mono ellipsis' title={s.name}>
												{s.name}
											</span>
											<span className='muted'>{s.detail}</span>
										</span>
										<ToneBadge tone={skillTone(s.status)}>{s.status}</ToneBadge>
									</li>
								))}
							</ul>
						) : (
							<p className='muted'>Aucun skill ne correspond.</p>
						)}
					</Panel>
					<Panel title='Outils'>
						{shownTools.length ? (
							<ul className='rows'>
								{shownTools.map((t) => (
									<li key={t.name} className='row'>
										<span>{t.name}</span>
										<span className='mono muted'>{t.version}</span>
									</li>
								))}
							</ul>
						) : (
							<p className='muted'>Aucun outil ne correspond.</p>
						)}
					</Panel>
				</div>
			</div>
		</div>
	);
}

type PlanFilter =
	| "all"
	| "actifs"
	| "a_faire"
	| "parques"
	| "termines"
	| "a_trancher";
const planStatusMeta: Record<
	PlanStatus,
	{ label: string; tone: Tone; filter: Exclude<PlanFilter, "all"> }
> = {
	actif: { label: "Actif", tone: "info", filter: "actifs" },
	en_cours: { label: "En cours", tone: "info", filter: "actifs" },
	a_faire: { label: "À faire", tone: "neutral", filter: "a_faire" },
	parque: { label: "Parqué", tone: "warning", filter: "parques" },
	termine: { label: "Terminé", tone: "success", filter: "termines" },
	a_trancher: { label: "À trancher", tone: "warning", filter: "a_trancher" },
	en_attente_decision: {
		label: "En attente de décision",
		tone: "warning",
		filter: "a_trancher",
	},
};
const planFilters: { id: PlanFilter; label: string }[] = [
	{ id: "all", label: "Tous" },
	{ id: "actifs", label: "Actifs" },
	{ id: "a_faire", label: "À faire" },
	{ id: "parques", label: "Parqués" },
	{ id: "termines", label: "Terminés" },
	{ id: "a_trancher", label: "À trancher" },
];
const flattenPlans = (nodes: PlanNode[]): PlanNode[] =>
	nodes.flatMap((n) => [n, ...flattenPlans(n.children ?? [])]);
const planLevel = (depth: number) =>
	depth === 0
		? "Plan racine"
		: depth === 1
			? "Sous-plan"
			: depth === 2
				? "Étape"
				: `Point (niveau ${depth + 1})`;
type PrunedPlan = { node: PlanNode; children: PrunedPlan[] };
/**
 * Recherche + filtre dans tout l’arbre : un nœud reste visible s’il correspond,
 * si un descendant correspond (ancêtres conservés), ou s’il descend d’un nœud
 * trouvé par la recherche et passe le filtre de statut.
 */
function prunePlans(
	nodes: PlanNode[],
	query: string,
	filter: PlanFilter,
	ancestorFound = false,
): PrunedPlan[] {
	const out: PrunedPlan[] = [];
	for (const node of nodes) {
		const meta = planStatusMeta[node.status];
		const found = match(
			query,
			node.title,
			meta.label,
			node.priority ?? "",
			node.dependency ?? "",
			node.progress ?? "",
			node.source ?? "",
			node.updated ?? "",
			node.description ?? "",
		);
		const children = prunePlans(
			node.children ?? [],
			query,
			filter,
			ancestorFound || (query.trim() !== "" && found),
		);
		const self =
			(filter === "all" || meta.filter === filter) && (found || ancestorFound);
		if (self || children.length) out.push({ node, children });
	}
	return out;
}
const prunedIds = (items: PrunedPlan[]): string[] =>
	items.flatMap((i) => [i.node.id, ...prunedIds(i.children)]);
const prunedBranchIds = (items: PrunedPlan[]): string[] =>
	items.flatMap((i) => [
		...(i.children.length ? [i.node.id] : []),
		...prunedBranchIds(i.children),
	]);

function PlanTreeNode({
	item,
	depth,
	expanded,
	toggle,
	detailOpen,
	toggleDetail,
}: {
	item: PrunedPlan;
	depth: number;
	expanded: Set<string>;
	toggle: (id: string) => void;
	detailOpen: Set<string>;
	toggleDetail: (id: string) => void;
}) {
	const { node, children } = item;
	const meta = planStatusMeta[node.status];
	const isOpen = expanded.has(node.id);
	const showDetail = detailOpen.has(node.id);
	const hasDetail = Boolean(node.description || node.source || node.updated);
	const metaParts = [
		planLevel(depth),
		node.priority,
		node.dependency ? `Bloqué par : ${node.dependency}` : undefined,
		node.progress ? `Progression : ${node.progress}` : undefined,
		children.length
			? `${children.length} sous-élément${children.length > 1 ? "s" : ""}`
			: undefined,
	].filter(Boolean);
	return (
		<li className='plan-node'>
			<div className='plan-row'>
				{children.length ? (
					<button
						type='button'
						className='btn btn-ghost plan-toggle'
						aria-expanded={isOpen}
						aria-controls={`plan-children-${node.id}`}
						aria-label={`${isOpen ? "Replier" : "Déplier"} ${node.title}`}
						title={`${isOpen ? "Replier" : "Déplier"} ${node.title}`}
						onClick={() => toggle(node.id)}
					>
						<ChevronDown
							size={16}
							aria-hidden='true'
							className={isOpen ? "chev open" : "chev"}
						/>
					</button>
				) : (
					<span className='plan-toggle-spacer' aria-hidden='true' />
				)}
				<div className='plan-main'>
					<p className='plan-title'>
						<strong>{node.title}</strong>
						<ToneBadge tone={meta.tone}>{meta.label}</ToneBadge>
					</p>
					<p className='muted small plan-meta'>{metaParts.join(" · ")}</p>
					{hasDetail && showDetail && (
						<div className='plan-detail' id={`plan-detail-${node.id}`}>
							{node.description && <p>{node.description}</p>}
							{(node.source || node.updated) && (
								<dl className='kv plan-kv'>
									{node.source && (
										<div>
											<dt>Source</dt>
											<dd className='mono'>{node.source}</dd>
										</div>
									)}
									{node.updated && (
										<div>
											<dt>Mis à jour</dt>
											<dd className='num'>{node.updated}</dd>
										</div>
									)}
								</dl>
							)}
						</div>
					)}
				</div>
				{hasDetail && (
					<button
						type='button'
						className='btn btn-ghost panel-action plan-detail-btn'
						aria-expanded={showDetail}
						aria-controls={`plan-detail-${node.id}`}
						aria-label={`${showDetail ? "Masquer" : "Afficher"} le détail de ${node.title}`}
						onClick={() => toggleDetail(node.id)}
					>
						{showDetail ? "Masquer" : "Détail"}
					</button>
				)}
			</div>
			{children.length > 0 && isOpen && (
				<ul className='plan-children' id={`plan-children-${node.id}`}>
					{children.map((child) => (
						<PlanTreeNode
							key={child.node.id}
							item={child}
							depth={depth + 1}
							expanded={expanded}
							toggle={toggle}
							detailOpen={detailOpen}
							toggleDetail={toggleDetail}
						/>
					))}
				</ul>
			)}
		</li>
	);
}

/** Section Plans : instantané daté du 24 décembre 2026, recherche et filtres locaux à la section. */
export function Plans() {
	const [query, setQuery] = useState("");
	const [filter, setFilter] = useState<PlanFilter>("all");
	const [expanded, setExpanded] = useState<Set<string>>(
		() => new Set(plans.map((p) => p.id)),
	);
	const [detailOpen, setDetailOpen] = useState<Set<string>>(new Set());
	const all = flattenPlans(plans);
	const countFor = (f: PlanFilter) =>
		f === "all"
			? all.length
			: all.filter((n) => planStatusMeta[n.status].filter === f).length;
	const rootsActive = plans.filter(
		(p) => planStatusMeta[p.status].filter === "actifs",
	).length;
	const tree = prunePlans(plans, query, filter);
	const visibleCount = prunedIds(tree).length;
	const branchIds = prunedBranchIds(tree);
	const branchKey = branchIds.join(",");
	const searching = query.trim() !== "" || filter !== "all";
	// Recherche/filtre : ancêtres des résultats dépliés d’office. Retour au défaut : racines dépliées.
	useEffect(() => {
		setExpanded(
			new Set(
				searching
					? branchKey.split(",").filter(Boolean)
					: plans.map((p) => p.id),
			),
		);
	}, [searching, branchKey]);
	const toggleIn = (set: Set<string>, id: string) => {
		const next = new Set(set);
		if (next.has(id)) next.delete(id);
		else next.add(id);
		return next;
	};
	const reset = () => {
		setQuery("");
		setFilter("all");
	};
	return (
		<div className='stack'>
			<p className='alert alert-info'>
				<span>
					<strong>Instantané du 24 décembre 2026</strong> — pas une
					synchronisation live. Les statuts ci-dessous valent à cette date ; ils
					ne se mettent pas à jour tout seuls.
				</span>
			</p>
			<div className='kpi-grid'>
				<Kpi
					label='Plans racines'
					value={String(plans.length)}
					detail={`${all.length} nœuds tous niveaux`}
				/>
				<Kpi
					label='Actifs / en cours'
					value={String(countFor("actifs"))}
					detail={`dont ${rootsActive} plans racines, tous niveaux`}
				/>
				<Kpi
					label='Parqués'
					value={String(countFor("parques"))}
					detail='tous niveaux, points inclus'
				/>
				<Kpi
					label='Terminés'
					value={String(countFor("termines"))}
					detail='tous niveaux'
				/>
			</div>
			<div className='plan-toolbar'>
				<label className='plan-search'>
					<Search size={16} aria-hidden='true' />
					<span className='sr-only'>Rechercher dans les plans</span>
					<input
						type='search'
						value={query}
						onChange={(e) => setQuery(e.target.value)}
						placeholder='Rechercher dans les plans…'
						aria-label='Rechercher dans les plans'
					/>
				</label>
				{query && (
					<button type='button' className='btn' onClick={() => setQuery("")}>
						Effacer la recherche
					</button>
				)}
			</div>
			<div
				className='filter-bar'
				role='group'
				aria-label='Filtrer les plans par statut'
			>
				{planFilters.map((f) => (
					<button
						key={f.id}
						type='button'
						className={`chip${filter === f.id ? " active" : ""}`}
						aria-pressed={filter === f.id}
						onClick={() => setFilter(f.id)}
					>
						{f.label} <span className='num muted'>{countFor(f.id)}</span>
					</button>
				))}
			</div>
			<Panel
				title='Arbre des plans'
				className='plan-panel'
				action={
					<span className='panel-actions'>
						<button
							type='button'
							className='btn btn-ghost panel-action'
							onClick={() => setExpanded(new Set(branchIds))}
						>
							Tout déplier
						</button>
						<button
							type='button'
							className='btn btn-ghost panel-action'
							onClick={() => setExpanded(new Set())}
						>
							Tout replier
						</button>
					</span>
				}
			>
				<p className='muted small plan-count' role='status' aria-live='polite'>
					{searching
						? `${visibleCount} nœud${visibleCount > 1 ? "s" : ""} retenu${visibleCount > 1 ? "s" : ""} par la recherche ou le filtre, ancêtres compris, sur ${all.length} dans l’instantané (ancêtres dépliés).`
						: `${all.length} nœud${all.length > 1 ? "s" : ""} dans l’instantané, racines dépliées par défaut, niveaux profonds repliés.`}
				</p>
				{tree.length ? (
					<ul className='plan-tree'>
						{tree.map((item) => (
							<PlanTreeNode
								key={item.node.id}
								item={item}
								depth={0}
								expanded={expanded}
								toggle={(id) => setExpanded((s) => toggleIn(s, id))}
								detailOpen={detailOpen}
								toggleDetail={(id) => setDetailOpen((s) => toggleIn(s, id))}
							/>
						))}
					</ul>
				) : (
					<EmptyState
						title='Aucun plan ne correspond'
						detail='La recherche et le filtre de statut ne donnent aucun résultat dans l’arbre.'
						onReset={reset}
					/>
				)}
			</Panel>
		</div>
	);
}
