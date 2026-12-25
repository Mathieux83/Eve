import { useEffect, useState } from "react";
import { TriangleAlert } from "lucide-react";
import {
	blockedCoreAgents,
	coreAgentCounters,
	getCoreAgentsState,
	subscribeCoreAgentsState,
	type CoreAgentsState,
} from "../lib/eve-core-agents";
import {
	activeRunLanes,
	getCoreRunState,
	runCounts,
	subscribeCoreRun,
	type CoreRunState,
} from "../lib/eve-core-run";
import { Kpi } from "../components";
import { Panel } from "../components";
import { ToneBadge } from "../components";
import { formatDuration } from "../components";
import { OverviewCore } from "../CoreOverview";
import type { Props } from "./shared";
import { match } from "./shared";

export function Overview({ query, go, alerts, onSeeBlocked }: Props) {
	// Point 1.2 : compteurs accueil depuis Eve Core seul (store publié par
	// le singleton monitor R1), plus aucun polling v5 getAgents à l'accueil.
	const [coreAgents, setCoreAgents] = useState<CoreAgentsState>(() =>
		getCoreAgentsState(),
	);
	useEffect(() => subscribeCoreAgentsState(setCoreAgents), []);
	// Point 2.1 : carte Voies Eve Run réelle, consommateur du même store
	// run Core que la section Eve Run (source unique, aucun second calcul).
	const [coreRun, setCoreRun] = useState<CoreRunState>(() => getCoreRunState());
	useEffect(() => subscribeCoreRun(setCoreRun), []);
	const [nowMs, setNowMs] = useState(() => Date.now());
	useEffect(() => {
		const timer = window.setInterval(() => setNowMs(Date.now()), 30_000);
		return () => window.clearInterval(timer);
	}, []);
	const counters = coreAgentCounters(
		coreAgents.cards,
		coreAgents.assignments,
		nowMs,
	);
	const blockedAgents = coreAgents.connected
		? blockedCoreAgents(coreAgents.cards)
		: [];
	const runTotals = runCounts(coreRun.runs);
	const shownLanes = activeRunLanes(coreRun.runs).filter((l) =>
		match(
			query,
			l.lane,
			...l.runs.map((r) => `${r.cmd_redacted} ${r.submitted_by} ${r.status}`),
		),
	);
	return (
		<div className='stack'>
			{alerts && blockedAgents.length > 0 && (
				<div className='alert' role='alert'>
					<TriangleAlert size={18} aria-hidden='true' />
					<p>
						<strong>
							{blockedAgents.length} agent{blockedAgents.length > 1 ? "s" : ""}{" "}
							bloqué{blockedAgents.length > 1 ? "s" : ""} (Core, en direct) :
						</strong>{" "}
						{blockedAgents.map((b) => (
							<button
								key={b.agent_id}
								type='button'
								className='btn btn-ghost'
								onClick={() => onSeeBlocked(b.agent_id)}
								aria-label={`Voir la carte de ${b.name} (ID ${b.agent_id}) dans Sous-Agents`}
							>
								{b.name} (ID {b.agent_id}) —{" "}
								{(b.status_reason || b.job || "blocage signalé").toLowerCase()}
							</button>
						))}
					</p>
				</div>
			)}
			<div className='kpi-grid'>
				<Kpi
					label='Agents en cours'
					value={String(counters.running)}
					detail={
						coreAgents.connected
							? `${coreAgents.cards.length} identités Core, ${counters.blocked} bloqué${counters.blocked > 1 ? "s" : ""}`
							: "Eve Core déconnecté, derniers reçus"
					}
				/>
				<Kpi
					label="Terminés aujourd'hui"
					value={String(counters.doneToday)}
					detail='jour Europe/Paris, historique Core'
				/>
				<Kpi
					label="Échecs aujourd'hui"
					value={String(counters.failedToday)}
					detail={`${counters.blocked} bloqué${counters.blocked > 1 ? "s" : ""} en plus`}
					tone={counters.failedToday > 0 ? "error" : undefined}
				/>
				<Kpi
					label='Durée moyenne du jour'
					value={counters.avgDoneSec === null ? "—" : formatDuration(counters.avgDoneSec)}
					detail="par affectation terminée aujourd'hui (Paris)"
				/>
			</div>
			<OverviewCore query={query} go={go} />
			<Panel
				title='Voies Eve Run (Core)'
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
				<p className='muted small' aria-live='polite'>
					{!coreRun.snapshotReceived
						? "Pas encore de snapshot Eve Run Core : aucune voie affichée, rien d'inventé."
						: `${coreRun.lanes !== null ? `${coreRun.lanes} voie${coreRun.lanes > 1 ? "s" : ""} parallèle${coreRun.lanes > 1 ? "s" : ""}` : "Nombre de voies inconnu"} · ${runTotals.queued} en file${runTotals.deferred ? ` (dont ${runTotals.deferred} différée${runTotals.deferred > 1 ? "s" : ""})` : ""} · ${runTotals.running} en cours${coreRun.connected ? "" : " · Eve Core déconnecté, derniers reçus"}`}
				</p>
				{shownLanes.length ? (
					<ul className='rows'>
						{shownLanes.map((l) => (
							<li key={l.lane} className='row'>
								<span className='row-main'>
									<strong>{l.lane}</strong>
									<span
										className='muted ellipsis'
										title={l.runs[0].cmd_redacted}
									>
										{l.runs[0].cmd_redacted}
									</span>
								</span>
								<ToneBadge tone={l.running ? "info" : "neutral"}>
									{l.running ? `${l.running} en cours` : ""}
									{l.running && l.queued ? " · " : ""}
									{l.queued ? `${l.queued} en file` : ""}
								</ToneBadge>
							</li>
						))}
					</ul>
				) : (
					<p className='muted'>
						{!coreRun.snapshotReceived
							? "En attente du premier snapshot Eve Run Core."
							: query.trim()
								? "Aucune voie active ne correspond à la recherche."
								: "Aucune commande en file ou en cours dans Eve Run Core."}
					</p>
				)}
			</Panel>
		</div>
	);
}
