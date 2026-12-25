import { useEffect, useRef, useState } from "react";
import type { Agent, AgentStatus, AgentTreeNode, RunCommandStatus, RunLane, RunPlanCard } from "../data";
import type { Tone } from "../components";
import { consumeNavTarget, peekNavTarget, revealNavTarget, type NavTargetKind } from "../lib/nav-target";
export type AgentFilter = AgentStatus | "all";
export type Props = {
	query: string;
	setQuery: (q: string) => void;
	toast: (m: string) => void;
	go: (s: "agents" | "run" | "monitoring") => void;
	alerts: boolean;
	setAlerts: (v: boolean) => void;
	dense: boolean;
	setDense: (v: boolean) => void;
	chatPref: boolean;
	setChatPref: (v: boolean) => void;
	onSeeBlocked: () => void;
	agentFilter: AgentFilter;
	setAgentFilter: (f: AgentFilter) => void;
	openAgent: string | null;
	setOpenAgent: (id: string | null) => void;
	theme: "dark" | "light";
	/** Sous-Agents via eve-client : réel (Tauri) ou mock étiqueté. Pyramides : nouveautés fictives. */
	agents: Agent[];
	agentsDetail: string;
	agentsReal: boolean;
};
export const match = (q: string, ...parts: string[]) =>
	!q.trim() || parts.join(" ").toLowerCase().includes(q.trim().toLowerCase());
/** Priorité d'affichage : bloqués, puis échecs, en cours, terminés. */
const priority: Record<AgentStatus, number> = {
	blocked: 0,
	failed: 1,
	running: 2,
	done: 3,
};
export const byPriority = (a: Agent, b: Agent) =>
	priority[a.status] - priority[b.status];

/** Avancement agrégé : un parent vaut la moyenne arrondie de ses enfants directs, une feuille son champ progress (backend de suivi futur). */
export const nodeProgress = (n: AgentTreeNode): number =>
	n.children?.length
		? Math.round(n.children.reduce((acc, c) => acc + nodeProgress(c), 0) / n.children.length)
		: n.progress;
export const flattenNodes = (n: AgentTreeNode): AgentTreeNode[] => [
	n,
	...(n.children ?? []).flatMap(flattenNodes),
];

/** Vue Pyramide (Eve Run) : plan → voies → commandes, mêmes plans actifs que Sous-Agents. */
export const runStatusMeta: Record<RunCommandStatus, { label: string; tone: Tone }> = {
	pending: { label: "En attente", tone: "neutral" },
	running: { label: "En cours", tone: "info" },
	done: { label: "Terminée", tone: "success" },
	failed: { label: "Échouée", tone: "error" },
};
/** Agrégats recalculés par l'UI : voie = moyenne de ses commandes, plan = moyenne de ses voies. */
export const laneProgress = (lane: RunLane): number =>
	lane.commands.length
		? Math.round(
				lane.commands.reduce((acc, c) => acc + c.progress, 0) /
					lane.commands.length,
			)
		: 0;
export const runPlanProgress = (plan: RunPlanCard): number =>
	plan.lanes.length
		? Math.round(
				plan.lanes.reduce((acc, l) => acc + laneProgress(l), 0) /
					plan.lanes.length,
			)
		: 0;
export const runCounters = (plan: RunPlanCard): Record<RunCommandStatus, number> => {
	const counters: Record<RunCommandStatus, number> = {
		pending: 0,
		running: 0,
		done: 0,
		failed: 0,
	};
	for (const lane of plan.lanes)
		for (const c of lane.commands) counters[c.status] += 1;
	return counters;
};
export const runPlanMatches = (plan: RunPlanCard, q: string): boolean =>
	match(q, plan.title, plan.task) ||
	plan.lanes.some(
		(lane) =>
			match(q, lane.name, lane.task) ||
			lane.commands.some((c) =>
				match(
					q,
					c.command,
					c.task,
					c.worker,
					runStatusMeta[c.status].label,
				),
			),
	);
export const laneStatus = (lane: RunLane): RunCommandStatus =>
	lane.commands.some((c) => c.status === "running")
		? "running"
		: lane.commands.some((c) => c.status === "failed")
			? "failed"
			: lane.commands.some((c) => c.status === "pending")
				? "pending"
				: "done";


/**
 * Navigation ciblée depuis la Vue d'ensemble : le clic sur une mini-carte
 * mémorise l'élément exact (nœud agent ou commande Eve Run), puis la section
 * cible, au montage, force la vue Pyramide, déplie les ancêtres, scrolle
 * jusqu'à l'élément, le surligne temporairement et lui donne le focus.
 * État module (pas de backend) : les sections sont démontées à la navigation.
 */
export function useNavHighlight(kind: NavTargetKind, reveal: (id: string) => void) {
	const [highlight, setHighlight] = useState<string | null>(null);
	const revealRef = useRef(reveal);
	revealRef.current = reveal;
	useEffect(() => {
		const id = peekNavTarget(kind);
		if (!id) return;
		revealRef.current(id);
		setHighlight(id);
		let raf2 = 0;
		const raf1 = requestAnimationFrame(() => {
			raf2 = requestAnimationFrame(() => {
				// Consommé seulement ici : en StrictMode (dev), le premier
				// montage est nettoyé avant ce frame, le second rejoue.
				if (revealNavTarget(kind, id)) consumeNavTarget(kind, id);
			});
		});
		const timer = window.setTimeout(() => setHighlight(null), 2800);
		return () => {
			cancelAnimationFrame(raf1);
			cancelAnimationFrame(raf2);
			window.clearTimeout(timer);
		};
	}, [kind]);
	return highlight;
}

export const filters: { id: AgentFilter; label: string }[] = [
	{ id: "all", label: "Tous" },
	{ id: "running", label: "En cours" },
	{ id: "done", label: "Terminés" },
	{ id: "failed", label: "Échecs" },
	{ id: "blocked", label: "Bloqués" },
];

export const formatSimDuration = (ms: number) =>
	(ms / 1000).toFixed(1).replace(".", ",") + " s";
export const nowTime = () =>
	new Date().toLocaleTimeString("fr-FR", {
		hour: "2-digit",
		minute: "2-digit",
		second: "2-digit",
	});
