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
	isActiveAgentCard,
	searchCoreAgents,
	visibleAgentCards,
	type CoreAgentCard,
	type CoreAgentFilters,
	type CoreJournalEntry,
	type CoreAgentsState,
	type CoreRegistryGroup,
	type CoreRegistrySubgroup,
} from "./lib/eve-core-agents";
import {
	agentRunCommands,
	getCoreRunState,
	runStatusLabel,
	subscribeCoreRun,
	type CoreRun,
	type CoreRunState,
} from "./lib/eve-core-run";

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

function fmtRunTime(iso: string | null): string {
	if (!iso) return "-";
	const date = new Date(iso);
	return Number.isNaN(date.getTime())
		? iso
		: date.toLocaleString("fr-FR", {
				timeZone: "Europe/Paris",
				day: "2-digit",
				month: "2-digit",
				hour: "2-digit",
				minute: "2-digit",
			});
}

type CardExtras = {
	journalOpen: boolean;
	journalEntries: CoreJournalEntry[];
	commands: CoreRun[];
};

/** Carte complète §6.3, rendue à l'identique en Liste et en Pyramide. */
export function CoreAgentCardView({
	card,
	onJournal,
	journalOpen = false,
	journalEntries = [],
	commands = [],
}: {
	card: CoreAgentCard;
	onJournal?: (card: CoreAgentCard) => void;
	journalOpen?: boolean;
	journalEntries?: CoreJournalEntry[];
	commands?: CoreRun[];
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
						aria-expanded={journalOpen}
					aria-label={`${journalOpen ? "Fermer" : "Voir"} le journal Core de ${card.name} (ID ${card.agent_id})`}
					>
						{journalOpen ? "Fermer le journal" : "Voir le journal"}
					</button>
				</span>
			)}
			{card.sub_worker_count > 0 && (
				<span className='muted small'>
					Sous-workers ({card.sub_worker_count}) :{" "}
					{card.sub_workers.map((w) => `${w.name} (${w.status})`).join(", ")}
				</span>
			)}

			<span className='agent-commands-wrap'>
				<span className='muted small'>
					<strong>Commandes Eve Run ({commands.length})</strong> · voie {card.name}, flux Core en direct
				</span>
				{commands.length ? (
					<span className='agent-commands' role='list' aria-label={`Commandes Eve Run de ${card.name}`}>
						{commands.map((run) => (
							<span key={run.id} role='listitem' className='agent-command-row'>
								<span className='mono ellipsis' title={run.cmd_redacted}>{run.cmd_redacted}</span>
								<span className='muted small num'>
									{runStatusLabel(run.status)} · {fmtRunTime(run.submitted_at)}
									{run.exit_code !== null ? ` · code ${run.exit_code}` : ""}
								</span>
							</span>
						))}
					</span>
				) : (
					<span className='muted small'>
						Aucune commande Eve Run liée à cet agent (voie = nom de l'agent).
					</span>
				)}
			</span>
			{journalOpen && (
				<span className='agent-journal-wrap' role='region' aria-label={`Journal Core de ${card.name}`}>
					<span className='muted small'>
						<strong>Journal de {card.name} (ID {card.agent_id})</strong>
					</span>
					{journalEntries.length ? (
						<span className='agent-journal'>
							{journalEntries.map((entry, i) => (
								<span key={`${entry.ts}-${i}`} className='agent-journal-row'>
									<span className='muted num nowrap'>{fmtRunTime(entry.ts)}</span>
									<span>{entry.text}</span>
								</span>
							))}
						</span>
					) : (
						<span className='muted small'>
							Aucune entrée de journal Core pour cet agent pour l'instant.
						</span>
					)}
				</span>
			)}
		</span>
	);
}

function RegistryCardRow({ card, highlight, onJournal, cardExtras }: { card: CoreAgentCard; highlight: string | null; onJournal: (c: CoreAgentCard) => void; cardExtras: (c: CoreAgentCard) => CardExtras }) {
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
				<CoreAgentCardView card={card} onJournal={onJournal} {...cardExtras(card)} />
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
	cardExtras,
}: {
	subgroup: CoreRegistrySubgroup;
	collapsed: Set<string>;
	toggle: (key: string) => void;
	highlight: string | null;
	forceOpen: boolean;
	onJournal: (c: CoreAgentCard) => void;
	cardExtras: (c: CoreAgentCard) => CardExtras;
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
						<RegistryCardRow key={card.agent_id} card={card} highlight={highlight} onJournal={onJournal} cardExtras={cardExtras} />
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
	cardExtras,
}: {
	group: CoreRegistryGroup;
	collapsed: Set<string>;
	toggle: (key: string) => void;
	highlight: string | null;
	forceOpen: boolean;
	onJournal: (c: CoreAgentCard) => void;
	cardExtras: (c: CoreAgentCard) => CardExtras;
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
							cardExtras={cardExtras}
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
	const [journalOpenId, setJournalOpenId] = useState<number | null>(null);
	const [showInactive, setShowInactive] = useState(false);
	const [runState, setRunState] = useState<CoreRunState>(() => getCoreRunState());
	useEffect(() => subscribeCoreRun(setRunState), []);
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
	const searchedFiltered = useMemo(
		() => filterCoreAgents(
			searching ? searchCoreAgents(state.cards, query) : state.cards,
			filters,
		),
		[state.cards, query, searching, filters],
	);
	const matched = useMemo(
		() => visibleAgentCards(searchedFiltered, showInactive),
		[searchedFiltered, showInactive],
	);
	const groups = useMemo(() => buildCoreRegistryPyramid(matched), [matched]);
	const listCards = matched;
	// Compteur coherent sous recherche/filtre : affiches comptes sur
	// matched, masques sur le resultat recherche/filtre.
	const displayedActive = matched.filter((c) => isActiveAgentCard(c)).length;
	const displayedInactive = matched.filter((c) => !c.archived && c.status === "idle").length;
	const hiddenInactive = searchedFiltered.filter((c) => !c.archived && c.status === "idle").length;
	const toggleJournal = (card: CoreAgentCard) =>
		setJournalOpenId((prev) => (prev === card.agent_id ? null : card.agent_id));
	const cardExtras = (card: CoreAgentCard): CardExtras => ({
		journalOpen: journalOpenId === card.agent_id,
		journalEntries: journalOpenId === card.agent_id
			? agentJournal(card.agent_id, state.assignments, state.memory)
			: [],
		commands: agentRunCommands(runState.runs, card.name, card.agent_id),
	});
	// Navigation ciblée (Vue d'ensemble, recherche globale) : vue Pyramide,
	// famille/sous-catégorie dépliées, scroll, surbrillance, focus.
	useEffect(() => {
		const id = peekNavTarget("core-agent");
		if (!id || !state.cards.length) return;
		const target = state.cards.find((c) => String(c.agent_id) === id);
		if (!target) return;
		if (query.trim() && setQuery) setQuery("");
		if (target.status === "idle") setShowInactive(true);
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
				progression calculée par l'interface. Agents actifs seuls par défaut (pyramide et liste) ; les inactifs se montrent via le filtre explicite. Commandes Eve Run en direct et journal réel en bas de chaque carte.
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
						<button
							type='button'
							className={`chip${showInactive ? " active" : ""}`}
							aria-pressed={showInactive}
							onClick={() => setShowInactive((v) => !v)}
						>
							{showInactive ? "Masquer les inactifs" : `Afficher les inactifs (${hiddenInactive})`}
						</button>
						<span className='muted small num' role='status'>
							{`${displayedActive} actif(s) affich\u00e9(s) \u00b7 ${showInactive ? `${displayedInactive} inactif(s) affich\u00e9(s)` : `${hiddenInactive} inactif(s) masqu\u00e9(s)`} \u00b7 ${state.cards.length} identit\u00e9s`}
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
										onJournal={toggleJournal} cardExtras={cardExtras}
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
									<CoreAgentCardView card={card} onJournal={toggleJournal} {...cardExtras(card)} />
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
