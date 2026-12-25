import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { MouseEvent, RefObject } from "react";
import {
	Bot,
	ClipboardList,
	Gauge,
	LayoutDashboard,
	Menu,
	MessageSquare,
	Moon,
	Search,
	Send,
	Settings2,
	Sun,
	TerminalSquare,
	X,
} from "lucide-react";
import {
	agents as mockAgents,
	commands,
	initialMessages,
	plans as fallbackPlans,
	runPlans,
} from "./data";
import type { Agent, ChatMessage, SectionId } from "./data";
import { eveClient, isTauri, mapChatMessage } from "./lib/eve-client";
import type { ChatEvent } from "./lib/eve-client";
import {
	Agents,
	EveRun,
	Monitoring,
	Overview,
	PanelSection,
} from "./sections";
import { Plans } from "./CorePlans";
import { CoreChat } from "./CoreChat";
import type { AgentFilter } from "./sections";
import { SidebarStatus } from "./CoreOverview";
import {
	getCoreRegistryCards,
	searchCoreAgents,
	subscribeCoreRegistry,
	type CoreAgentCard,
} from "./lib/eve-core-agents";
import { requestNavTarget } from "./lib/nav-target";
import { getCoreRunState, runCounts, subscribeCoreRun } from "./lib/eve-core-run";
import type { CoreRunState } from "./lib/eve-core-run";
import {
	fallbackPlanNodes,
	getCorePlansState,
	planKindLabel,
	planStatusLabel,
	searchPlanNodes,
	subscribeCorePlans,
	type CorePlanNode,
	type CorePlansState,
} from "./lib/eve-core-plans";

type Variant = "continuite" | "mix" | "saas";
type Theme = "dark" | "light";
const VARIANT_PATH: Record<Variant, string> = {
	continuite: "/continuite",
	mix: "/mix",
	saas: "/saas-moderne",
};
const runCommandCount = runPlans.reduce(
	(acc, p) => acc + p.lanes.reduce((a, l) => a + l.commands.length, 0),
	0,
);
const fallbackActiveRootPlans = fallbackPlans.filter(
	(p) => p.status === "actif" || p.status === "en_cours",
).length;
const sections: {
	id: SectionId;
	label: string;
	icon: typeof LayoutDashboard;
	count?: number;
	countLabel?: string;
}[] = [
	{ id: "overview", label: "Vue d’ensemble", icon: LayoutDashboard },
	{
		id: "agents",
		label: "Sous-Agents",
		icon: Bot,
	},
	{
		id: "run",
		label: "Eve Run",
		icon: TerminalSquare,
		count: runCommandCount,
		countLabel: `Eve Run, ${runCommandCount} commandes des plans actifs`,
	},
	{ id: "monitoring", label: "Monitoring VM", icon: Gauge },
	{
		id: "plans",
		label: "Plans",
		icon: ClipboardList,
	},
	{ id: "panel", label: "Panneau Eve", icon: Settings2 },
];
/** Chemins exacts seulement : racine et tout chemin inconnu sont remplacés par /mix. */
function variantFromPath(): Variant {
	const p = window.location.pathname;
	if (p === "/continuite") return "continuite";
	if (p === "/saas-moderne") return "saas";
	if (p !== "/mix") window.history.replaceState(null, "", "/mix");
	return "mix";
}
const THEME_KEY = "eve-theme";
/** État initial lu depuis le dataset posé par le script anti-flash d'index.html : aucun mismatch, aucun flash. */
function initialTheme(variant: Variant): Theme {
	const posed = document.documentElement.dataset.theme;
	if (posed === "dark" || posed === "light") return posed;
	try {
		const stored = window.localStorage.getItem(THEME_KEY);
		if (stored === "dark" || stored === "light") return stored;
	} catch {
		/* stockage indisponible */
	}
	if (variant === "continuite") return "dark";
	if (variant === "saas") return "light";
	return window.matchMedia("(prefers-color-scheme: light)").matches
		? "light"
		: "dark";
}
const CHAT_KEY = "eve-chat-open";
function readChatPref(): boolean | null {
	try {
		const v = window.localStorage.getItem(CHAT_KEY);
		return v === "1" ? true : v === "0" ? false : null;
	} catch {
		return null;
	}
}
function writeChatPref(v: boolean) {
	try {
		window.localStorage.setItem(CHAT_KEY, v ? "1" : "0");
	} catch {
		/* stockage indisponible */
	}
}
/** Sans préférence stockée : chat ouvert seulement au-delà de 1100 px, fermé sinon. */
function initialChatOpen(): boolean {
	return readChatPref() ?? window.innerWidth > 1100;
}
export default function App() {
	const [variant, setVariant] = useState<Variant>(variantFromPath);
	const [theme, setTheme] = useState<Theme>(() => initialTheme(variant));
	const [section, setSection] = useState<SectionId>("overview");
	const [query, setQuery] = useState("");
	const [coreCards, setCoreCards] = useState<CoreAgentCard[]>(() => getCoreRegistryCards());
	const [plansState, setPlansState] = useState<CorePlansState>(() => getCorePlansState());
	const [searchOpen, setSearchOpen] = useState(false);
	useEffect(() => subscribeCoreRegistry(setCoreCards), []);
	useEffect(() => subscribeCorePlans(setPlansState), []);
	const [runState, setRunState] = useState<CoreRunState>(() => getCoreRunState());
	useEffect(() => subscribeCoreRun(setRunState), []);
	const [chatOpen, setChatOpen] = useState(initialChatOpen);
	const [chatPref, setChatPref] = useState(initialChatOpen);
	const [navOpen, setNavOpen] = useState(false);
	const [alerts, setAlerts] = useState(true);
	const [dense, setDense] = useState(false);
	const [agentList, setAgentList] = useState<Agent[]>(mockAgents);
	const [agentsDetail, setAgentsDetail] = useState('Données fictives du template (mock) : chargement du statut…');
	const [agentsReal, setAgentsReal] = useState(false);
	const [agentFilter, setAgentFilter] = useState<AgentFilter>("all");
	const [openAgent, setOpenAgent] = useState<string | null>("a1");
	const [messages, setMessages] = useState<ChatMessage[]>(initialMessages);
	const [chatDetail, setChatDetail] = useState(isTauri() ? 'connexion au serveur Eve Chat…' : 'données fictives');
	const [chatPresence, setChatPresence] = useState<{ eve: boolean; client: boolean } | null>(null);
	const [eveTyping, setEveTyping] = useState(false);
	const [toastMsg, setToastMsg] = useState("");
	const burgerRef = useRef<HTMLButtonElement>(null);
	const chatBtnRef = useRef<HTMLButtonElement>(null);
	const navRef = useRef<HTMLElement>(null);
	const chatRef = useRef<HTMLElement>(null);
	const searchRef = useRef<HTMLInputElement>(null);
	const toastTimer = useRef<number>(0);
	const toast = useCallback((m: string) => {
		setToastMsg(m);
		window.clearTimeout(toastTimer.current);
		toastTimer.current = window.setTimeout(() => setToastMsg(""), 3600);
	}, []);
	const applyChatOpen = useCallback((open: boolean) => {
		setChatOpen(open);
		setChatPref(open);
		writeChatPref(open);
	}, []);
	const setChatPrefOnly = useCallback((v: boolean) => {
		setChatPref(v);
		writeChatPref(v);
	}, []);
	const focusWasInside = (ref: RefObject<HTMLElement | null>) =>
		!!ref.current?.contains(document.activeElement);
	const closeChat = useCallback(
		(refocus: "always" | "if-inside") => {
			const inside = focusWasInside(chatRef);
			applyChatOpen(false);
			if (refocus === "always" || inside) chatBtnRef.current?.focus();
		},
		[applyChatOpen],
	);
	const closeNav = useCallback((refocus: "always" | "if-inside") => {
		const inside = focusWasInside(navRef);
		setNavOpen(false);
		if (refocus === "always" || inside) burgerRef.current?.focus();
	}, []);
	useEffect(() => {
		const onKey = (e: KeyboardEvent) => {
			// Dans le terminal PTY, toutes les touches (Ctrl+K, Échap…) vont au shell.
			if ((e.target as HTMLElement | null)?.closest?.(".pty-host")) return;
			if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
				e.preventDefault();
				searchRef.current?.focus();
				searchRef.current?.select();
				return;
			}
			if (e.key !== "Escape") return;
			if (navOpen) closeNav("if-inside");
			else if (chatOpen) closeChat("if-inside");
		};
		window.addEventListener("keydown", onKey);
		return () => window.removeEventListener("keydown", onKey);
	}, [navOpen, chatOpen, closeNav, closeChat]);
	useEffect(() => {
		document.documentElement.dataset.theme = theme;
	}, [theme]);
	// Sous-Agents réel (prototype 1.2) : lecture du statut via le seam, toutes les 2 s.
	useEffect(() => {
		let alive = true;
		const load = () => { eveClient.getAgents().then(r => {
			if (!alive) return;
			setAgentList(r.agents); setAgentsDetail(r.detail); setAgentsReal(r.source === 'reel');
		}).catch(() => { /* getAgents ne rejette pas : repli étiqueté côté seam */ }); };
		load();
		const id = window.setInterval(load, 2000);
		return () => { alive = false; window.clearInterval(id); };
	}, []);
	// Chat réel (prototype 1.4) : client Rust rôle client, token côté Rust,
	// historique + présence + typing + reconnexion auto. Hors exe : mock.
	useEffect(() => {
		if (!isTauri()) return;
		let alive = true;
		let typingTimer = 0;
		const onChatEvent = (event: ChatEvent) => {
			if (!alive) return;
			switch (event.kind) {
				case 'status':
					if (event.detail) setChatDetail(event.detail);
					break;
				case 'history':
					if (event.messages) setMessages(event.messages.slice(-50).map(mapChatMessage));
					break;
				case 'msg':
					if (event.message) {
						const incoming = mapChatMessage(event.message);
						setMessages(list => list.some(m => m.id === incoming.id)
							? list.map(m => m.id === incoming.id ? incoming : m)
							: [...list, incoming].slice(-100));
						if (incoming.author === 'Eve') setEveTyping(false);
					}
					break;
				case 'presence':
					if (event.eve !== null && event.client !== null) {
						setChatPresence({ eve: event.eve, client: event.client });
					}
					break;
				case 'typing':
					setEveTyping(true);
					window.clearTimeout(typingTimer);
					typingTimer = window.setTimeout(() => setEveTyping(false), 4000);
					break;
				case 'send_ok':
					if (event.id) {
						setMessages(list => list.map(m => m.id === event.id ? { ...m, pending: false } : m));
					}
					break;
				case 'send_failed':
					if (event.id) {
						setMessages(list => list.map(m => m.id === event.id
							? { ...m, pending: false, failed: true } : m));
					}
					break;
			}
		};
		eveClient.chatConnect(onChatEvent).catch((e: unknown) => {
			if (alive) setChatDetail(`Chat réel indisponible (${String(e instanceof Error ? e.message : e)}) : données fictives affichées.`);
		});
		return () => {
			alive = false;
			window.clearTimeout(typingTimer);
			eveClient.chatDisconnect().catch(() => { /* déjà déconnecté */ });
		};
	}, []);
	const toggleTheme = () => {
		const next: Theme = theme === "dark" ? "light" : "dark";
		setTheme(next);
		try {
			window.localStorage.setItem(THEME_KEY, next);
		} catch {
			/* stockage indisponible */
		}
	};
	useEffect(() => {
		const onPop = () => setVariant(variantFromPath());
		window.addEventListener("popstate", onPop);
		return () => window.removeEventListener("popstate", onPop);
	}, []);
	const switchVariant = (e: MouseEvent, v: Variant) => {
		e.preventDefault();
		const path = VARIANT_PATH[v];
		if (window.location.pathname !== path)
			window.history.pushState(null, "", path);
		setVariant(v);
	};
	const go = (s: SectionId) => {
		setSection(s);
		setNavOpen(false);
	};
	const blocked = agentList.filter((a) => a.status === "blocked");
	const goBlocked = () => {
		setAgentFilter("blocked");
		setOpenAgent(blocked[0]?.id ?? null);
		go("agents");
	};
	const title = sections.find((s) => s.id === section)!.label;
	const q = query.trim().toLowerCase();
	const coreMatches = q ? searchCoreAgents(coreCards, query) : [];
	const openCoreResult = (card: CoreAgentCard) => {
		requestNavTarget("core-agent", String(card.agent_id));
		setSearchOpen(false);
		go("agents");
	};
	// Recherche globale Plans (étape 4) : nœuds live Core, sinon repli
	// instantané étiqueté. Clic = navigation ciblée vers le nœud exact.
	const fallbackPlanFlat = useMemo(
		() =>
			fallbackPlanNodes(fallbackPlans).flatMap(function walk(
				n: CorePlanNode,
			): CorePlanNode[] {
				return [n, ...(n.children ?? []).flatMap(walk)];
			}),
		[],
	);
	const planSearchNodes = plansState.snapshotReceived
		? plansState.nodes
		: fallbackPlanFlat;
	const planMatches = q ? searchPlanNodes(planSearchNodes, query) : [];
	const openPlanResult = (node: CorePlanNode) => {
		requestNavTarget("plan-node", node.id);
		setSearchOpen(false);
		go("plans");
	};
	const plansLive = plansState.snapshotReceived;
	const activeRootPlans = plansLive
		? plansState.plans.filter(
				(p) => p.status === "actif" || p.status === "en_cours",
			).length
		: fallbackActiveRootPlans;
	const totalRootPlans = plansLive ? plansState.plans.length : fallbackPlans.length;
	const plansCountLabel = plansLive
		? `Plans live Eve Core, ${activeRootPlans} plans racines actifs ou en cours sur ${totalRootPlans}, ${plansState.counts.nodes} nœuds${plansState.connected ? "" : ", Core déconnecté, derniers reçus"}`
		: `Plans, repli instantané du 24 décembre 2026, ${activeRootPlans} plans racines actifs ou en cours sur ${totalRootPlans}`;
	const matchCount = q
		? {
				core: coreMatches.length,
				plans: planMatches.length,
				agents: agentList.filter((a) =>
					`${a.name} ${a.task} ${a.worktree} ${a.branch}`
						.toLowerCase()
						.includes(q),
				).length,
				commands:
					commands.filter((c) =>
						`${c.command} ${c.worker} ${c.lane}`.toLowerCase().includes(q),
					).length +
					runPlans.reduce(
						(acc, p) =>
							acc +
							p.lanes.reduce(
								(a, l) =>
									a +
									l.commands.filter((c) =>
										`${p.title} ${l.name} ${l.task} ${c.command} ${c.task} ${c.worker}`
											.toLowerCase()
											.includes(q),
									).length,
								0,
							),
						0,
					),
			}
		: null;
	const runningCount = agentList.filter((a) => a.status === "running").length;
	const runShadowCounts = runCounts(runState.runs);
	const runShadowActive = runShadowCounts.queued + runShadowCounts.running;
	const runCountLabel = runState.snapshotReceived
		? `Eve Run Core shadow, ${runShadowActive} commandes actives (${runShadowCounts.queued} en file, ${runShadowCounts.running} en cours), pont ${runState.bridgeOnline ? "en ligne" : "hors ligne"}, executor v5 prod intacte`
		: `Eve Run, ${runCommandCount} commandes des plans actifs (template, pas encore de snapshot Core shadow)`;
	const props = {
		query,
		setQuery,
		toast,
		go,
		theme,
		alerts,
		setAlerts,
		dense,
		setDense,
		chatPref,
		setChatPref: setChatPrefOnly,
		onSeeBlocked: goBlocked,
		agentFilter,
		setAgentFilter,
		openAgent,
		setOpenAgent,
		agents: agentList,
		agentsDetail,
		agentsReal,
	};
	return (
		<div
			className='app'
			data-variant={variant}
			data-theme={theme}
			data-density={dense ? "compact" : "normal"}
		>
			<a className='skip-link' href='#contenu'>
				Aller au contenu
			</a>
			{navOpen && (
				<button
					type='button'
					className='scrim'
					aria-label='Fermer la navigation'
					onClick={() => closeNav("always")}
				/>
			)}
			<nav
				id='nav-principale'
				ref={navRef}
				className={`sidebar${navOpen ? " open" : ""}`}
				aria-label='Navigation principale'
			>
				<div className='brand'>
					<span className='brand-mark' aria-hidden='true'>
						E
					</span>
					<span className='brand-text'>
						<strong>Eve Console</strong>
						<span className='muted small'>Template dashboard</span>
					</span>
					<button
						type='button'
						className='btn btn-ghost nav-close'
						aria-label='Fermer la navigation'
						onClick={() => closeNav("always")}
					>
						<X size={18} aria-hidden='true' />
					</button>
				</div>
				<ul className='nav-list'>
					{sections.map((s) => {
						const Icon = s.icon;
						return (
							<li key={s.id}>
								<button
									type='button'
									className={`nav-item${section === s.id ? " active" : ""}`}
									aria-current={section === s.id ? "page" : undefined}
									aria-label={s.id === "agents" ? `Sous-Agents, ${runningCount} en cours` : s.id === "plans" ? plansCountLabel : s.id === "run" ? runCountLabel : (s.countLabel ?? s.label)}
									title={s.id === "agents" ? `Sous-Agents, ${runningCount} en cours` : s.id === "plans" ? plansCountLabel : s.id === "run" ? runCountLabel : (s.countLabel ?? s.label)}
									onClick={() => go(s.id)}
								>
									<Icon size={18} aria-hidden='true' />
									<span className='nav-label'>{s.label}</span>
									{(s.id === "agents" ? runningCount : s.id === "plans" ? activeRootPlans : s.id === "run" && runState.snapshotReceived ? runShadowActive : s.count) !== undefined && (
										<span className='nav-count num' aria-hidden='true'>
											{s.id === "agents" ? runningCount : s.id === "plans" ? activeRootPlans : s.id === "run" && runState.snapshotReceived ? runShadowActive : s.count}
										</span>
									)}
								</button>
							</li>
						);
					})}
				</ul>
				<div className='sidebar-foot'>
					<SidebarStatus />
				</div>
			</nav>
			<div className='main-col'>
				<header className='topbar'>
					<button
						ref={burgerRef}
						type='button'
						className='btn btn-ghost burger'
						aria-label='Ouvrir la navigation'
						aria-expanded={navOpen}
						aria-controls='nav-principale'
						onClick={() => setNavOpen(true)}
					>
						<Menu size={20} aria-hidden='true' />
					</button>
					<h1>{title}</h1>
					<div
						className='search-wrap'
						onBlur={(e) => {
							if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setSearchOpen(false);
						}}
					>
						<label className='search'>
							<Search size={16} aria-hidden='true' />
							<span className='sr-only'>
								Rechercher une identité du registre Core, un plan, un agent ou une commande
							</span>
							<input
								ref={searchRef}
								type='search'
								value={query}
								onChange={(e) => {
									setQuery(e.target.value);
									setSearchOpen(true);
								}}
								onFocus={() => setSearchOpen(true)}
								onKeyDown={(e) => {
									if (e.key === "Enter" && (coreMatches[0] || planMatches[0])) {
										e.preventDefault();
										if (coreMatches[0]) openCoreResult(coreMatches[0]);
										else openPlanResult(planMatches[0]);
									}
									if (e.key === "Escape") setSearchOpen(false);
								}}
								placeholder='Rechercher registre Core, plans, agents, commandes…'
								aria-label='Rechercher une identité du registre Core, un plan, un agent ou une commande'
								aria-expanded={searchOpen && q !== ""}
								aria-controls='core-search-results'
							/>
							<kbd className='search-kbd' aria-hidden='true'>
								Ctrl+K
							</kbd>
						</label>
						{searchOpen && q !== "" && (
							<div className='search-results' id='core-search-results' role='listbox' aria-label='Résultats registre Eve Core et Plans'>
								{coreMatches.length ? (
									<>
										{coreMatches.slice(0, 8).map((card) => (
											<button
												key={card.agent_id}
												type='button'
												role='option'
												aria-selected='false'
												className='search-result'
												onClick={() => openCoreResult(card)}
											>
												<span className='search-result-main'>
													<strong>
														<span className='num muted'>ID {card.agent_id}</span> {card.name}
													</strong>
													<span className='muted small'>
														{card.family ?? card.category}
														{card.subcategory ? `/${card.subcategory}` : ""}
														{card.specialty ? ` · ${card.specialty}` : ""}
													</span>
												</span>
												<span className='muted small'>
													{card.status === "idle" ? "Libre" : (card.job ?? card.status)}
												</span>
											</button>
										))}
										{coreMatches.length > 8 && (
											<p className='muted small search-results-more'>
												+ {coreMatches.length - 8} autre(s) identité(s) : affinez la recherche
												ou ouvrez Sous-Agents.
											</p>
										)}
									</>
								) : null}
								{planMatches.length ? (
									<>
										<p className='muted small search-results-more'>
											Plans {plansLive ? "live Eve Core" : "(repli instantané 24/12/2026)"}
										</p>
										{planMatches.slice(0, 8).map((node) => (
											<button
												key={node.id}
												type='button'
												role='option'
												aria-selected='false'
												className='search-result'
												onClick={() => openPlanResult(node)}
											>
												<span className='search-result-main'>
													<strong>{node.title}</strong>
													<span className='muted small'>
														{planKindLabel(node.kind)} · {planStatusLabel(node.status)}
														{node.project_id ? ` · ${node.project_id}` : ""}
														{node.agent_id !== null && node.agent_id !== undefined ? ` · agent ID ${node.agent_id}` : ""}
													</span>
												</span>
												<span className='muted small num'>
													{node.progress_official_pct !== null ? `Officielle ${node.progress_official_pct} %` : "Officielle —"}
												</span>
											</button>
										))}
										{planMatches.length > 8 && (
											<p className='muted small search-results-more'>
												+ {planMatches.length - 8} autre(s) nœud(s) de plan : affinez la recherche ou ouvrez Plans.
											</p>
										)}
									</>
								) : null}
								{!coreMatches.length && !planMatches.length && (
									<p className='muted small search-results-more'>
										{coreCards.length || plansLive
											? "Aucune identité du registre Core ni aucun nœud de plan ne correspond."
											: "Registre et Plans Core pas encore reçus : aucun résultat inventé, repli Plans seul cherché."}
									</p>
								)}
							</div>
						)}
					</div>
					<span className='sr-only' role='status' aria-live='polite'>
						{matchCount
							? `${matchCount.core} identité${matchCount.core > 1 ? "s" : ""} du registre Core, ${matchCount.plans} nœud${matchCount.plans > 1 ? "s" : ""} de plan, ${matchCount.agents} agent${matchCount.agents > 1 ? "s" : ""} et ${matchCount.commands} commande${matchCount.commands > 1 ? "s" : ""} correspondent à la recherche.`
							: ""}
					</span>
					{alerts && blocked.length > 0 && (
						<button
							type='button'
							className='pill pill-btn'
							aria-label={`Voir les agents bloqués (${blocked.length})`}
							onClick={goBlocked}
						>
							<span className='dot dot-warning' aria-hidden='true' />{" "}
							{blocked.length}
							<span className='pill-label'>
								{" "}
								bloqué{blocked.length > 1 ? "s" : ""}
							</span>
						</button>
					)}
					<div
						className='variant-switch'
						role='group'
						aria-label='Choisir la variante visuelle'
					>
						<a
							href='/continuite'
							onClick={(e) => switchVariant(e, "continuite")}
							aria-current={variant === "continuite" ? "page" : undefined}
							className={variant === "continuite" ? "active" : ""}
						>
							Continuité
						</a>
						<a
							href='/mix'
							onClick={(e) => switchVariant(e, "mix")}
							aria-current={variant === "mix" ? "page" : undefined}
							className={variant === "mix" ? "active" : ""}
						>
							Mix
						</a>
						<a
							href='/saas-moderne'
							onClick={(e) => switchVariant(e, "saas")}
							aria-current={variant === "saas" ? "page" : undefined}
							className={variant === "saas" ? "active" : ""}
						>
							SaaS moderne
						</a>
					</div>
					<button
						type='button'
						className='btn theme-btn'
						aria-pressed={theme === "dark"}
						aria-label='Thème sombre'
						title='Thème sombre'
						onClick={toggleTheme}
					>
						{theme === "dark" ? (
							<Moon size={16} aria-hidden='true' />
						) : (
							<Sun size={16} aria-hidden='true' />
						)}
						<span className='theme-label'>
							{theme === "dark" ? "Sombre" : "Clair"}
						</span>
					</button>
					<button
						ref={chatBtnRef}
						type='button'
						className='btn chat-btn'
						aria-expanded={chatOpen}
						aria-controls='chat-eve'
						aria-label={chatOpen ? "Fermer le chat" : "Ouvrir le chat"}
						title='Chat'
						onClick={() => applyChatOpen(!chatOpen)}
					>
						<MessageSquare size={16} aria-hidden='true' />
						<span className='chat-label'>Chat</span>
					</button>
				</header>
				<main id='contenu' className='content' tabIndex={-1}>
					{section === "overview" && <Overview {...props} />}
					{section === "agents" && <Agents {...props} />}
					{section === "run" && <EveRun {...props} />}
					{section === "monitoring" && <Monitoring {...props} />}
					{section === "plans" && <Plans />}
					{section === "panel" && <PanelSection {...props} />}
				</main>
			</div>
			{chatOpen && (
				<>
					<button
						type='button'
						className='scrim chat-scrim'
						aria-label='Fermer le chat'
						onClick={() => closeChat("always")}
					/>
					<Chat
						messages={messages}
						setMessages={setMessages}
						onClose={() => closeChat("always")}
						asideRef={chatRef}
						detail={chatDetail}
						presence={chatPresence}
						eveTyping={eveTyping}
					/>
				</>
			)}
			<div className='toast' role='status' aria-live='polite'>
				{toastMsg}
			</div>
		</div>
	);
}
function Chat({ messages, setMessages, onClose, asideRef, detail, presence, eveTyping }: {
	messages: ChatMessage[];
	setMessages: (fn: (m: ChatMessage[]) => ChatMessage[]) => void;
	onClose: () => void;
	asideRef: RefObject<HTMLElement | null>;
	detail: string;
	presence: { eve: boolean; client: boolean } | null;
	eveTyping: boolean;
}) {
	const [draft, setDraft] = useState('');
	// Étape 5 : v5 prod par défaut, Core shadow en onglet explicite.
	// La bascule (étape 9) décidera du défaut ; ici rien ne remplace la v5.
	const [chatTab, setChatTab] = useState<'v5' | 'core'>('v5');
	const listRef = useRef<HTMLDivElement>(null);
	useEffect(() => { listRef.current?.scrollTo({ top: listRef.current.scrollHeight }); }, [messages, eveTyping]);
	const send = () => {
		const text = draft.trim(); if (!text) return;
		const now = new Date().toLocaleTimeString('fr-FR', { hour: '2-digit', minute: '2-digit' });
		setDraft('');
		if (!isTauri()) {
			// Mock du template, étiqueté fictif dans l'en-tête.
			setMessages(m => [...m, { id: `mock-${Date.now()}`, author: 'Mathieux', text, time: now }]);
			window.setTimeout(() => setMessages(m => [...m, { id: `mock-${Date.now() + 1}`, author: 'Eve', text: 'Bien reçu. Réponse simulée du template : aucune donnée réelle n\'est consultée ici.', time: now }]), 700);
			return;
		}
		// Réel : écho local en attente, confirmé par send_ok (le serveur ne
		// rediffuse pas l'écho à l'émetteur) ou marqué en échec. Aucun renvoi auto.
		eveClient.chatSend(text).then(id => {
			setMessages(m => [...m, { id, author: 'Mathieux', text, time: now, pending: true }]);
		}).catch(() => {
			setMessages(m => [...m, { id: `echec-${Date.now()}`, author: 'Mathieux', text, time: now, failed: true }]);
		});
	};
	const presenceLabel = presence
		? `Eve ${presence.eve ? 'en ligne' : 'hors ligne'} · client ${presence.client ? 'connecté' : 'absent'}`
		: null;
	return <aside id="chat-eve" ref={asideRef} className="chat" aria-label="Chat avec Eve">
		<div className="chat-head"><strong>Chat avec Eve</strong>{chatTab === 'v5' && <span className="muted small" title={presenceLabel ? `${detail} · ${presenceLabel}` : detail}>{detail}{presenceLabel ? ` · ${presenceLabel}` : ''}</span>}
			<button type="button" className="btn btn-ghost" aria-label="Fermer le chat" onClick={onClose}><X size={18} aria-hidden="true" /></button></div>
		<div className="chat-tabs" role="tablist" aria-label="Canal de chat">
			<button type="button" role="tab" aria-selected={chatTab === 'v5'} className={`chat-tab${chatTab === 'v5' ? ' active' : ''}`} onClick={() => setChatTab('v5')} data-testid="chat-tab-v5">v5 prod</button>
			<button type="button" role="tab" aria-selected={chatTab === 'core'} className={`chat-tab${chatTab === 'core' ? ' active' : ''}`} onClick={() => setChatTab('core')} data-testid="chat-tab-core">Core shadow</button>
		</div>
		{chatTab === 'core' ? <CoreChat /> : <>
		<div className="chat-list" role="log" aria-live="polite" aria-label="Messages du chat" ref={listRef}>{messages.map(m => <div key={m.id} className={`msg msg-${m.author === 'Eve' ? 'eve' : 'user'}`}>
			<p className="msg-meta"><strong>{m.author}</strong> <span className="muted num">{m.time}</span>{m.pending ? <span className="muted small"> · envoi…</span> : null}{m.failed ? <span className="muted small"> · échec d'envoi (non renvoyé automatiquement)</span> : null}</p><p>{m.text}</p></div>)}
			{eveTyping && <p className="muted small" role="status">Eve écrit…</p>}
		</div>
		<form className="chat-form" onSubmit={e => { e.preventDefault(); send(); }}>
			<label className="sr-only" htmlFor="chat-input">Écrire un message à Eve</label>
			<input id="chat-input" value={draft} onChange={e => { setDraft(e.target.value); if (isTauri()) eveClient.chatTyping().catch(() => { /* frappe non critique */ }); }} placeholder="Écrire à Eve…" autoComplete="off" />
			<button type="submit" className="btn btn-accent" aria-label="Envoyer le message"><Send size={16} aria-hidden="true" /> Envoyer</button>
		</form>
		</>}
	</aside>;
}
