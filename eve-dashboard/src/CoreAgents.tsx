/**
 * Cartes registre Eve Core (étape 2) : Liste et Pyramide lisent la même
 * source push (snapshot + deltas agents.*), progression officielle Core en
 * barre principale, estimation déclarée séparée et étiquetée (§10).
 * Lecture seule : aucune écriture depuis le dashboard ; sans jeton local,
 * état explicite (jamais de données inventées).
 */
import { useEffect, useMemo, useState } from "react";
import { ChevronDown } from "lucide-react";
import { Panel, ProgressBar, StatusBadge, ToneBadge } from "./components";
import { consumeNavTarget, peekNavTarget, revealNavTarget } from "./lib/nav-target";
import { loadCoreConfig, type CoreConfig } from "./lib/eve-core-config";
import {
	buildCoreTree,
	coreAgentMetaLine,
	connectCoreAgents,
	initialCoreAgentsState,
	type CoreAgentCard,
	type CoreAgentsState,
	type CoreTreeNode,
} from "./lib/eve-core-agents";

/**
 * Configuration Core provisionnée par Rust (`core_config`, fichier
 * `dashboard-pc.token` lu côté Rust) : un profil WebView2 vierge se
 * connecte sans injection dans le stockage local. Erreur de
 * provisionnement = état honnête affiché, jamais de repli silencieux.
 */
export function useCoreConfig(): { config: CoreConfig | null; configError: string | null } {
	const [config, setConfig] = useState<CoreConfig | null>(null);
	const [configError, setConfigError] = useState<string | null>(null);
	useEffect(() => {
		let alive = true;
		loadCoreConfig()
			.then((loaded) => {
				if (alive) setConfig(loaded);
			})
			.catch((error: unknown) => {
				if (alive) setConfigError(String(error));
			});
		return () => {
			alive = false;
		};
	}, []);
	return { config, configError };
}

function statusBadge(card: CoreAgentCard) {
	if (card.status === "idle") return <ToneBadge tone='neutral'>Libre</ToneBadge>;
	return <StatusBadge status={card.status} />;
}

function startedLabel(card: CoreAgentCard): string {
	if (!card.started_at) return "—";
	const date = new Date(card.started_at);
	if (Number.isNaN(date.getTime())) return card.started_at;
	return date.toLocaleString("fr-FR", {
		timeZone: "Europe/Paris",
		day: "2-digit",
		month: "2-digit",
		hour: "2-digit",
		minute: "2-digit",
	});
}

/** Carte complète §6.3, rendue à l'identique en Liste et en Pyramide. */
export function CoreAgentCardView({ card }: { card: CoreAgentCard }) {
	const official = card.progress_official_pct;
	return (
		<span className='core-agent-main'>
			<span className='core-agent-head'>
				<strong className='core-agent-name'>
					<span className='num muted'>ID {card.agent_id}</span> {card.name}
				</strong>
				{statusBadge(card)}
			</span>
			<span className='muted small'>
				{coreAgentMetaLine(card)}
				{card.parent ? ` · parent ${card.parent.name} (ID ${card.parent.agent_id})` : ""}
				{card.project_id ? ` · ${card.project_id}/${card.repo_id ?? ""}` : ""}
				{card.started_at ? ` · début ${startedLabel(card)}` : ""}
			</span>
			<span className='core-agent-job'>{card.job ?? "Aucune affectation active"}</span>
			{card.task && card.task !== card.job && (
				<span className='muted small'>Tâche : {card.task}</span>
			)}
			<span className='pyramid-progress-row'>
				{official === null ? (
					<span className='muted small'>Progression officielle : — (aucun point vérifiable)</span>
				) : (
					<>
						<ProgressBar
							value={official}
							label={`Progression officielle de ${card.name} : ${official} pour cent`}
						/>
						<strong className='num pyramid-pct'>{official} % officiel</strong>
					</>
				)}
			</span>
			<span className='muted small'>
				Points prouvés {card.points_proven_weight}/{card.points_total_weight}
				{card.validated ? " · validé" : ""}
				{card.frozen ? " · figé (blocked/failed)" : ""}
				{card.progress_estimate_pct !== null
					? ` · estimation déclarée ${card.progress_estimate_pct} % (séparée, non agrégée)`
					: ""}
			</span>
			{card.sub_worker_count > 0 && (
				<span className='muted small'>
					Sous-workers ({card.sub_worker_count}) :{" "}
					{card.sub_workers.map((w) => `${w.name} (${w.status})`).join(", ")}
				</span>
			)}
		</span>
	);
}

function CoreTreeNodeView({
	node,
	expanded,
	toggle,
	highlight,
}: {
	node: CoreTreeNode;
	expanded: Set<number>;
	toggle: (id: number) => void;
	highlight: string | null;
}) {
	const hasChildren = node.children.length > 0;
	const open = expanded.has(node.card.agent_id);
	return (
		<li className='pyramid-node'>
						<div
				className={`pyramid-row${highlight === String(node.card.agent_id) ? " nav-highlight" : ""}`}
				role='group'
				aria-label={`${node.card.name} - ${node.card.job ?? ""}`}
				data-nav-target={`core-agent:${node.card.agent_id}`}
				tabIndex={-1}
			>
				{hasChildren ? (
					<button
						type='button'
						className='btn pyramid-toggle'
						aria-expanded={open}
						aria-controls={`core-children-${node.card.agent_id}`}
						aria-label={`${open ? "Replier" : "Déplier"} ${node.card.name}`}
						onClick={() => toggle(node.card.agent_id)}
					>
						<ChevronDown size={16} aria-hidden='true' className={open ? "chev open" : "chev"} />
					</button>
				) : (
					<span className='pyramid-toggle-spacer' aria-hidden='true' />
				)}
				<CoreAgentCardView card={node.card} />
			</div>
			{hasChildren && open && (
				<ul className='pyramid-children' id={`core-children-${node.card.agent_id}`}>
					{node.children.map((child) => (
						<CoreTreeNodeView key={child.card.agent_id} node={child} expanded={expanded} toggle={toggle} highlight={highlight} />
					))}
				</ul>
			)}
		</li>
	);
}

export function CoreAgents() {
	const [state, setState] = useState<CoreAgentsState>(initialCoreAgentsState);
	const [view, setView] = useState<"pyramid" | "list">("pyramid");
	const [highlight, setHighlight] = useState<string | null>(null);
	const [expanded, setExpanded] = useState<Set<number>>(new Set());
	const { config, configError } = useCoreConfig();

	useEffect(() => {
		if (!config?.token) return;
		const connection = connectCoreAgents(config.url, config.clientId, config.token, 0, setState);
		return () => connection.close();
	}, [config]);

	const tree = useMemo(() => buildCoreTree(state.cards), [state.cards]);
	// Navigation ciblée depuis la Vue d'ensemble : vue Pyramide, ancêtres
	// dépliés, scroll, surbrillance, focus (cartes arrivées en push).
	useEffect(() => {
		const id = peekNavTarget("core-agent");
		if (!id || !state.cards.length) return;
		const target = state.cards.find((c) => String(c.agent_id) === id);
		if (!target) return;
		setView("pyramid");
		const ancestors = new Set<number>([target.agent_id]);
		let parentId = target.parent?.agent_id;
		while (parentId !== undefined && parentId !== null) {
			ancestors.add(parentId);
			parentId = state.cards.find((c) => c.agent_id === parentId)?.parent?.agent_id;
		}
		setExpanded((prev) => new Set([...prev, ...ancestors]));
		setHighlight(id);
		let raf2 = 0;
		const raf1 = requestAnimationFrame(() => {
			raf2 = requestAnimationFrame(() => {
				if (revealNavTarget("core-agent", id)) consumeNavTarget("core-agent", id);
			});
		});
		const timer = window.setTimeout(() => setHighlight(null), 2800);
		return () => {
			cancelAnimationFrame(raf1);
			cancelAnimationFrame(raf2);
			window.clearTimeout(timer);
		};
	}, [state.cards]);
	const active = state.cards.filter((c) => c.status !== "idle");
	const toggle = (id: number) =>
		setExpanded((prev) => {
			const next = new Set(prev);
			if (next.has(id)) next.delete(id);
			else next.add(id);
			return next;
		});
	// Pyramide dépliée par défaut dès que l'arbre arrive.
	useEffect(() => {
		if (tree.length && expanded.size === 0) {
			const ids = new Set<number>();
			const walk = (nodes: CoreTreeNode[]) =>
				nodes.forEach((n) => {
					ids.add(n.card.agent_id);
					walk(n.children);
				});
			walk(tree);
			setExpanded(ids);
		}
		// eslint-disable-next-line react-hooks/exhaustive-deps
	}, [tree.length]);

	return (
		<Panel
			title='Registre Eve Core (push, étape 2)'
			action={
				<span className='muted small num'>
					{state.connected ? `connecté · seq ${state.seqHead}` : "déconnecté"}
				</span>
			}
		>
			<p className='muted small'>
				Même source Core pour Liste et Pyramide : snapshot + deltas poussés, aucune
				progression calculée par l'interface. Lecture seule
				{state.writePolicy === "loopback_only_tls_pending"
					? " — écritures loopback authentifiées uniquement, certificat Tailscale en attente (D2)."
					: "."}
				{state.tls ? ` TLS : ${state.tls}.` : ""}
			</p>
			{configError ? (
				<p className='muted' role='alert'>
					Provisionnement Eve Core impossible : {configError}. Aucune carte inventée en
					attendant ; la liste v5 ci-dessous reste la source de secours.
				</p>
			) : !config ? (
				<p className='muted'>Provisionnement du jeton Eve Core par l'application…</p>
			) : !config.token ? (
				<p className='muted'>
					Aucun jeton Core (mode dev navigateur) : définissez <code>eve-core-token</code> dans
					le stockage local (client <code>dashboard-pc</code>, scope <code>agents:read</code>),
					puis rechargez. Dans l'exe, le jeton est lu par Rust depuis
					<code>dashboard-pc.token</code>. Aucune carte inventée en attendant.
				</p>
			) : state.lastError && !state.connected ? (
				<p className='muted' role='alert'>
					Eve Core injoignable ou refusé : {state.lastError}. Vérifiez le processus Core
					(port 2027) et le jeton ; la liste v5 ci-dessous reste la source de secours.
				</p>
			) : (
				<>
					<div className='filter-bar' role='group' aria-label='Choisir la vue du registre Core'>
						<button
							type='button'
							className={`chip pyramid-view-btn${view === "pyramid" ? " active" : ""}`}
							aria-pressed={view === "pyramid"}
							onClick={() => setView("pyramid")}
						>
							Pyramide Core
						</button>
						<button
							type='button'
							className={`chip pyramid-view-btn${view === "list" ? " active" : ""}`}
							aria-pressed={view === "list"}
							onClick={() => setView("list")}
						>
							Liste Core
						</button>
						<span className='muted small num'>
							{state.cards.length} identités · {active.length} affectation(s) active(s)
						</span>
					</div>
					{view === "pyramid" ? (
						tree.length ? (
							<ul className='pyramid-tree'>
								{tree.map((node) => (
									<CoreTreeNodeView
								key={node.card.agent_id}
								node={node}
								expanded={expanded}
								toggle={toggle}
								highlight={highlight}
							/>
								))}
							</ul>
						) : (
							<p className='muted'>Aucune affectation active dans le registre Core.</p>
						)
					) : (
						<ul className='rows'>
							{state.cards.map((card) => (
														<li
							key={card.agent_id}
							className={`agent-item core-agent-item${highlight === String(card.agent_id) ? " nav-highlight" : ""}`}
							data-nav-target={`core-agent:${card.agent_id}`}
							tabIndex={-1}
						>
									<CoreAgentCardView card={card} />
								</li>
							))}
						</ul>
					)}
				</>
			)}
		</Panel>
	);
}
