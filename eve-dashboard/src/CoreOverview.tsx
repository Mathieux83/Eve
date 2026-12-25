/**
 * Vue d'ensemble + Monitoring branchés Eve Core (étape 3, point 3.3) :
 * mini-cartes agents depuis les cartes Core (plans actifs, compteurs,
 * progression officielle), Eve Run réel existant (eve-client v5), résumé
 * monitoring PC/VM et détail Monitoring (RAM VM segmentée sur 8 Go
 * physiques, enveloppe secondaire étiquetée). Push WSS uniquement, aucun
 * polling ; états offline/stale/vide honnêtes, aucune donnée inventée.
 */
import { useEffect, useMemo, useState } from "react";
import { EmptyState, Gauge, Panel, ProgressBar, StatusBadge, ToneBadge } from "./components";
import type { Tone } from "./components";
import { useCoreConfig } from "./CoreAgents";
import {
	buildCoreTree,
	matchesCoreAgent,
	publishCoreRegistryCards,
	searchCoreAgents,
	type CoreAgentCard,
	type CoreTreeNode,
} from "./lib/eve-core-agents";
import {
	connectCoreMonitor,
	initialCoreMonitorState,
	snapshotFreshness,
	vmMemorySegments,
	type CoreMonitorState,
	type PcSnapshot,
	type SnapshotFreshness,
	type VmSnapshot,
} from "./lib/eve-core-monitor";
import { publishCorePlansState } from "./lib/eve-core-plans";
import { publishCoreChatState } from "./lib/eve-core-chat";
import { publishCorePanelState } from "./lib/eve-core-panel";
import { publishCoreRunState, runCounts } from "./lib/eve-core-run";
import { publishCorePtyState } from "./lib/eve-core-pty";
import { eveClient, formatPickup, isTauri, type EveRunHistoryEntry } from "./lib/eve-client";
import { requestNavTarget } from "./lib/nav-target";

type Go = (s: "agents" | "run" | "monitoring") => void;

function useCoreMonitor(): {
	state: CoreMonitorState;
	hasToken: boolean;
	configError: string | null;
	provisioning: boolean;
	now: number;
} {
	const [state, setState] = useState<CoreMonitorState>(initialCoreMonitorState);
	const [now, setNow] = useState(() => Date.now());
	const { config, configError } = useCoreConfig();
	useEffect(() => {
		if (!config?.token) return;
		const connection = connectCoreMonitor(config.url, config.clientId, config.token, setState);
		return () => connection.close();
	}, [config]);
	// Recherche globale : la sidebar (toujours montée) publie le registre
	// reçu en push, sans connexion supplémentaire pour l'en-tête.
	useEffect(() => {
		if (state.agents.cards.length) publishCoreRegistryCards(state.agents.cards);
	}, [state.agents.cards]);
	// Plans live (étape 4) : même connexion, état publié pour la section
	// Plans, la recherche globale et le compteur sidebar. Zéro polling.
	useEffect(() => {
		publishCorePlansState(state.plans);
	}, [state.plans]);
	// Chat Core shadow (étape 5) : même connexion, état publié pour
	// l'onglet Core shadow du panneau chat. Zéro polling, v5 inchangée.
	useEffect(() => {
		publishCoreChatState(state.chat);
	}, [state.chat]);
	// Panneau Eve shadow (étape 6) : même connexion, état publié pour la
	// section Panneau Eve. Zéro polling, write-queue v5 fallback intacte.
	useEffect(() => {
		publishCorePanelState(state.panel);
	}, [state.panel]);
	// Eve Run shadow (étape 7) : même connexion, état publié pour la
	// section Eve Run et l'indicateur sidebar. Zéro polling, v5 intacte.
	useEffect(() => {
		publishCoreRunState(state.run);
	}, [state.run]);
	// PTY Core shadow (étape 8) : même connexion, état sessions/agent
	// publié pour l'onglet Shell PTY Core. Zéro polling, relay fallback.
	useEffect(() => {
		publishCorePtyState(state.pty);
	}, [state.pty]);
	// Horloge d'affichage de la fraîcheur uniquement (aucune requête réseau).
	useEffect(() => {
		const timer = window.setInterval(() => setNow(Date.now()), 5000);
		return () => window.clearInterval(timer);
	}, []);
	return {
		state,
		hasToken: Boolean(config?.token),
		configError,
		provisioning: config === null && configError === null,
		now,
	};
}

const fmtBytes = (bytes: number | null): string => {
	if (bytes === null) return "-";
	const gib = bytes / 1024 ** 3;
	if (gib >= 1) return `${gib.toLocaleString("fr-FR", { maximumFractionDigits: 1 })} Gio`;
	return `${Math.round(bytes / 1024 ** 2)} Mio`;
};
const fmtPct = (pct: number | null): string =>
	pct === null ? "-" : `${pct.toLocaleString("fr-FR", { maximumFractionDigits: 1 })} %`;
const fmtAge = (collectedAt: string | null, now: number): string => {
	if (!collectedAt) return "heure de collecte inconnue";
	const ageSec = Math.max(0, Math.round((now - Date.parse(collectedAt)) / 1000));
	if (Number.isNaN(ageSec)) return collectedAt;
	return ageSec < 5 ? "à l'instant" : `il y a ${ageSec} s`;
};
const fmtCollected = (iso: string | null): string => {
	if (!iso) return "-";
	const date = new Date(iso);
	if (Number.isNaN(date.getTime())) return iso;
	return date.toLocaleString("fr-FR", {
		timeZone: "Europe/Paris",
		day: "2-digit", month: "2-digit", hour: "2-digit", minute: "2-digit", second: "2-digit",
	});
};
const fmtUptime = (sec: number | null): string => {

	if (sec === null) return "-";
	const days = Math.floor(sec / 86400);
	const hours = Math.floor((sec % 86400) / 3600);
	const minutes = Math.floor((sec % 3600) / 60);
	return days > 0 ? `${days} j ${hours} h` : hours > 0 ? `${hours} h ${minutes} min` : `${minutes} min`;
};

const freshnessMeta: Record<SnapshotFreshness, { label: string; tone: Tone }> = {
	live: { label: "en direct", tone: "success" },
	stale: { label: "périmé", tone: "warning" },
	offline: { label: "hors ligne", tone: "error" },
	empty: { label: "aucune mesure", tone: "neutral" },
};

function FreshnessBadge({
	snapshot,
	connected,
	now,
}: {
	snapshot: { collectedAt: string | null; stale: boolean } | null;
	connected: boolean;
	now: number;
}) {
	const freshness = snapshotFreshness(snapshot, connected, now);
	const meta = freshnessMeta[freshness];
	return (
		<ToneBadge tone={meta.tone}>
			{meta.label}
			{snapshot ? ` · ${fmtAge(snapshot.collectedAt, now)}` : ""}
		</ToneBadge>
	);
}

function CoreOfflineNote({
	hasToken,
	configError,
	provisioning,
	state,
}: {
	hasToken: boolean;
	configError: string | null;
	provisioning: boolean;
	state: CoreMonitorState;
}) {
	if (configError) {
		return (
			<p className='muted' role='alert'>
				Provisionnement Eve Core impossible : {configError}. Aucune donnée inventée en
				attendant.
			</p>
		);
	}
	if (provisioning) {
		return <p className='muted'>Provisionnement du jeton Eve Core par l'application…</p>;
	}
	if (!hasToken) {
		return (
			<p className='muted'>
				Aucun jeton Core (mode dev navigateur) : définissez <code>eve-core-token</code> dans le
				stockage local (client <code>dashboard-pc</code>, scopes <code>agents:read</code> +{" "}
				<code>monitor:read</code>), puis rechargez. Dans l'exe, le jeton est lu par Rust
				depuis <code>dashboard-pc.token</code>. Aucune donnée inventée en attendant.
			</p>
		);
	}
	if (!state.connected) {
		return (
			<p className='muted' role='alert'>
				Eve Core injoignable ou refusé{state.lastError ? ` : ${state.lastError}` : ""}.
				Reconnexion automatique en cours (port 2027) ; les dernières mesures connues restent
				affichées avec leur fraîcheur.
			</p>
		);
	}
	return null;
}

const flattenTree = (node: CoreTreeNode): CoreAgentCard[] => [
	node.card,
	...node.children.flatMap(flattenTree),
];

function AgentMiniCards({ state, hasToken, configError, provisioning, query, go }: {
	state: CoreMonitorState;
	hasToken: boolean;
	configError: string | null;
	provisioning: boolean;
	query: string;
	go: Go;
}) {
	const roots = useMemo(() => buildCoreTree(state.agents.cards), [state.agents.cards]);
	const q = query.trim().toLowerCase();
	const shown = roots.filter(
		(root) => !q || flattenTree(root).some((c) => matchesCoreAgent(c, query)),
	);
	const registryMatches = q ? searchCoreAgents(state.agents.cards, query).length : 0;
	return (
		<Panel
			title='Plans actifs - agents Eve Core'
			action={
				<button type='button' className='btn btn-ghost panel-action' onClick={() => go("agents")}>
					Tout voir
				</button>
			}
		>
			<CoreOfflineNote hasToken={hasToken} configError={configError} provisioning={provisioning} state={state} />
			{shown.length ? (
				<ul className='rows'>
					{shown.map((root) => {
						const cards = flattenTree(root);
						const count = (status: CoreAgentCard["status"]) =>
							cards.filter((c) => c.status === status).length;
						const official = root.card.progress_official_pct;
						return (
							<li key={root.card.agent_id}>
								<button
									type='button'
									className='row-btn mini-pyramid-row'
									onClick={() => {
										requestNavTarget("core-agent", String(root.card.agent_id));
										go("agents");
									}}
									aria-label={`Voir ${root.card.name} dans Sous-Agents (pyramide Core)`}
								>
									<span className='mini-pyramid-main'>
										<span className='mini-pyramid-head'>
											<strong className='mini-pyramid-title'>
												{root.card.job ?? root.card.task ?? root.card.name}
											</strong>
											{root.card.status === "idle" ? (
												<ToneBadge tone='neutral'>Libre</ToneBadge>
											) : (
												<StatusBadge status={root.card.status} />
											)}
										</span>
										<span className='muted small'>
											{root.card.name} (ID {root.card.agent_id}) ·{" "}
											<span className='num'>{count("running")}</span> en cours ·{" "}
											<span className='num'>{count("blocked")}</span> bloqué
											{count("blocked") > 1 ? "s" : ""} ·{" "}
											<span className='num'>{count("done")}</span> terminé
											{count("done") > 1 ? "s" : ""}
											{count("failed") > 0 && (
												<>
													{" "}· <span className='num'>{count("failed")}</span> échec
													{count("failed") > 1 ? "s" : ""}
												</>
											)}
										</span>
										<span className='pyramid-progress-row'>
											{official === null ? (
												<span className='muted small'>
													Progression officielle : - (aucun point vérifiable)
												</span>
											) : (
												<>
													<ProgressBar
														value={official}
														label={`Progression officielle de ${root.card.name} : ${official} pour cent`}
													/>
													<strong className='num pyramid-pct'>{official} % officiel</strong>
												</>
											)}
										</span>
										<span className='muted small'>
											Points prouvés {root.card.points_proven_weight}/
											{root.card.points_total_weight}
										</span>
									</span>
								</button>
							</li>
						);
					})}
				</ul>
			) : (
				hasToken &&
				state.connected && (
					<p className='muted'>
					{q
						? registryMatches
							? `Aucun plan actif Core ne correspond, mais ${registryMatches} identité(s) du registre correspondent : ouvrez un résultat de la recherche globale ou Sous-Agents (pyramide registre, libres comprises).`
							: "Aucun plan actif ni identité du registre Core ne correspond à la recherche."
							: "Aucune affectation active dans le registre Core : les identités libres sont dans Sous-Agents, pyramide registre."}
					</p>
				)
			)}
		</Panel>
	);
}

function RunMiniCards({ query, go }: { query: string; go: Go }) {
	const [history, setHistory] = useState<EveRunHistoryEntry[] | null>(null);
	const [error, setError] = useState<string | null>(null);
	useEffect(() => {
		if (!isTauri()) return;
		eveClient
			.eveRunHistory(8)
			.then(setHistory)
			.catch((e: unknown) => setError(String(e instanceof Error ? e.message : e)));
	}, []);
	const q = query.trim().toLowerCase();
	const shown = (history ?? []).filter((h) => !q || h.cmd.toLowerCase().includes(q));
	const pending = (history ?? []).filter((h) => h.state === "pending").length;
	const failed = (history ?? []).filter((h) => h.state === "done" && h.exit_code !== 0).length;
	const done = (history ?? []).filter((h) => h.state === "done" && h.exit_code === 0).length;
	return (
		<Panel
			title='Eve Run - historique réel (executor v5)'
			action={
				<button type='button' className='btn btn-ghost panel-action' onClick={() => go("run")}>
					Tout voir
				</button>
			}
		>
			{!isTauri() ? (
				<p className='muted'>
					Historique Eve Run réel disponible uniquement dans l'exe Eve Dashboard ; dans le
					navigateur, rien n'est exécuté ni inventé.
				</p>
			) : error ? (
				<p className='muted' role='alert'>
					Historique Eve Run illisible : {error}
				</p>
			) : history === null ? (
				<p className='muted'>Lecture de la file Eve Run…</p>
			) : shown.length ? (
				<>
					<p className='muted small'>
						<span className='num'>{pending}</span> en attente/en cours ·{" "}
						<span className='num'>{done}</span> terminée{done > 1 ? "s" : ""} ·{" "}
						<span className='num'>{failed}</span> échouée{failed > 1 ? "s" : ""} (8 dernières
						commandes réelles)
					</p>
					<ul className='rows'>
						{shown.map((h) => (
							<li key={h.id}>
								<button
									type='button'
									className='row-btn mini-pyramid-row'
									onClick={() => {
										requestNavTarget("run-real", h.id);
										go("run");
									}}
									aria-label={`Voir la commande ${h.cmd} dans Eve Run`}
								>
									<span className='mini-pyramid-main'>
										<span className='mini-pyramid-head'>
											<strong className='mini-pyramid-title mono ellipsis' title={h.cmd}>
												{h.cmd}
											</strong>
											{h.state === "done" ? (
												<ToneBadge tone={h.exit_code === 0 ? "success" : "error"}>
													code {h.exit_code}
												</ToneBadge>
											) : (
												<ToneBadge tone='info'>en cours</ToneBadge>
											)}
										</span>
										<span className='muted small num'>
											{h.ts ? new Date(h.ts).toLocaleTimeString("fr-FR") : "-"} ·{" "}
											{formatPickup(h.pickup_ms)} · {h.id}
										</span>
									</span>
								</button>
							</li>
						))}
					</ul>
				</>
			) : (
				<p className='muted'>
					{q
						? "Aucune commande Eve Run réelle ne correspond à la recherche."
						: "Aucune commande réelle dans la file Eve Run."}
				</p>
			)}
		</Panel>
	);
}

function MonitorSummary({ state, hasToken, configError, provisioning, now, go }: {
	state: CoreMonitorState;
	hasToken: boolean;
	configError: string | null;
	provisioning: boolean;
	now: number;
	go: Go;
}) {
	const { pc, vm } = state;
	return (
		<Panel
			title='Monitoring PC + VM (Eve Core)'
			action={
				<button type='button' className='btn btn-ghost panel-action' onClick={() => go("monitoring")}>
					Détail
				</button>
			}
		>
			<CoreOfflineNote hasToken={hasToken} configError={configError} provisioning={provisioning} state={state} />
			<div className='monitor-summary-grid'>
				<button
					type='button'
					className='row-btn monitor-summary-card'
					onClick={() => go("monitoring")}
					aria-label='Voir le détail monitoring PC'
				>
					<span className='mini-pyramid-head'>
						<strong>PC de Mathieux</strong>
						<FreshnessBadge snapshot={pc} connected={state.connected} now={now} />
					</span>
					{pc ? (
						<span className='muted small'>
							CPU {fmtPct(pc.cpuPct)} · RAM {fmtBytes(pc.memoryUsedBytes)} /{" "}
							{fmtBytes(pc.memoryTotalBytes)} ({fmtPct(pc.memoryPct)}) · uptime{" "}
							{fmtUptime(pc.uptimeSeconds)}
							{pc.warnings.length > 0 && (
								<> · {pc.warnings.length} alerte{pc.warnings.length > 1 ? "s" : ""}</>
							)}
						</span>
					) : (
						<span className='muted small'>Aucune mesure PC reçue de Core.</span>
					)}
				</button>
				<button
					type='button'
					className='row-btn monitor-summary-card'
					onClick={() => go("monitoring")}
					aria-label='Voir le détail monitoring VM'
				>
					<span className='mini-pyramid-head'>
						<strong>VM Eve</strong>
						<FreshnessBadge snapshot={vm} connected={state.connected} now={now} />
					</span>
					{vm ? (
						<span className='muted small'>
							CPU {fmtPct(vm.cpuPct)} · RAM travail {fmtBytes(vm.workingBytes)} (
							{fmtPct(vm.workingPct)} de {fmtBytes(vm.physicalBytes)} physiques) · balloon hôte{" "}
							{fmtPct(vm.balloonPct)} · GPU {vm.gpuPresent ? "présent" : "absent"}
						</span>
					) : (
						<span className='muted small'>Aucune mesure VM reçue de Core.</span>
					)}
				</button>
			</div>
		</Panel>
	);
}

/** Blocs réels de la Vue d'ensemble (agents Core, Eve Run v5, monitoring). */
export function OverviewCore({ query, go }: { query: string; go: Go }) {
	const { state, hasToken, configError, provisioning, now } = useCoreMonitor();
	return (
		<>
			<div className='grid-2'>
				<AgentMiniCards state={state} hasToken={hasToken} configError={configError} provisioning={provisioning} query={query} go={go} />
				<RunMiniCards query={query} go={go} />
			</div>
			<MonitorSummary state={state} hasToken={hasToken} configError={configError} provisioning={provisioning} now={now} go={go} />
		</>
	);
}

/** Barre RAM VM segmentée : dénominateur = total physique (8 Go). */
function VmRamBar({ vm }: { vm: VmSnapshot }) {
	const seg = vmMemorySegments(vm);
	const parts = [
		{ key: "working", label: "Travail", pct: seg.workingPct, bytes: seg.workingBytes },
		{ key: "available", label: "Disponible", pct: seg.availablePct, bytes: seg.availableBytes },
		{ key: "balloon", label: "Balloon hôte", pct: seg.balloonPct, bytes: seg.balloonBytes },
	];
	const aria = parts
		.map((p) => `${p.label} ${fmtBytes(p.bytes)} (${fmtPct(p.pct)})`)
		.join(", ");
	return (
		<div className='monitor-ram'>
			<div
				className='monitor-ram-bar'
				role='img'
				aria-label={`RAM VM sur ${fmtBytes(seg.physicalBytes)} physiques : ${aria}`}
			>
				{parts.map((p) => (
					<span
						key={p.key}
						className={`monitor-ram-seg seg-${p.key}`}
						style={{ width: `${Math.min(100, Math.max(0, p.pct ?? 0))}%` }}
					/>
				))}
			</div>
			<ul className='monitor-ram-legend'>
				{parts.map((p) => (
					<li key={p.key}>
						<span className={`monitor-ram-dot seg-${p.key}`} aria-hidden='true' />
						{p.label} : <span className='num'>{fmtBytes(p.bytes)}</span> (
						<span className='num'>{fmtPct(p.pct)}</span> de {fmtBytes(seg.physicalBytes)}{" "}
						physiques)
					</li>
				))}
			</ul>
			{vm.envelopeBytes !== null && (
				<p className='muted small'>
					Enveloppe effective (secondaire, hors dénominateur principal) :{" "}
					<span className='num'>{fmtBytes(vm.envelopeBytes)}</span>
				</p>
			)}
		</div>
	);
}

function DiskRows({ disks }: { disks: PcSnapshot["disks"] }) {
	if (!disks.length) return <p className='muted small'>Aucun disque rapporté.</p>;
	return (
		<ul className='rows'>
			{disks.map((d) => (
				<li key={d.name} className='row'>
					<span className='row-main'>
						<strong className='mono'>{d.name}</strong>
						<span className='muted small num'>
							{fmtBytes(d.usedBytes)} / {fmtBytes(d.totalBytes)}
						</span>
					</span>
					{d.pct !== null && (
						<span className='monitor-disk-gauge'>
							<ProgressBar value={d.pct} label={`Disque ${d.name} : ${fmtPct(d.pct)}`} />
							<strong className='num'>{fmtPct(d.pct)}</strong>
						</span>
					)}
				</li>
			))}
		</ul>
	);
}

function VmPanel({ state, hasToken, configError, provisioning, now }: {
	state: CoreMonitorState;
	hasToken: boolean;
	configError: string | null;
	provisioning: boolean;
	now: number;
}) {
	const vm = state.vm;
	return (
		<Panel
			title='VM Eve - ressources réelles (Eve Core)'
			action={<FreshnessBadge snapshot={vm} connected={state.connected} now={now} />}
		>
			<CoreOfflineNote hasToken={hasToken} configError={configError} provisioning={provisioning} state={state} />
			{!vm ? (
				hasToken && (
					<p className='muted'>
						Aucune mesure VM reçue pour l'instant : l'agent VM pousse ses snapshots sur le canal
						monitor dès qu'il est connecté à Core.
					</p>
				)
			) : (
				<div className='stack'>
					<div className='gauge-grid'>
						<Gauge
							label='CPU VM'
							value={Math.round(vm.cpuPct ?? 0)}
							detail={
								vm.load?.length
									? `load ${vm.load.map((v) => v.toLocaleString("fr-FR", { maximumFractionDigits: 2 })).join(" / ")}`
									: "load inconnu"
							}
						/>
						<Gauge
							label='RAM travail'
							value={Math.round(vm.workingPct ?? 0)}
							detail={`${fmtBytes(vm.workingBytes)} / ${fmtBytes(vm.physicalBytes)} physiques`}
						/>
						<Gauge
							label='Swap'
							value={Math.round(vm.swapPct ?? 0)}
							detail={`${fmtBytes(vm.swapUsedBytes)} / ${fmtBytes(vm.swapTotalBytes)}`}
						/>
					</div>
					<VmRamBar vm={vm} />
					<dl className='kv'>
						<div>
							<dt>PSI mémoire (some/full avg10)</dt>
							<dd className='num'>
								{vm.psi
									? `${fmtPct(vm.psi.memorySomeAvg10)} / ${fmtPct(vm.psi.memoryFullAvg10)}`
									: "non rapporté"}
							</dd>
						</div>
						<div>
							<dt>PSI CPU (some avg10)</dt>
							<dd className='num'>{vm.psi ? fmtPct(vm.psi.cpuSomeAvg10) : "non rapporté"}</dd>
						</div>
						<div>
							<dt>GPU</dt>
							<dd>{vm.gpuPresent === null ? "non rapporté" : vm.gpuPresent ? "présent" : "absent sur la VM"}</dd>
						</div>
						<div>
							<dt>Collecte</dt>
							<dd className='num'>
								{fmtCollected(vm.collectedAt)} ({fmtAge(vm.collectedAt, now)})
							</dd>
						</div>
					</dl>
					<h3>Disques VM</h3>
					<DiskRows disks={vm.disks} />
				</div>
			)}
		</Panel>
	);
}

function PcPanel({ state, hasToken, now }: {
	state: CoreMonitorState;
	hasToken: boolean;
	now: number;
}) {
	const pc = state.pc;
	return (
		<Panel
			title='PC de Mathieux - ressources réelles (Eve Core)'
			action={<FreshnessBadge snapshot={pc} connected={state.connected} now={now} />}
		>
			{!pc ? (
				hasToken && <p className='muted'>Aucune mesure PC reçue pour l'instant.</p>
			) : (
				<div className='stack'>
					<div className='gauge-grid'>
						<Gauge label='CPU PC' value={Math.round(pc.cpuPct ?? 0)} detail='processeur du PC' />
						<Gauge
							label='RAM PC'
							value={Math.round(pc.memoryPct ?? 0)}
							detail={`${fmtBytes(pc.memoryUsedBytes)} / ${fmtBytes(pc.memoryTotalBytes)}`}
						/>
					</div>
					<dl className='kv'>
						<div>
							<dt>Uptime</dt>
							<dd className='num'>{fmtUptime(pc.uptimeSeconds)}</dd>
						</div>
						<div>
							<dt>Collecte</dt>
							<dd className='num'>
								{fmtCollected(pc.collectedAt)} ({fmtAge(pc.collectedAt, now)})
							</dd>
						</div>
					</dl>
					{pc.warnings.length > 0 && (
						<div role='alert'>
							<h3>Alertes</h3>
							<ul className='rows'>
								{pc.warnings.map((w) => (
									<li key={w} className='row'>
										<ToneBadge tone='warning'>alerte</ToneBadge>
										<span>{w}</span>
									</li>
								))}
							</ul>
						</div>
					)}
					<h3>Disques PC</h3>
					<DiskRows disks={pc.disks} />
					<h3>Processus Eve</h3>
					{pc.processes.length ? (
						<ul className='rows'>
							{pc.processes.map((p) => (
								<li key={`${p.name}-${p.pid ?? ""}`} className='row'>
									<span className='row-main'>
										<strong className='mono'>{p.name}</strong>
										<span className='muted small num'>
											{p.pid !== null ? `PID ${p.pid} · ` : ""}CPU {fmtPct(p.cpuPct)} · RAM{" "}
											{fmtBytes(p.memoryBytes)}
										</span>
									</span>
								</li>
							))}
						</ul>
					) : (
						<p className='muted small'>Aucun processus Eve rapporté.</p>
					)}
					<h3>Services Eve</h3>
					{pc.services.length ? (
						<ul className='rows'>
							{pc.services.map((s) => (
								<li key={s.name} className='row'>
									<span className='row-main'>
										<strong>{s.name}</strong>
									</span>
									<ToneBadge tone={s.state === "running" ? "success" : "warning"}>
										{s.state}
									</ToneBadge>
								</li>
							))}
						</ul>
					) : (
						<p className='muted small'>Aucun service Eve rapporté.</p>
					)}
				</div>
			)}
		</Panel>
	);
}

/** Section Monitoring branchée réel (remplace les jauges fictives du template). */
export function MonitoringCore({ query, setQuery }: { query: string; setQuery: (q: string) => void }) {
	const { state, hasToken, configError, provisioning, now } = useCoreMonitor();
	const q = query.trim().toLowerCase();
	const matches = !q || "monitoring pc vm cpu ram disque swap psi gpu balloon".includes(q);
	if (!matches) {
		return (
			<Panel title='Monitoring Eve Core'>
				<EmptyState
					title='Aucune mesure ne correspond'
					detail='Essayez CPU, RAM, Disque, Swap ou PSI.'
					onReset={() => setQuery("")}
				/>
			</Panel>
		);
	}
	return (
		<>
			<VmPanel state={state} hasToken={hasToken} configError={configError} provisioning={provisioning} now={now} />
			<PcPanel state={state} hasToken={hasToken} now={now} />
		</>
	);
}

/**
 * Indicateurs sidebar mesurés (fix 25/12/2026 : plus aucun fictif codé
 * en dur). VM : CPU du snapshot monitor Core + fraîcheur. Eve Run :
 * dernier pickup mesuré dans l'historique réel de la file (executor
 * v5), relu toutes les 15 s ; file illisible ou dev navigateur =
 * libellé honnête, jamais « prêt » affirmé sans mesure.
 */
export function SidebarStatus() {
	const { state, configError, provisioning, now } = useCoreMonitor();
	const [runLabel, setRunLabel] = useState<string>(
		isTauri() ? "mesure du dernier pickup…" : "fictif (dev navigateur)",
	);
	useEffect(() => {
		if (!isTauri()) return;
		let alive = true;
		const read = () => {
			eveClient
				.eveRunHistory(5)
				.then((entries) => {
					if (!alive) return;
					const pending = entries.filter((e) => e.state === "pending").length;
					const lastPickup = entries.find((e) => e.pickup_ms !== null)?.pickup_ms;
					setRunLabel(
						pending > 0
							? `${pending} en attente (executor v5)`
							: lastPickup !== undefined && lastPickup !== null
								? `dernier pickup ${Math.round(lastPickup)} ms (executor v5)`
								: "file lue, aucun pickup mesuré",
					);
				})
				.catch(() => {
					if (alive) setRunLabel("file Eve Run illisible");
				});
		};
		read();
		const timer = window.setInterval(read, 15000);
		return () => {
			alive = false;
			window.clearInterval(timer);
		};
	}, []);
	const runShadow = state.run;
	const runShadowCounts = runCounts(runShadow.runs);
	const runShadowLabel = configError
		? "Core non provisionné"
		: provisioning
			? "provisionnement Core…"
			: !state.connected
				? "Core déconnecté"
				: runShadow.subscribed === false
					? "canal run refusé (scope)"
					: runShadow.bridgeOnline === null
						? "pont inconnu (pas de snapshot)"
						: `${runShadow.bridgeOnline ? "pont en ligne" : "pont hors ligne"} · ${runShadowCounts.queued} en file · ${runShadowCounts.running} en cours`;
	const vm = state.vm;
	const vmLabel = configError
		? "Core non provisionné"
		: provisioning
			? "provisionnement Core…"
			: !state.connected
				? "Core déconnecté"
				: vm?.cpuPct === null || vm?.cpuPct === undefined
					? "CPU — (aucune mesure VM)"
					: `CPU ${fmtPct(vm.cpuPct)} (Core, ${fmtAge(vm.collectedAt, now)}${vm.stale ? ", périmé" : ""})`;
	return (
		<>
			<p>
				<span
					className={`dot ${runLabel.includes("illisible") ? "dot-warning" : "dot-success"}`}
					aria-hidden='true'
				/>{" "}
				Eve Run <span className='muted'>{runLabel}</span>
			</p>
			<p>
				<span
					className={`dot ${state.connected && runShadow.bridgeOnline ? "dot-success" : "dot-warning"}`}
					aria-hidden='true'
				/>{" "}
				Eve Run shadow <span className='muted'>{runShadowLabel}</span>
			</p>
			<p>
				<span
					className={`dot ${state.connected && vm && !vm.stale ? "dot-success" : "dot-warning"}`}
					aria-hidden='true'
				/>{" "}
				VM <span className='muted'>{vmLabel}</span>
			</p>
		</>
	);
}
