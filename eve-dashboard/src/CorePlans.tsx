/**
 * Section Plans live (étape 4) : arbre plan -> étape -> point branché sur
 * Eve Core en push WSS (canal "plans", zéro polling), lecture seule.
 * L'état vient du store publié par la connexion monitor de la sidebar
 * (toujours montée) : snapshot + deltas node_changed/imported/purged
 * mettent l'UI à jour sans refresh. Sans snapshot Core, repli instantané
 * du 24 décembre 2026, étiqueté non-live. Progression officielle Core
 * (points prouvés) affichée telle quelle, estimation déclarée séparée.
 */
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ChevronDown, Search } from "lucide-react";
import { EmptyState, Kpi, Panel, ProgressBar, ToneBadge } from "./components";
import type { Tone } from "./components";
import { plans as fallbackSnapshot } from "./data";
import {
	fallbackPlanNodes,
	matchPlanSourceFile,
	getCorePlansState,
	isDoneUnproven,
	planAncestors,
	planKindLabel,
	planNodeStatusLabel,
	planProgressExplanation,
	planStatusLabel,
	prunePlanTree,
	subscribeCorePlans,
	type CorePlanNode,
	type CorePlansState,
	type PlanSourceFile,
	type PrunedPlanNode,
} from "./lib/eve-core-plans";
import { PlanSourcePanel } from "./CorePlanSource";
import { isIphoneMode } from "./lib/iphone-mode";
import {
	getCoreRegistryCards,
	subscribeCoreRegistry,
	type CoreAgentCard,
} from "./lib/eve-core-agents";
import {
	consumeNavTarget,
	peekNavTarget,
	revealNavTarget,
	subscribeNavTarget,
} from "./lib/nav-target";

const statusTone: Record<string, Tone> = {
	actif: "info",
	en_cours: "info",
	a_faire: "neutral",
	parque: "warning",
	termine: "success",
	a_trancher: "warning",
	en_attente_decision: "warning",
	bloque: "error",
	failed: "error",
};

const STATUS_ORDER = [
	"actif",
	"en_cours",
	"a_faire",
	"bloque",
	"a_trancher",
	"en_attente_decision",
	"parque",
	"termine",
	"failed",
];

function fmtDate(value: string | null | undefined): string | null {
	if (!value) return null;
	const date = new Date(value);
	if (Number.isNaN(date.getTime())) return value;
	return date.toLocaleString("fr-FR", {
		timeZone: "Europe/Paris",
		day: "2-digit",
		month: "2-digit",
		year: "numeric",
		hour: "2-digit",
		minute: "2-digit",
	});
}

function flatten(plans: CorePlanNode[]): CorePlanNode[] {
	return plans.flatMap((n) => [n, ...flatten(n.children ?? [])]);
}

function agentLabel(node: CorePlanNode, cards: CoreAgentCard[]): string | null {
	if (node.agent_id === null || node.agent_id === undefined) return null;
	const card = cards.find((c) => c.agent_id === node.agent_id);
	return card ? `${card.name} · ID ${node.agent_id}` : `ID ${node.agent_id}`;
}

function PlanTreeNode({
	item,
	expanded,
	toggle,
	detailOpen,
	toggleDetail,
	cards,
	byId,
	sourceFiles,
	onOpenSource,
}: {
	item: PrunedPlanNode;
	expanded: Set<string>;
	toggle: (id: string) => void;
	detailOpen: Set<string>;
	toggleDetail: (id: string) => void;
	cards: CoreAgentCard[];
	byId: Map<string, CorePlanNode>;
	sourceFiles: PlanSourceFile[];
	onOpenSource: (file: PlanSourceFile) => void;
}) {
	const { node, children } = item;
	const isOpen = expanded.has(node.id);
	const showDetail = detailOpen.has(node.id);
	const agent = agentLabel(node, cards);
	const deps = (node.depends_on ?? []).map(
		(id) => byId.get(id)?.title ?? id,
	);
	const metaParts = [
		planKindLabel(node.kind),
		node.project_id ? `Projet ${node.project_id}` : undefined,
		agent ? `Agent lié : ${agent}` : undefined,
		node.priority ?? undefined,
		deps.length ? `Bloqué par : ${deps.join(", ")}` : undefined,
		node.dependency ? `Dépendance : ${node.dependency}` : undefined,
		children.length
			? `${children.length} sous-élément${children.length > 1 ? "s" : ""}`
			: undefined,
	].filter(Boolean);
	const detailRows: Array<[string, string]> = [
		["Type", planKindLabel(node.kind)],
		["Statut", planNodeStatusLabel(node)],
		...(isDoneUnproven(node)
			? [["Preuve", "aucune — terminé importé/déclaré, non compté dans la progression officielle"] as [string, string]]
			: []),
		...(node.project_id ? [["Projet", node.project_id] as [string, string]] : []),
		...(agent
			? [[
					"Agent lié (ID permanent)",
					node.task_id ? `${agent} · tâche ${node.task_id}` : agent,
				] as [string, string]]
			: []),
		...(node.source ? [["Source", node.source] as [string, string]] : []),
		...(fmtDate(node.source_updated_at)
			? [["Source mise à jour", fmtDate(node.source_updated_at)!] as [string, string]]
			: []),
		...(fmtDate(node.created_at)
			? [["Créé", fmtDate(node.created_at)!] as [string, string]]
			: []),
		...(fmtDate(node.updated_at)
			? [["Mis à jour", fmtDate(node.updated_at)!] as [string, string]]
			: []),
		...(fmtDate(node.finished_at)
			? [["Terminé le", fmtDate(node.finished_at)!] as [string, string]]
			: []),
		...(node.proof ? [["Preuve", node.proof] as [string, string]] : []),
		...(deps.length
			? [["Dépendances", deps.join(" · ")] as [string, string]]
			: []),
		...(node.dependency
			? [["Dépendance (texte)", node.dependency] as [string, string]]
			: []),
		...(node.priority ? [["Priorité", node.priority] as [string, string]] : []),
		["ID du nœud", node.id],
	];
	return (
		<li className="plan-node">
			<div
				className="plan-row"
				tabIndex={-1}
				data-nav-target={`plan-node:${node.id}`}
			>
				{children.length ? (
					<button
						type="button"
						className="btn btn-ghost plan-toggle"
						aria-expanded={isOpen}
						aria-controls={`plan-children-${node.id}`}
						aria-label={`${isOpen ? "Replier" : "Déplier"} ${node.title}`}
						title={`${isOpen ? "Replier" : "Déplier"} ${node.title}`}
						onClick={() => toggle(node.id)}
					>
						<ChevronDown
							size={16}
							aria-hidden="true"
							className={isOpen ? "chev open" : "chev"}
						/>
					</button>
				) : (
					<span className="plan-toggle-spacer" aria-hidden="true" />
				)}
				<div className="plan-main">
					<p className="plan-title">
						<strong>{node.title}</strong>
						<ToneBadge
							tone={isDoneUnproven(node) ? "warning" : (statusTone[node.status] ?? "neutral")}
						>
							{planNodeStatusLabel(node)}
						</ToneBadge>
					</p>
					<p className="muted small plan-meta">{metaParts.join(" · ")}</p>
					{node.progress_official_pct !== null ? (
						<div className="plan-progress">
							<ProgressBar
								value={node.progress_official_pct}
								label={`Progression officielle de ${node.title} : ${planProgressExplanation(node)}`}
							/>
							<span className="muted small num">
								{planProgressExplanation(node)}
								{node.declared_progress_pct !== null &&
								node.declared_progress_pct !== undefined
									? ` · estimation déclarée ${node.declared_progress_pct} % (séparée)`
									: ""}
							</span>
						</div>
					) : (
						<p className="muted small plan-meta">
							{planProgressExplanation(node)}
							{node.declared_progress_pct !== null &&
							node.declared_progress_pct !== undefined
								? ` · estimation déclarée ${node.declared_progress_pct} % (séparée)`
								: ""}
							{node.progress_note ? ` · ${node.progress_note}` : ""}
						</p>
					)}
					{showDetail && (
						<div className="plan-detail" id={`plan-detail-${node.id}`}>
							{node.description && <p>{node.description}</p>}
							<dl className="kv plan-kv">
								{detailRows.map(([label, value]) => (
									<div key={label}>
										<dt>{label}</dt>
										<dd className={label === "Source" || label === "ID du nœud" ? "mono" : undefined}>
											{value}
										</dd>
									</div>
								))}
							</dl>
							{node.source && (() => {
								const file = matchPlanSourceFile(sourceFiles, node);
								return file ? (
									<button type="button" className="btn btn-ghost panel-action"
										data-testid={`plan-node-source-${node.id}`} onClick={() => onOpenSource(file)}>
										Voir / modifier le fichier source déclaré ({file.file_name})
									</button>
								) : (
									<p className="muted small">Source « {node.source} » non déclarée dans
										EVE_CORE_PLANS_FILES (ou ambiguë) : pas d'édition directe, voir la
										liste des fichiers source déclarés ci-dessous.</p>
								);
							})()}
						</div>
					)}
				</div>
				<button
					type="button"
					className="btn btn-ghost panel-action plan-detail-btn"
					aria-expanded={showDetail}
					aria-controls={`plan-detail-${node.id}`}
					aria-label={`${showDetail ? "Masquer" : "Afficher"} le détail de ${node.title}`}
					onClick={() => toggleDetail(node.id)}
				>
					{showDetail ? "Masquer" : "Détail"}
				</button>
			</div>
			{children.length > 0 && isOpen && (
				<ul className="plan-children" id={`plan-children-${node.id}`}>
					{children.map((child) => (
						<PlanTreeNode
							key={child.node.id}
							item={child}
							expanded={expanded}
							toggle={toggle}
							detailOpen={detailOpen}
							toggleDetail={toggleDetail}
							cards={cards}
							byId={byId}
							sourceFiles={sourceFiles}
							onOpenSource={onOpenSource}
						/>
					))}
				</ul>
			)}
		</li>
	);
}

export function Plans() {
	const [state, setState] = useState<CorePlansState>(() => getCorePlansState());
	const [cards, setCards] = useState<CoreAgentCard[]>(() => getCoreRegistryCards());
	const [query, setQuery] = useState("");
	const [project, setProject] = useState("all");
	const [status, setStatus] = useState("all");
	const [expanded, setExpanded] = useState<Set<string>>(new Set());
	const [detailOpen, setDetailOpen] = useState<Set<string>>(new Set());
	const [sourceFiles, setSourceFiles] = useState<PlanSourceFile[]>([]);
	const [sourceOpen, setSourceOpen] = useState<{ key: string | null; nonce: number }>({ key: null, nonce: 0 });
	const onSourceFiles = useCallback((files: PlanSourceFile[]) => setSourceFiles(files), []);
	const onOpenSource = useCallback((file: PlanSourceFile) =>
		setSourceOpen((prev) => ({ key: file.source_key, nonce: prev.nonce + 1 })), []);
	const navHandled = useRef<string | null>(null);
	const [navTick, setNavTick] = useState(0);

	useEffect(() => subscribeCorePlans(setState), []);
	useEffect(
		() => subscribeNavTarget(() => setNavTick((t) => t + 1)),
		[],
	);
	useEffect(() => subscribeCoreRegistry(setCards), []);

	const fallback = useMemo(() => fallbackPlanNodes(fallbackSnapshot), []);
	const live = state.snapshotReceived;
	const displayPlans = live ? state.plans : fallback;
	const all = useMemo(() => flatten(displayPlans), [displayPlans]);
	const byId = useMemo(() => new Map(all.map((n) => [n.id, n])), [all]);
	const projects = useMemo(
		() =>
			[...new Set(all.map((n) => n.project_id).filter(Boolean) as string[])].sort(
				(a, b) => a.localeCompare(b, "fr"),
			),
		[all],
	);
	const statuses = useMemo(
		() => STATUS_ORDER.filter((s) => all.some((n) => n.status === s)),
		[all],
	);
	const tree = prunePlanTree(displayPlans, { query, project, status });
	const visibleCount = flatten(tree.map((i) => i.node)).length
		? tree.reduce((acc, i) => acc + 1 + countPruned(i.children), 0)
		: 0;
	const branchIds = collectBranchIds(tree);
	const branchKey = branchIds.join(",");
	const rootKey = displayPlans.map((p) => p.id).join(",");
	const searching = query.trim() !== "" || project !== "all" || status !== "all";

	// Recherche/filtre : ancêtres des résultats dépliés d'office. Sinon racines.
	useEffect(() => {
		if (navHandled.current) return;
		setExpanded(
			new Set(
				searching
					? branchKey.split(",").filter(Boolean)
					: rootKey.split(",").filter(Boolean),
			),
		);
	}, [searching, branchKey, rootKey]);

	// Navigation ciblée depuis la recherche globale : déplier les ancêtres,
	// ouvrir le détail, scroller et donner le focus au nœud exact.
	useEffect(() => {
		const target = peekNavTarget("plan-node");
		if (!target || navHandled.current === target) return;
		if (!byId.has(target)) return;
		navHandled.current = target;
		setQuery("");
		setProject("all");
		setStatus("all");
		setExpanded(new Set([...planAncestors(displayPlans, target), target]));
		setDetailOpen(new Set([target]));
		// Pas de cleanup : un delta live pendant ces 80 ms ne doit pas
		// annuler le reveal (navHandled protège des doublons).
		window.setTimeout(() => {
			if (revealNavTarget("plan-node", target)) {
				consumeNavTarget("plan-node", target);
			}
			navHandled.current = null;
		}, 80);
	}, [byId, displayPlans, navTick]);

	const toggleIn = (set: Set<string>, id: string) => {
		const next = new Set(set);
		if (next.has(id)) next.delete(id);
		else next.add(id);
		return next;
	};
	const reset = () => {
		setQuery("");
		setProject("all");
		setStatus("all");
	};
	const countFor = (s: string) =>
		s === "all" ? all.length : all.filter((n) => n.status === s).length;
	const proven = displayPlans.reduce((acc, p) => acc + p.proven_points, 0);
	const totalPoints = displayPlans.reduce((acc, p) => acc + p.total_points, 0);

	return (
		<div className="stack">
			{live && state.connected ? (
				<p className="alert alert-info" role="status">
					<span>
						<strong>Plans live Eve Core</strong> — push WSS, aucun polling,
						source déclarée éditable ci-dessous. {state.counts.nodes} nœuds · {state.counts.plans}{" "}
						racines · seq {state.seqHead}
						{fmtDate(state.generatedAt)
							? ` · snapshot ${fmtDate(state.generatedAt)}`
							: ""}
						{state.lastEvent ? ` · dernier événement ${state.lastEvent}` : ""}
						{state.lastPurged.length
							? ` · purgés : ${state.lastPurged.join(", ")}`
							: ""}
					</span>
				</p>
			) : live ? (
				<p className="alert" role="alert">
					<span>
						<strong>Core déconnecté</strong> — derniers plans reçus affichés,
						non-live
						{fmtDate(state.generatedAt)
							? ` (snapshot du ${fmtDate(state.generatedAt)})`
							: ""}
						. Reconnexion automatique en cours, aucun refresh nécessaire.
						{state.lastError ? ` Erreur : ${state.lastError}.` : ""}
					</span>
				</p>
			) : (
				<p className="alert" role="alert">
					<span>
						<strong>Instantané du 24 décembre 2026</strong> — repli étiqueté,
						pas une synchronisation live.{" "}
						{state.connected
							? "Connecté à Eve Core, snapshot Plans pas encore reçu."
							: "Eve Core déconnecté ou pas encore provisionné."}
						{state.lastError ? ` Erreur : ${state.lastError}.` : ""} Dès le
						snapshot Core reçu, cette section bascule en live sans refresh.
					</span>
				</p>
			)}
			<div className="kpi-grid">
				<Kpi
					label="Plans racines"
					value={String(displayPlans.length)}
					detail={`${all.length} nœuds tous niveaux${live ? " (Core)" : " (repli)"}`}
				/>
				<Kpi
					label="Actifs / en cours"
					value={String(countFor("actif") + countFor("en_cours"))}
					detail="tous niveaux, points inclus"
				/>
				<Kpi
					label="Bloqués / à trancher"
					value={String(
						countFor("bloque") + countFor("a_trancher") + countFor("en_attente_decision"),
					)}
					detail="décisions et blocages visibles"
				/>
				<Kpi
					label="Points prouvés"
					value={live ? `${proven}/${totalPoints}` : "—"}
					detail={
						live
							? "progression officielle Core, racines cumulées"
							: "aucune officielle inventée sur le repli"
					}
				/>
			</div>
			<div className="plan-toolbar">
				<label className="plan-search">
					<Search size={16} aria-hidden="true" />
					<span className="sr-only">Rechercher dans les plans</span>
					<input
						type="search"
						value={query}
						onChange={(e) => setQuery(e.target.value)}
						placeholder="Rechercher titre, projet, agent ID, source…"
						aria-label="Rechercher dans les plans"
					/>
				</label>
				<label className="plan-project">
					<span className="sr-only">Filtrer les plans par projet</span>
					<select
						value={project}
						onChange={(e) => setProject(e.target.value)}
						aria-label="Filtrer les plans par projet"
						disabled={!projects.length}
					>
						<option value="all">
							{projects.length ? "Tous les projets" : "Projet : repli sans projet"}
						</option>
						{projects.map((p) => (
							<option key={p} value={p}>
								{p}
							</option>
						))}
					</select>
				</label>
				{query && (
					<button type="button" className="btn" onClick={() => setQuery("")}>
						Effacer la recherche
					</button>
				)}
			</div>
			<div className="filter-bar" role="group" aria-label="Filtrer les plans par statut">
				<button
					type="button"
					className={`chip${status === "all" ? " active" : ""}`}
					aria-pressed={status === "all"}
					onClick={() => setStatus("all")}
				>
					Tous <span className="num muted">{countFor("all")}</span>
				</button>
				{statuses.map((s) => (
					<button
						key={s}
						type="button"
						className={`chip${status === s ? " active" : ""}`}
						aria-pressed={status === s}
						onClick={() => setStatus(s)}
					>
						{planStatusLabel(s)} <span className="num muted">{countFor(s)}</span>
					</button>
				))}
			</div>
			<Panel
				title={live ? "Arbre des plans (live Core)" : "Arbre des plans (repli instantané)"}
				className="plan-panel"
				action={
					<span className="panel-actions">
						<button
							type="button"
							className="btn btn-ghost panel-action"
							onClick={() => setExpanded(new Set(branchIds))}
						>
							Tout déplier
						</button>
						<button
							type="button"
							className="btn btn-ghost panel-action"
							onClick={() => setExpanded(new Set())}
						>
							Tout replier
						</button>
					</span>
				}
			>
				<p className="muted small plan-count" role="status" aria-live="polite">
					{searching
						? `${visibleCount} nœud${visibleCount > 1 ? "s" : ""} retenu${visibleCount > 1 ? "s" : ""} par la recherche ou les filtres, ancêtres compris, sur ${all.length} (ancêtres dépliés).`
						: `${all.length} nœuds, racines dépliées par défaut, niveaux profonds repliés.`}
				</p>
				{tree.length ? (
					<ul className="plan-tree">
						{tree.map((item) => (
							<PlanTreeNode
								key={item.node.id}
								item={item}
								expanded={expanded}
								toggle={(id) => setExpanded((s) => toggleIn(s, id))}
								detailOpen={detailOpen}
								toggleDetail={(id) => setDetailOpen((s) => toggleIn(s, id))}
								cards={cards}
								byId={byId}
								sourceFiles={sourceFiles}
								onOpenSource={onOpenSource}
							/>
						))}
					</ul>
				) : (
					<EmptyState
						title="Aucun plan ne correspond"
						detail="La recherche et les filtres projet/statut ne donnent aucun résultat dans l'arbre."
						onReset={reset}
					/>
				)}
			</Panel>
			{isIphoneMode() ? (
				<p className="muted small">iPhone lecture seule : arbre des plans seul, fichiers source non demandes (refus Core sans requete).</p>
			) : (
				<PlanSourcePanel openKey={sourceOpen.key} openNonce={sourceOpen.nonce}
					onFiles={onSourceFiles} />
			)}
		</div>
	);
}

function countPruned(items: PrunedPlanNode[]): number {
	return items.reduce((acc, i) => acc + 1 + countPruned(i.children), 0);
}

function collectBranchIds(items: PrunedPlanNode[]): string[] {
	return items.flatMap((i) => [
		...(i.children.length ? [i.node.id] : []),
		...collectBranchIds(i.children),
	]);
}
