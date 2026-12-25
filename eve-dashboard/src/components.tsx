import { useId } from "react";
import type { ReactNode } from "react";
import {
	CheckCircle2,
	CircleAlert,
	Clock3,
	LoaderCircle,
	PauseCircle,
} from "lucide-react";
import type { AgentStatus } from "./lib/eve-client";

export type Tone = "success" | "warning" | "error" | "info" | "neutral";
export const statusMeta: Record<AgentStatus, { label: string; tone: Tone }> = {
	running: { label: "En cours", tone: "info" },
	done: { label: "Terminé", tone: "success" },
	failed: { label: "Échec", tone: "error" },
	blocked: { label: "Bloqué", tone: "warning" },
};
const icons = {
	running: LoaderCircle,
	done: CheckCircle2,
	failed: CircleAlert,
	blocked: PauseCircle,
};
const clamp = (v: number) => Math.min(100, Math.max(0, v));
/** Durée explicite, distincte d'une heure : 252 -> « 4 min 12 s ». */
export function formatDuration(sec: number): string {
	const m = Math.floor(sec / 60);
	const s = Math.round(sec % 60);
	return m > 0 ? `${m} min ${s} s` : `${s} s`;
}
export function StatusBadge({ status }: { status: AgentStatus }) {
	const Icon = icons[status];
	const meta = statusMeta[status];
	return (
		<span className={`badge badge-${meta.tone}`}>
			<span className='dot' aria-hidden='true' />
			<Icon
				size={13}
				aria-hidden='true'
				className={status === "running" ? "spin" : ""}
			/>
			{meta.label}
		</span>
	);
}
export function ToneBadge({
	tone,
	children,
	title,
}: {
	tone: Tone;
	children: ReactNode;
	title?: string;
}) {
	return (
		<span className={`badge badge-${tone}`} title={title}>
			<span className='dot' aria-hidden='true' />
			{children}
		</span>
	);
}
export function Panel({
	title,
	action,
	children,
	className = "",
}: {
	title: string;
	action?: ReactNode;
	children: ReactNode;
	className?: string;
}) {
	const titleId = useId();
	return (
		<section className={`panel ${className}`} aria-labelledby={titleId}>
			<div className='panel-head'>
				<h2 id={titleId}>{title}</h2>
				{action}
			</div>
			{children}
		</section>
	);
}
export function Kpi({
	label,
	value,
	detail,
	tone,
}: {
	label: string;
	value: string;
	detail: string;
	tone?: Tone;
}) {
	return (
		<div className='kpi'>
			<span className='kpi-label'>{label}</span>
			<strong className={tone ? `tone-${tone}` : ""}>{value}</strong>
			<span className='muted'>{detail}</span>
		</div>
	);
}
/** Une seule règle couleur, calculée depuis la valeur : vert < 75 %, orange 75-85 %, rouge > 85 %. */
export function gaugeTone(value: number): Tone {
	return value > 85 ? "error" : value >= 75 ? "warning" : "success";
}
export function Gauge({
	label,
	value,
	detail,
}: {
	label: string;
	value: number;
	detail: string;
}) {
	const v = clamp(value);
	const tone = gaugeTone(v);
	return (
		<div className='gauge'>
			<div className='row-between'>
				<span>{label}</span>
				<strong className='num'>{v} %</strong>
			</div>
			<div
				className='gauge-track'
				role='meter'
				aria-label={`${label} : ${v} pour cent, seuil d'alerte 85 pour cent`}
				aria-valuenow={v}
				aria-valuemin={0}
				aria-valuemax={100}
			>
				<span
					className={`gauge-fill fill-${tone}`}
					style={{ width: `${v}%` }}
				/>
				<span
					className='gauge-threshold'
					style={{ left: "85%" }}
					aria-hidden='true'
				/>
			</div>
			<span className='muted small'>{detail} · seuil 85 %</span>
		</div>
	);
}
export function Sparkline({ data, label }: { data: number[]; label: string }) {
	const values = data.map(clamp);
	const pts = values
		.map(
			(v, i) =>
				`${(i / Math.max(1, values.length - 1)) * 260},${56 - (v / 100) * 48}`,
		)
		.join(" ");
	const y85 = 56 - 0.85 * 48;
	const min = Math.min(...values);
	const max = Math.max(...values);
	const last = values[values.length - 1];
	return (
		<svg
			className='sparkline'
			viewBox='0 0 260 60'
			role='img'
			aria-label={`${label} : minimum ${min} pour cent, maximum ${max} pour cent, dernière valeur ${last} pour cent, seuil 85 pour cent`}
			preserveAspectRatio='none'
		>
			<line x1='0' x2='260' y1={y85} y2={y85} className='spark-threshold' />
			<polyline points={pts} className='spark-line' />
		</svg>
	);
}
export function Toggle({
	label,
	checked,
	onChange,
}: {
	label: string;
	checked: boolean;
	onChange: (v: boolean) => void;
}) {
	return (
		<button
			type='button'
			role='switch'
			aria-checked={checked}
			aria-label={label}
			className={`toggle${checked ? " on" : ""}`}
			onClick={() => onChange(!checked)}
		>
			<span className='toggle-knob' aria-hidden='true' />
		</button>
	);
}
export function EmptyState({
	title,
	detail,
	onReset,
}: {
	title: string;
	detail: string;
	onReset?: () => void;
}) {
	return (
		<div className='empty'>
			<Clock3 size={22} aria-hidden='true' />
			<p>
				<strong>{title}</strong>
			</p>
			<p className='muted'>{detail}</p>
			{onReset && (
				<button type='button' className='btn' onClick={onReset}>
					Réinitialiser les filtres
				</button>
			)}
		</div>
	);
}
export function ProgressBar({
	value,
	label,
}: {
	value: number;
	label: string;
}) {
	const v = clamp(value);
	return (
		<div
			className='progress'
			role='progressbar'
			aria-label={label}
			aria-valuenow={v}
			aria-valuemin={0}
			aria-valuemax={100}
		>
			<span style={{ width: `${v}%` }} />
		</div>
	);
}
