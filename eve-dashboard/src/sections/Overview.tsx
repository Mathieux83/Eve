import { useEffect, useState } from "react";
import { TriangleAlert } from "lucide-react";
import {
	blockedCoreAgents,
	coreAgentCounters,
	getCoreAgentsState,
	subscribeCoreAgentsState,
	type CoreAgentsState,
} from "../lib/eve-core-agents";
import { agentPlans } from "../data";
import { lanes } from "../data";
import { nextSteps } from "../data";
import { runPlans } from "../data";
import { Kpi } from "../components";
import { Panel } from "../components";
import { ToneBadge } from "../components";
import { formatDuration } from "../components";
import { OverviewCore } from "../CoreOverview";
import type { Props } from "./shared";
import { match } from "./shared";
import { flattenNodes } from "./shared";
import { runPlanMatches } from "./shared";

export function Overview({
	query,
	setQuery,
	toast,
	go,
	alerts,
	onSeeBlocked,
}: Props) {
	// Point 1.2 : compteurs accueil depuis Eve Core seul (store publié par
	// le singleton monitor R1), plus aucun polling v5 getAgents à l'accueil.
	const [coreAgents, setCoreAgents] = useState<CoreAgentsState>(() =>
		getCoreAgentsState(),
	);
	useEffect(() => subscribeCoreAgentsState(setCoreAgents), []);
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
					detail='par affectation terminée aujourd’hui (Paris)'
				/>
			</div>
			<OverviewCore query={query} go={go} />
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

/** Vue Pyramide : une carte par plan actif, coordinateur → superviseurs → workers. */
