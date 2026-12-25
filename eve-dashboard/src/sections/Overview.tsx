import { TriangleAlert } from "lucide-react";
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
	agents,
	agentsReal,
}: Props) {
	const running = agents.filter((a) => a.status === "running").length;
	const doneAgents = agents.filter((a) => a.status === "done");
	const failed = agents.filter((a) => a.status === "failed").length;
	const blockedAgents = agents.filter((a) => a.status === "blocked");
	const blocked = blockedAgents[0];
	const avgDone = doneAgents.length
		? doneAgents.reduce((s, a) => s + a.durationSec, 0) / doneAgents.length
		: 0;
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
			{alerts && blocked && (
				<div className='alert'>
					<TriangleAlert size={18} aria-hidden='true' />
					<p>
						<strong>
							{blockedAgents.length} agent{blockedAgents.length > 1 ? "s" : ""}{" "}
							bloqué{blockedAgents.length > 1 ? "s" : ""} :
						</strong>{" "}
						{blocked.name} — {blocked.lastStep.toLowerCase()}.
					</p>
					<button type='button' className='btn' onClick={onSeeBlocked}>
						Voir le blocage
					</button>
				</div>
			)}
			<div className='kpi-grid'>
				<Kpi
					label='Agents en cours'
					value={String(running)}
					detail={agentsReal ? `${agents.length} agents suivis (réel)` : "données fictives (mock)"}
				/>
				<Kpi
					label='Terminés aujourd’hui'
					value={String(doneAgents.length)}
					detail={agentsReal ? "statuts réels terminés" : "rapports validés (fictif)"}
				/>
				<Kpi
					label='Échecs'
					value={String(failed)}
					detail={`${blockedAgents.length} bloqué${blockedAgents.length > 1 ? "s" : ""} en plus`}
					tone={failed > 0 ? "error" : undefined}
				/>
				<Kpi
					label='Durée moyenne'
					value={formatDuration(avgDone)}
					detail='par agent terminé'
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
