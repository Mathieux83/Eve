import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { RefObject } from "react";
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
import { initialMessages, plans as fallbackPlans } from "./data";
import type { ChatMessage, SectionId } from "./data";
import { eveClient, isTauri, mapChatMessage } from "./lib/eve-client";
import type { ChatEvent } from "./lib/eve-client";
import { Overview } from "./sections/Overview";
import { forgetIphoneToken, IPHONE_UNAUTHORIZED_EVENT, isIphoneMode, normalizeIphoneTokenInput, storeIphoneToken, storedIphoneToken } from "./lib/iphone-mode";
import { installVisualViewportSync } from "./lib/visual-viewport";
import { SidebarStatus } from "./CoreOverview";
import {
	blockedCoreAgents,
	getCoreAgentsState,
	getCoreRegistryCards,
	searchCoreAgents,
	subscribeCoreAgentsState,
	subscribeCoreRegistry,
	type CoreAgentCard,
	type CoreAgentsState,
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

// Audit bundle : seule la Vue d'ensemble (landing) est eager. Les autres
// sections et le chat Core sont des chunks charges a la demande : xterm
// (Monitoring) et les libs de section ne pesent plus sur le premier rendu,
// iPhone comme desktop. Aucun prefetch : chunks locaux/LAN, fallback ci-dessous.
const Agents = lazy(() => import("./sections/Agents").then((m) => ({ default: m.Agents })));
const EveRun = lazy(() => import("./sections/EveRun").then((m) => ({ default: m.EveRun })));
const Monitoring = lazy(() => import("./sections/Monitoring").then((m) => ({ default: m.Monitoring })));
const PanelSection = lazy(() => import("./sections/PanelSection").then((m) => ({ default: m.PanelSection })));
const Plans = lazy(() => import("./CorePlans").then((m) => ({ default: m.Plans })));
const CoreChat = lazy(() => import("./CoreChat").then((m) => ({ default: m.CoreChat })));

function SectionFallback() {
	return (
		<div className='stack' role='status' aria-live='polite'>
			<p className='muted'>Chargement de la section…</p>
		</div>
	);
}

type Theme = "dark" | "light";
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
	{ id: "run", label: "Eve Run", icon: TerminalSquare },
	{ id: "monitoring", label: "Monitoring VM", icon: Gauge },
	{
		id: "plans",
		label: "Plans",
		icon: ClipboardList,
	},
	{ id: "chat", label: "Chat", icon: MessageSquare },
	{ id: "panel", label: "Panneau Eve", icon: Settings2 },
];
const THEME_KEY = "eve-theme";
/** État initial lu depuis le dataset posé par le script anti-flash d'index.html : aucun mismatch, aucun flash. */
function initialTheme(): Theme {
	const posed = document.documentElement.dataset.theme;
	if (posed === "dark" || posed === "light") return posed;
	try {
		const stored = window.localStorage.getItem(THEME_KEY);
		if (stored === "dark" || stored === "light") return stored;
	} catch {
		/* stockage indisponible */
	}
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
	if (isIphoneMode()) return false;
	return readChatPref() ?? window.innerWidth > 1100;
}
export default function App() {
	const iphone = isIphoneMode();
	const [paired, setPaired] = useState(() => !iphone || storedIphoneToken() !== "");
	const [pairingToken, setPairingToken] = useState("");
	const [pairingError, setPairingError] = useState("");
	// Token refuse par Core : deja oublie par le client WSS, retour
	// honnete a l'appairage au lieu d'un Dashboard deconnecte compteurs 0.
	useEffect(() => {
		if (!iphone) return;
		const onUnauthorized = () => {
			setPairingError("Token refuse par Eve Core (unauthorized) : rescanne le QR affiche sur le PC ou colle le nouveau token.");
			setPaired(false);
		};
		window.addEventListener(IPHONE_UNAUTHORIZED_EVENT, onUnauthorized);
		return () => window.removeEventListener(IPHONE_UNAUTHORIZED_EVENT, onUnauthorized);
	}, [iphone]);
	// Clavier iOS : app bornee au visual viewport, jamais 100dvh seul
	// (layout viewport inchange clavier ouvert, voir visual-viewport.ts).
	useEffect(() => {
		if (!iphone) return;
		return installVisualViewportSync(window, document.documentElement);
	}, [iphone]);
	const visibleSections = iphone ? sections : sections.filter((s) => s.id !== "chat");
	const [theme, setTheme] = useState<Theme>(initialTheme);
	const [section, setSection] = useState<SectionId>("overview");
	const [query, setQuery] = useState("");
	const [coreCards, setCoreCards] = useState<CoreAgentCard[]>(() => getCoreRegistryCards());
	const [coreAgents, setCoreAgents] = useState<CoreAgentsState>(() => getCoreAgentsState());
	const [plansState, setPlansState] = useState<CorePlansState>(() => getCorePlansState());
	const [searchOpen, setSearchOpen] = useState(false);
	useEffect(() => subscribeCoreRegistry(setCoreCards), []);
	useEffect(() => subscribeCoreAgentsState(setCoreAgents), []);
	useEffect(() => subscribeCorePlans(setPlansState), []);
	const [runState, setRunState] = useState<CoreRunState>(() => getCoreRunState());
	useEffect(() => subscribeCoreRun(setRunState), []);
	const [chatOpen, setChatOpen] = useState(initialChatOpen);
	const [chatPref, setChatPref] = useState(initialChatOpen);
	const [navOpen, setNavOpen] = useState(false);
	const [alerts, setAlerts] = useState(true);
	const [dense, setDense] = useState(false);
	const [messages, setMessages] = useState<ChatMessage[]>(isTauri() || iphone ? [] : initialMessages);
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
	const go = (s: SectionId) => {
		setSection(s);
		setNavOpen(false);
	};
	// Point 1.4 : bloqués Core vivants seulement (connecté, dédupliqués).
	const blocked = coreAgents.connected ? blockedCoreAgents(coreAgents.cards) : [];
	const goBlocked = (agentId?: number) => {
		const target = agentId ?? blocked[0]?.agent_id;
		if (target !== undefined) requestNavTarget("core-agent", String(target));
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
				agents: coreMatches.length,
				commands: runState.runs.filter((r) =>
					`${r.cmd_redacted} ${r.submitted_by} ${r.lane ?? ""} ${r.status}`
						.toLowerCase()
						.includes(q),
				).length,
			}
		: null;
	const runningCount = coreCards.filter((c) => c.status === "running" && !c.archived).length;
	const runShadowCounts = runCounts(runState.runs);
	const runShadowActive = runShadowCounts.queued + runShadowCounts.running;
	const runCountLabel = runState.snapshotReceived
		? `Eve Run Core shadow, ${runShadowActive} commandes actives (${runShadowCounts.queued} en file, ${runShadowCounts.running} en cours), pont ${runState.bridgeOnline ? "en ligne" : "hors ligne"}, executor v5 prod intacte`
		: "Eve Run, pas encore de snapshot Core shadow reçu, aucun compteur inventé";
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
		readOnly: iphone,
	};
	if (iphone && !paired) {
		return (
			<main className="iphone-pairing" data-theme={theme}>
				<h1>Eve Dashboard</h1>
				<p className="muted">Appairage iPhone : colle le token, ou ouvre le lien QR (token apres le # : jamais envoye au serveur, efface de adresse, garde sur cet iPhone). Chat actionnable, autres sections en lecture seule.</p>
				{pairingError && <p className="muted" role="alert">{pairingError}</p>}
				<form onSubmit={(e) => { e.preventDefault(); const token = normalizeIphoneTokenInput(pairingToken); if (!token) return; storeIphoneToken(token); setPairingToken(""); setPairingError(""); setPaired(true); }}>
					<label htmlFor="iphone-token">Token iPhone</label>
					<input id="iphone-token" type="password" autoComplete="off" autoCapitalize="none" autoCorrect="off" spellCheck={false} value={pairingToken} onChange={(e) => setPairingToken(e.target.value)} placeholder="Coller le token" />
					<button type="submit" className="btn btn-accent">Appairer et ouvrir le Dashboard</button>
				</form>
			</main>
		);
	}
	return (
		<div
			className='app'
			data-variant='mix'
			data-theme={theme}
			data-density={dense ? "compact" : "normal"}
			data-iphone={iphone || undefined}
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
						<span className="muted small">{iphone ? "iPhone - chat + lecture" : "Eve Core shadow"}</span>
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
					{visibleSections.map((s) => {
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
									{(s.id === "agents" ? runningCount : s.id === "plans" ? activeRootPlans : s.id === "run" ? (runState.snapshotReceived ? runShadowActive : undefined) : s.count) !== undefined && (
										<span className='nav-count num' aria-hidden='true'>
											{s.id === "agents" ? runningCount : s.id === "plans" ? activeRootPlans : s.id === "run" ? (runState.snapshotReceived ? runShadowActive : undefined) : s.count}
										</span>
									)}
								</button>
							</li>
						);
					})}
				</ul>
				<div className='sidebar-foot'>
					<SidebarStatus />
					{iphone && <button type="button" className="btn btn-ghost" onClick={() => { forgetIphoneToken(); window.location.reload(); }}>Oublier le token iPhone</button>}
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
							onClick={() => goBlocked()}
						>
							<span className='dot dot-warning' aria-hidden='true' />{" "}
							{blocked.length}
							<span className='pill-label'>
								{" "}
								bloqué{blocked.length > 1 ? "s" : ""}
							</span>
						</button>
					)}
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
					{!iphone && (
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
					)}
				</header>
				<main id='contenu' className={iphone && section === "chat" ? "content content-chat-iphone" : "content"} tabIndex={-1}>
					<Suspense fallback={<SectionFallback />}>
						{section === "overview" && <Overview {...props} />}
						{section === "agents" && <Agents {...props} />}
						{section === "run" && <EveRun {...props} />}
						{section === "monitoring" && <Monitoring {...props} />}
						{section === "plans" && <Plans />}
						{section === "chat" && <div className="stack iphone-chat-section"><CoreChat iphone /></div>}
						{section === "panel" && <PanelSection {...props} />}
					</Suspense>
				</main>
			</div>
			{chatOpen && !iphone && (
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
			{iphone && (
				<nav className="mobile-tabs" aria-label="Sections Eve Dashboard">
					{visibleSections.map((s) => {
						const Icon = s.icon;
						return (
							<button key={s.id} type="button" className={"mobile-tab" + (section === s.id ? " active" : "")} aria-current={section === s.id ? "page" : undefined} onClick={() => go(s.id)}>
								<Icon size={20} aria-hidden="true" />
								<span>{s.id === "overview" ? "Accueil" : s.id === "agents" ? "Agents" : s.id === "run" ? "Run" : s.id === "monitoring" ? "Monitor" : s.id === "panel" ? "Panneau" : s.label}</span>
							</button>
						);
					})}
				</nav>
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
		<div className="chat-head"><strong>Chat avec Eve</strong>{chatTab === 'v5' && <span className="muted small chat-head-detail" title={presenceLabel ? `${detail} · ${presenceLabel}` : detail}>{detail}{presenceLabel ? ` · ${presenceLabel}` : ''}</span>}
			<button type="button" className="btn btn-ghost" aria-label="Fermer le chat" onClick={onClose}><X size={18} aria-hidden="true" /></button></div>
		<div className="chat-tabs" role="tablist" aria-label="Canal de chat">
			<button type="button" role="tab" aria-selected={chatTab === 'v5'} className={`chat-tab${chatTab === 'v5' ? ' active' : ''}`} onClick={() => setChatTab('v5')} data-testid="chat-tab-v5">v5 prod</button>
			<button type="button" role="tab" aria-selected={chatTab === 'core'} className={`chat-tab${chatTab === 'core' ? ' active' : ''}`} onClick={() => setChatTab('core')} data-testid="chat-tab-core">Core shadow</button>
		</div>
		{chatTab === 'core' ? <Suspense fallback={<SectionFallback />}><CoreChat /></Suspense> : <>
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
