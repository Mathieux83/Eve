/**
 * Partagé sections (point 3.6) : Props et match seuls. Les agrégats
 * template morts (prouvés par grep) sont supprimés.
 */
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
	onSeeBlocked: (agentId: number) => void;
	theme: "dark" | "light";
	readOnly: boolean;
};
export const match = (q: string, ...parts: string[]) =>
	!q.trim() || parts.join(" ").toLowerCase().includes(q.trim().toLowerCase());
