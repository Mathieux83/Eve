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
import { consumeNavTarget, peekNavTarget, revealNavTarget, subscribeNavTarget } from "./lib/nav-target";
import { loadCoreConfig, type CoreConfig } from "./lib/eve-core-config";
import { acquireCoreMonitor } from "./lib/eve-core-monitor";
import {
	agentJournal,
	buildCoreRegistryPyramid,
	coreAgentBadges,
	coreAgentFilterOptions,
	coreAgentMetaLine,
	filterCoreAgents,
	initialCoreAgentsState,
	searchCoreAgents,
	type CoreAgentCard,
	type CoreAgentFilters,
	type CoreAgentsState,
	type CoreRegistryGroup,
	type CoreRegistrySubgroup,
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
export function CoreAgentCardView({
	card,
	onJournal,
}: {
	card: CoreAgentCard;
	onJournal?: (card: CoreAgentCard) => void;
}) {
	const official = card.progress_official_pct;
	return (
		<span className='core-agent-main'>
			<span className='core-agent-head'>
				<strong className='core-agent-name'>
					<span className='num muted'>ID {card.agent_id}</span> {card.name}
				</strong>
				<span className='core-agent-badges'>
					{coreAgentBadges(card).map((badge, i) => (
						<ToneBadge key={badge} tone={i === 0 ? "info" : "neutral"}>
							{badge}
						</ToneBadge>
					))}
					{statusBadge(card)}
				</span>
			</span>
			<span className='muted small'>
				{coreAgentMetaLine(card)}
				{card.parent ? ` · parent ${card.parent.name} (ID ${card.parent.agent_id})` : ""}
				{card.project_id ? ` · ${card.project_id}/${card.repo_id ?? ""}` : ""}
				{card.started_at ? ` · début ${startedLabel(card)}` : ""}
			</span>
			<span className='core-agent-job'>{card.job ?? "Aucune affectation active"}</span>
			{(card.identity_loaded || (card.injected_skills?.length ?? 0) > 0) && (
				<span className='muted small'>
					{card.identity_loaded ? "Identit\u00e9 charg\u00e9e au spawn" : ""}
					{card.injected_skills?.length
						? `${card.identity_loaded ? " \u00b7 " : ""}skills inject\u00e9s : ${card.injected_skills.join(", ")}`
						: ""}
				</span>
			)}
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
			{onJournal && (
				<span>
					<button
						type='button'
						className='btn btn-ghost'
						onClick={() => onJournal(card)}
						aria-label={`Voir le journal Core de ${card.name} (ID ${card.agent_id})`}
					>
						Voir le journal
					</button>
				</span>
			)}
			{card.sub_worker_count > 0 && (
				<span className='muted small'>
					Sous-workers ({card.sub_worker_count}) :{" "}
					{card.sub_workers.map((w) => `${w.name} (${w.status})`).join(", ")}
				</span>
			)}
		</span>
	);
}

function RegistryCardRow({ card, highlight, onJournal }: { card: CoreAgentCard; highlight: string | null; onJournal: (c: CoreAgentCard) => void }) {
	return (
		<li className='pyramid-node'>
			<div
				className={`pyramid-row${highlight === String(card.agent_id) ? " nav-highlight" : ""}`}
				role='group'
				aria-label={`ID ${card.agent_id} ${card.name} - ${card.job ?? "libre, aucune affectation active"}`}
				data-nav-target={`core-agent:${card.agent_id}`}
				tabIndex={-1}
			>
				<span className='pyramid-toggle-spacer' aria-hidden='true' />
				<CoreAgentCardView card={card} onJournal={onJournal} />
			</div>
		</li>
	);
}

function RegistrySubgroupView({
	subgroup,
	collapsed,
	toggle,
	highlight,
	forceOpen,
	onJournal,
}: {
	subgroup: CoreRegistrySubgroup;
	collapsed: Set<string>;
	toggle: (key: string) => void;
	highlight: string | null;
	forceOpen: boolean;
	onJournal: (c: CoreAgentCard) => void;
}) {
	const open = forceOpen || !collapsed.has(subgroup.key);
	return (
		<li className='pyramid-node'>
			<div className='pyramid-row registry-group-row'>
				<button
					type='button'
					className='btn pyramid-toggle'
					aria-expanded={open}
					aria-controls={`core-sub-${subgroup.key.replace(/[^a-z0-9]+/gi, "-")}`}
					aria-label={`${open ? "Replier" : "Déplier"} ${subgroup.label}`}
					onClick={() => toggle(subgroup.key)}
				>
					<ChevronDown size={16} aria-hidden='true' className={open ? "chev open" : "chev"} />
				</button>
				<span className='registry-group-main'>
					<strong>{subgroup.label}</strong>
					<span className='muted small num'>
						{subgroup.cards.length} identité{subgroup.cards.length > 1 ? "s" : ""} ·{" "}
						{subgroup.active} active{subgroup.active > 1 ? "s" : ""} · {subgroup.free} libre
						{subgroup.free > 1 ? "s" : ""}
					</span>
				</span>
			</div>
			{open && (
				<ul className='pyramid-children' id={`core-sub-${subgroup.key.replace(/[^a-z0-9]+/gi, "-")}`}>
					{subgroup.cards.map((card) => (
						<RegistryCardRow key={card.agent_id} card={card} highlight={highlight} onJournal={onJournal} />
					))}
				</ul>
			)}
		</li>
	);
}

function RegistryGroupView({
	group,
	collapsed,
	toggle,
	highlight,
	forceOpen,
	onJournal,
}: {
	group: CoreRegistryGroup;
	collapsed: Set<string>;
	toggle: (key: string) => void;
	highlight: string | null;
	forceOpen: boolean;
	onJournal: (c: CoreAgentCard) => void;
}) {
	const open = forceOpen || !collapsed.has(group.key);
	return (
		<li className='pyramid-node registry-family'>
			<div className='pyramid-row registry-group-row'>
				<button
					type='button'
					className='btn pyramid-toggle'
					aria-expanded={open}
					aria-controls={`core-family-${group.key}`}
					aria-label={`${open ? "Replier" : "Déplier"} la famille ${group.family}`}
					onClick={() => toggle(group.key)}
				>
					<ChevronDown size={16} aria-hidden='true' className={open ? "chev open" : "chev"} />
				</button>
				<span className='registry-group-main'>
					<strong className='registry-family-name'>{group.family}</strong>
					<span className='muted small num'>
						{group.total} identité{group.total > 1 ? "s" : ""} · {group.active} affectation
						{group.active > 1 ? "s" : ""} active{group.active > 1 ? "s" : ""} · {group.free} libre
						{group.free > 1 ? "s" : ""}
					</span>
				</span>
			</div>
			{open && (
				<ul className='pyramid-children' id={`core-family-${group.key}`}>
					{group.subgroups.map((subgroup) => (
						<RegistrySubgroupView
							key={subgroup.key}
							subgroup={subgroup}
							collapsed={collapsed}
							toggle={toggle}
							highlight={highlight}
							forceOpen={forceOpen}
							onJournal={onJournal}
						/>
					))}
				</ul>
			)}
		</li>
	);
}

export function CoreAgents({
	query = "",
	setQuery,
}: {
	query?: string;
	setQuery?: (q: string) => void;
}) {
	const [state, setState] = useState<CoreAgentsState>(initialCoreAgentsState);
	const [view, setView] = useState<"pyramid" | "list">("pyramid");
	const [highlight, setHighlight] = useState<string | null>(null);
	const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
	const [navTick, setNavTick] = useState(0);
	const [journalCard, setJournalCard] = useState<CoreAgentCard | null>(null);
	const [filters, setFilters] = useState<CoreAgentFilters>({});
	useEffect(() => subscribeNavTarget(() => setNavTick((n) => n + 1)), []);
	const { config, configError } = useCoreConfig();

	// R1 : consommateur du singleton monitor (publieur unique), aucun
	// second socket agents, aucune republication dans le store.
	useEffect(() => {
		if (!config?.token) return;
		const connection = acquireCoreMonitor(
			config.url,
			config.clientId,
			config.token,
			(monitor) => setState(monitor.agents),
			{ kind: config.kind, readOnly: config.readOnly, chatWrite: config.chatWrite },
		);
		return () => connection.close();
	}, [config]);

	const searching = query.trim() !== "";
	const filtering = Object.values(filters).some(Boolean);
	const filterOptions = useMemo(
		() => coreAgentFilterOptions(state.cards.filter((c) => !c.archived)),
		[state.cards],
	);
	// Même source push pour Liste et Pyramide, filtres 3bis.6 inclus.
	const matched = useMemo(
		() => filterCoreAgents(
			searching ? searchCoreAgents(state.cards, query) : state.cards.filter((c) => !c.archived),
			filters,
		),
		[state.cards, query, searching, filters],
	);
	const groups = useMemo(() => buildCoreRegistryPyramid(matched), [matched]);
	const listCards = searching || filtering ? matched : state.cards;
	// Navigation ciblée (Vue d'ensemble, recherche globale) : vue Pyramide,
	// famille/sous-catégorie dépliées, scroll, surbrillance, focus.
	useEffect(() => {
		const id = peekNavTarget("core-agent");
		if (!id || !state.cards.length) return;
		const target = state.cards.find((c) => String(c.agent_id) === id);
		if (!target) return;
		if (query.trim() && setQuery) setQuery("");
		setView("pyramid");
		const family = target.family?.trim() || target.category?.trim() || target.role;
		const sub = target.subcategory?.trim() || target.role;
		setCollapsed((prev) => {
			const next = new Set(prev);
			next.delete(family);
			next.delete(`${family}/${sub}`);
			return next;
		});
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
	}, [state.cards, view, query, navTick, setQuery]);
	const active = state.cards.filter((c) => c.status !== "idle" && !c.archived);
	const archived = state.cards.filter((c) => c.archived).length;
	const toggle = (key: string) =>
		setCollapsed((prev) => {
			const next = new Set(prev);
			if (next.has(key)) next.delete(key);
			else next.add(key);
			return next;
		});

	return (
		<Panel
			title='Sous-Agents — registre Eve Core (source unique)'
			action={
				<span className='muted small num'>
					{state.connected ? `connecté · seq ${state.seqHead}` : "déconnecté"}
				</span>
			}
		>
			<p className='muted small'>
				Même source Core pour Liste et Pyramide : snapshot + deltas poussés, aucune
				progression calculée par l'interface. Pyramide du registre permanent : toutes les
				identités par famille et sous-catégorie, libres comprises (état honnête), ID
				permanent ; les affectations actives s'affichent sur leur carte, journal réel par agent.
				{state.writePolicy === "loopback_only_tls_pending"
					? " — écritures loopback authentifiées uniquement, certificat Tailscale en attente (D2)."
					: "."}
				{state.tls ? ` TLS : ${state.tls}.` : ""}
			</p>
			{configError ? (
				<p className='muted' role='alert'>
					Provisionnement Eve Core impossible : {configError}. Aucune carte inventée :
					état vide honnête en attendant Eve Core.
				</p>
			) : !config ? (
				<p className='muted'>Provisionnement du jeton Eve Core par l'application…</p>
			) : !config.token ? (
				<p className='muted'>
					Aucun jeton Core (mode dev navigateur) : définissez <code>eve-core-token</code> dans
					le stockage local (client <code>dashboard-pc</code>, scope <code>agents:read</code>),
					puis rechargez. Dans l'exe, le jeton est lu par Rust depuis{" "}
					<code>dashboard-pc.token</code>. Aucune carte inventée en attendant.
				</p>
			) : state.lastError && !state.connected ? (
				<p className='muted' role='alert'>
					Eve Core injoignable ou refusé : {state.lastError}. Vérifiez le processus Core
					(port 2027) et le jeton ; aucune donnée fictive affichée.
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
						<span className='muted small num' role='status'>
							{state.cards.length} identités · {active.length} affectation(s) active(s)
							{archived ? ` · ${archived} archivée(s) (Liste)` : ""}
							{searching
								? ` · ${matched.length} résultat(s) registre Core pour « ${query.trim()} »`
								: ""}
						</span>
						{searching && setQuery && (
							<button type='button' className='chip' onClick={() => setQuery("")}>
								Effacer la recherche
							</button>
						)}
					</div>

					<div className='filter-bar core-agent-filters' role='group' aria-label='Filtrer le registre Core par famille, sous-catégorie, statut et tag'>
						{([
							["family", "Famille", filterOptions.families, "Toutes les familles"],
							["subcategory", "Sous-cat\u00e9gorie", filterOptions.subcategories, "Toutes les sous-cat\u00e9gories"],
							["status", "Statut", filterOptions.statuses, "Tous les statuts"],
							["tag", "Tag", filterOptions.tags, "Tous les tags"],
						] as const).map(([key, label, options, all]) => (
							<label key={key} className='core-agent-filter'>
								<span className='sr-only'>{label}</span>
								<select
									aria-label={`Filtrer par ${label.toLowerCase()}`}
									value={filters[key] ?? ""}
									onChange={(e) => setFilters({ ...filters, [key]: e.target.value || undefined })}
								>
									<option value="">{all}</option>
									{options.map((o) => (
										<option key={o} value={o}>
											{key === "status"
												? ({ idle: "Libre", running: "En cours", blocked: "Bloqu\u00e9", failed: "\u00c9chec", done: "Termin\u00e9" } as Record<string, string>)[o] ?? o
												: o}
										</option>
									))}
								</select>
							</label>
						))}
						{filtering && (
							<>
								<button type='button' className='chip' onClick={() => setFilters({})}>
									Effacer les filtres
								</button>
								<span className='muted small num' role='status'>
									{matched.length} résultat(s) filtré(s)
								</span>
							</>
						)}
					</div>
					{journalCard && (
						<div className='detail' role='region' aria-label={`Journal Core de ${journalCard.name}`}>
							<div className='row-between'>
								<strong>
									Journal de {journalCard.name} (ID {journalCard.agent_id}) — Eve Core
									{state.connected ? "" : " (déconnecté, derniers reçus)"}
								</strong>
								<button type='button' className='btn btn-ghost' onClick={() => setJournalCard(null)}>
									Fermer le journal
								</button>
							</div>
							{(() => {
								const entries = agentJournal(journalCard.agent_id, state.assignments, state.memory);
								return entries.length ? (
									<ul className='rows'>
										{entries.map((entry, i) => (
											<li key={`${entry.ts}-${i}`} className='row'>
												<span className='muted num nowrap'>
													{new Date(entry.ts).toLocaleString("fr-FR", {
														timeZone: "Europe/Paris",
														day: "2-digit", month: "2-digit",
														hour: "2-digit", minute: "2-digit",
													})}
												</span>
												<span>{entry.text}</span>
											</li>
										))}
									</ul>
								) : (
									<p className='muted'>
										Aucune entrée de journal Core pour cet agent pour l’instant
										(historique assignments/mémoire vide, aucune donnée fictive).
									</p>
								);
							})()}
						</div>
					)}
					{view === "pyramid" ? (
						groups.length ? (
							<ul className='pyramid-tree'>
								{groups.map((group) => (
									<RegistryGroupView
										key={group.key}
										group={group}
										collapsed={collapsed}
										toggle={toggle}
										highlight={highlight}
										forceOpen={searching || filtering}
										onJournal={setJournalCard}
									/>
								))}
							</ul>
						) : (
							<p className='muted'>
								{searching
									? `Aucune identité du registre Core ne correspond à « ${query.trim()} » (nom, ID, famille, spécialité, tags, skills).`
									: "Aucune identité reçue du registre Core pour l'instant."}
							</p>
						)
					) : listCards.length ? (
						<ul className='rows'>
							{listCards.map((card) => (
								<li
									key={card.agent_id}
									className={`agent-item core-agent-item${highlight === String(card.agent_id) ? " nav-highlight" : ""}`}
									data-nav-target={`core-agent:${card.agent_id}`}
									tabIndex={-1}
								>
									<CoreAgentCardView card={card} onJournal={setJournalCard} />
								</li>
							))}
						</ul>
					) : (
						<p className='muted'>
							{searching
								? `Aucune identité du registre Core ne correspond à « ${query.trim()} ».`
								: "Aucune identité reçue du registre Core pour l'instant."}
						</p>
					)}
				</>
			)}
		</Panel>
	);
}
