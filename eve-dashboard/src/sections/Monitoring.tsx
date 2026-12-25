import { useRef } from "react";
import { useState } from "react";
import type { KeyboardEvent } from "react";
import { Panel } from "../components";
import { ToneBadge } from "../components";
import { PtyTerminal } from "../PtyTerminal";
import { CorePty } from "../CorePty";
import { MonitoringCore } from "../CoreOverview";
import type { Props } from "./shared";

type VmTab = "pty-core" | "pty";
const VM_TABS: { id: VmTab; label: string }[] = [
	{ id: "pty-core", label: "Shell PTY Core" },
	{ id: "pty", label: "Shell PTY relay (fallback)" },
];

/**
 * Carte Monitoring VM (point 3.1) : shell PTY Eve Core en premier et par
 * défaut, shell PTY relay en fallback second. La console simulée du
 * template est supprimée : aucun résultat fictif. Les deux shells
 * restent montés (sessions préservées).
 */
export function VmConsole({ theme }: { theme: "dark" | "light" }) {
	const [tab, setTab] = useState<VmTab>("pty-core");
	const tabRefs = useRef<(HTMLButtonElement | null)[]>([]);
	const selectTab = (index: number, focus = false) => {
		const next = VM_TABS[(index + VM_TABS.length) % VM_TABS.length];
		setTab(next.id);
		if (focus) tabRefs.current[VM_TABS.indexOf(next)]?.focus();
	};
	const onTabKey = (e: KeyboardEvent, index: number) => {
		if (e.key === "ArrowRight") {
			e.preventDefault();
			selectTab(index + 1, true);
		} else if (e.key === "ArrowLeft") {
			e.preventDefault();
			selectTab(index - 1, true);
		} else if (e.key === "Home") {
			e.preventDefault();
			selectTab(0, true);
		} else if (e.key === "End") {
			e.preventDefault();
			selectTab(VM_TABS.length - 1, true);
		}
	};
	return (
		<Panel
			title='Console VM'
			action={
				tab === "pty-core" ? (
					<ToneBadge tone='info'>Core shadow</ToneBadge>
				) : (
					<ToneBadge tone='success'>Relay fallback</ToneBadge>
				)
			}
		>
			<div
				className='vm-tabs'
				role='tablist'
				aria-label='Console VM : shell PTY Core ou relay fallback'
			>
				{VM_TABS.map((t, i) => (
					<button
						key={t.id}
						type='button'
						role='tab'
						id={"vm-tab-" + t.id}
						ref={(el) => {
							tabRefs.current[i] = el;
						}}
						className={"chip vm-tab" + (tab === t.id ? " active" : "")}
						aria-selected={tab === t.id}
						aria-controls={"vm-panel-" + t.id}
						tabIndex={tab === t.id ? 0 : -1}
						onClick={() => selectTab(i)}
						onKeyDown={(e) => onTabKey(e, i)}
					>
						{t.label}
					</button>
				))}
			</div>
			<div
				role='tabpanel'
				id='vm-panel-pty-core'
				aria-labelledby='vm-tab-pty-core'
				hidden={tab !== "pty-core"}
			>
				<CorePty theme={theme} active={tab === "pty-core"} />
			</div>
			<div
				role='tabpanel'
				id='vm-panel-pty'
				aria-labelledby='vm-tab-pty'
				hidden={tab !== "pty"}
			>
				<PtyTerminal theme={theme} active={tab === "pty"} />
			</div>
		</Panel>
	);
}
export function Monitoring({ query, setQuery, theme, readOnly }: Props) {
	return (
		<div className='stack'>
			<MonitoringCore query={query} setQuery={setQuery} />
			{readOnly ? null : <VmConsole theme={theme} />}
		</div>
	);
}
