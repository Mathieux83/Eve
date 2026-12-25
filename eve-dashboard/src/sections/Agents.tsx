import { filters } from "./shared";
import { useState } from "react";
import { ChevronDown } from "lucide-react";
import { agentPlans } from "../data";
import type { AgentPlanCard } from "../data";
import type { AgentTreeNode } from "../data";
import { EmptyState } from "../components";
import { Panel } from "../components";
import { ProgressBar } from "../components";
import { StatusBadge } from "../components";
import { formatDuration } from "../components";
import { CoreAgents } from "../CoreAgents";
import type { Props } from "./shared";
import { match } from "./shared";
import { byPriority } from "./shared";
import { nodeProgress } from "./shared";
import { flattenNodes } from "./shared";
import { useNavHighlight } from "./shared";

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
			<CoreAgents query={query} setQuery={setQuery} />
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
