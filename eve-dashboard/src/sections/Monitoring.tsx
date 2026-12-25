import { formatSimDuration, nowTime } from "./shared";
import { useEffect } from "react";
import { useRef } from "react";
import { useState } from "react";
import type { KeyboardEvent } from "react";
import { Play } from "lucide-react";
import { Square } from "lucide-react";
import { Panel } from "../components";
import { ToneBadge } from "../components";
import { PtyTerminal } from "../PtyTerminal";
import { CorePty } from "../CorePty";
import { MonitoringCore } from "../CoreOverview";
import type { Props } from "./shared";

type VmRun = {
	id: number;
	command: string;
	exitCode: number;
	duration: string;
	time: string;
	stopped?: boolean;
};
const VM_PRESETS = ["hostname", "uptime", "df -h", "free -h", "sleep 10"];
const VM_RUNNING_LINE = "Exécution simulée en cours…";
/** Résultats 100 % fictifs : aucune commande réelle n'est exécutée dans le template. */
function simulatedResult(command: string): {
	output: string;
	exitCode: number;
	delayMs: number;
} {
	const key = command.trim().replace(/\s+/g, " ").toLowerCase();
	const sleep = key.match(/^sleep (\d{1,2})$/);
	if (sleep)
		return {
			output: "(attente simulée terminée)",
			exitCode: 0,
			delayMs: Math.min(Number(sleep[1]), 15) * 1000,
		};
	switch (key) {
		case "hostname":
			return { output: "eve-vm-template", exitCode: 0, delayMs: 700 };
		case "uptime":
			return {
				output:
					" 11:58:04 up 6 days,  4:12,  1 user,  load average: 1,24, 0,98, 0,76",
				exitCode: 0,
				delayMs: 800,
			};
		case "df -h":
		case "df":
			return {
				output:
					"Sys. de fichiers  Taille  Util.  Dispo  Uti%  Monté sur\n/dev/vda1           100G    71G    29G   71%  /\ntmpfs               3,0G   1,2M   3,0G    1%  /run",
				exitCode: 0,
				delayMs: 900,
			};
		case "free -h":
		case "free":
			return {
				output:
					"               total   utilisé   libre   partagé  tamp/cache  disponible\nMem:           6,0Gi     3,5Gi   0,8Gi     0,1Gi       1,7Gi       2,5Gi\nSwap:          4,0Gi     0,5Gi   3,5Gi",
				exitCode: 0,
				delayMs: 900,
			};
		case "whoami":
			return {
				output: "eve (utilisateur fictif du template)",
				exitCode: 0,
				delayMs: 700,
			};
		default:
			return {
				output:
					"commande non reconnue dans la simulation : " +
					command.trim() +
					"\nEssayez hostname, uptime, df -h, free -h ou sleep 10.",
				exitCode: 127,
				delayMs: 700,
			};
	}
}
/** Onglet Commandes : exécution entièrement simulée, données fictives. */
function VmSimulation() {
	const [input, setInput] = useState("hostname");
	const [output, setOutput] = useState(
		"$ hostname\neve-vm-template\n$ uptime\n 10:21:04 up 6 days,  4:12,  1 user,  load average: 1,24, 0,98, 0,76",
	);
	const [history, setHistory] = useState<VmRun[]>([
		{ id: 2, command: "uptime", exitCode: 0, duration: "0,4 s", time: "10:21" },
		{
			id: 1,
			command: "hostname",
			exitCode: 0,
			duration: "0,3 s",
			time: "10:21",
		},
	]);
	const [running, setRunning] = useState<string | null>(null);
	const timer = useRef<number | null>(null);
	const startedAt = useRef(0);
	const nextId = useRef(3);
	useEffect(
		() => () => {
			if (timer.current !== null) window.clearTimeout(timer.current);
		},
		[],
	);
	const record = (command: string, exitCode: number, stopped = false) => {
		const entry: VmRun = {
			id: nextId.current++,
			command,
			exitCode,
			duration: formatSimDuration(performance.now() - startedAt.current),
			time: nowTime(),
			stopped,
		};
		setHistory((h) => [entry, ...h].slice(0, 8));
	};
	const execute = (raw: string) => {
		const command = raw.trim();
		if (!command || running) return;
		setInput(command);
		setRunning(command);
		setOutput((prev) => prev + "\n$ " + command + "\n" + VM_RUNNING_LINE);
		startedAt.current = performance.now();
		const result = simulatedResult(command);
		timer.current = window.setTimeout(() => {
			timer.current = null;
			setOutput((prev) =>
				prev.replace(
					"\n" + VM_RUNNING_LINE,
					result.output ? "\n" + result.output : "",
				),
			);
			record(command, result.exitCode);
			setRunning(null);
		}, result.delayMs);
	};
	const stop = () => {
		if (!running || timer.current === null) return;
		window.clearTimeout(timer.current);
		timer.current = null;
		setOutput((prev) =>
			prev.replace(
				"\n" + VM_RUNNING_LINE,
				"\n^C\nExécution simulée arrêtée par l’utilisateur.",
			),
		);
		record(running, 130, true);
		setRunning(null);
	};
	return (
		<>
			<p className='muted small vm-note'>
				Simulation du template : aucune commande réelle n’est exécutée, sorties
				et durées fictives. Exemples sûrs ci-dessous, ou saisie libre reconnue
				par la simulation.
			</p>
			<div
				className='vm-presets'
				role='group'
				aria-label='Exemples de commandes simulées'
			>
				{VM_PRESETS.map((p) => (
					<button
						key={p}
						type='button'
						className='chip mono vm-preset'
						disabled={running !== null}
						onClick={() => execute(p)}
					>
						{p}
						{p === "sleep 10" ? " (longue)" : ""}
					</button>
				))}
			</div>
			<form
				className='vm-form'
				onSubmit={(e) => {
					e.preventDefault();
					execute(input);
				}}
			>
				<label className='vm-label' htmlFor='vm-console-input'>
					Commande à exécuter (simulation)
				</label>
				<div className='vm-form-row'>
					<input
						id='vm-console-input'
						className='vm-input mono'
						value={input}
						onChange={(e) => setInput(e.target.value)}
						disabled={running !== null}
						autoComplete='off'
						spellCheck={false}
						placeholder='hostname'
						aria-describedby='vm-console-output'
					/>
					<button
						type='submit'
						className='btn btn-accent vm-btn'
						disabled={running !== null || !input.trim()}
					>
						<Play size={16} aria-hidden='true' />
						Exécuter
					</button>
					{running !== null && (
						<button type='button' className='btn vm-btn vm-stop' onClick={stop}>
							<Square size={15} aria-hidden='true' />
							Arrêter
						</button>
					)}
				</div>
			</form>
			<p className='muted small vm-status' aria-live='polite'>
				{running !== null
					? "Exécution simulée en cours : " + running
					: "Console simulée prête."}
			</p>
			<pre
				id='vm-console-output'
				className='vm-output'
				role='log'
				aria-live='polite'
				aria-label='Sortie de la console VM (simulation)'
				tabIndex={0}
			>
				{output}
			</pre>
			<h3>Historique des commandes simulées</h3>
			<ul className='rows'>
				{history.map((r) => (
					<li key={r.id} className='row vm-history-row'>
						<span className='row-main'>
							<span className='mono ellipsis' title={r.command}>
								{r.command}
							</span>
							<span className='muted num'>
								{r.time} · durée {r.duration}
								{r.stopped ? " · arrêtée" : ""}
							</span>
						</span>
						<ToneBadge tone={r.exitCode === 0 ? "success" : "error"}>
							code {r.exitCode}
						</ToneBadge>
					</li>
				))}
			</ul>
		</>
	);
}

type VmTab = "commandes" | "pty" | "pty-core";
const VM_TABS: { id: VmTab; label: string }[] = [
	{ id: "commandes", label: "Commandes (simulation)" },
	{ id: "pty", label: "Shell PTY relay (fallback)" },
	{ id: "pty-core", label: "Shell PTY Core (shadow)" },
];

/** Carte Monitoring VM : simulation, shell PTY relay (fallback prod) et shell PTY Eve Core shadow (étape 8), en onglets. Tous restent montés (historique et sessions préservés). */
export function VmConsole({ theme }: { theme: "dark" | "light" }) {
	const [tab, setTab] = useState<VmTab>("commandes");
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
				) : tab === "pty" ? (
					<ToneBadge tone='success'>Relay fallback</ToneBadge>
				) : (
					<ToneBadge tone='warning'>Simulation du template</ToneBadge>
				)
			}
		>
			<div
				className='vm-tabs'
				role='tablist'
				aria-label='Console VM : simulation ou shell réel'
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
				id='vm-panel-commandes'
				aria-labelledby='vm-tab-commandes'
				hidden={tab !== "commandes"}
			>
				<VmSimulation />
			</div>
			<div
				role='tabpanel'
				id='vm-panel-pty'
				aria-labelledby='vm-tab-pty'
				hidden={tab !== "pty"}
			>
				<PtyTerminal theme={theme} active={tab === "pty"} />
			</div>
			<div
				role='tabpanel'
				id='vm-panel-pty-core'
				aria-labelledby='vm-tab-pty-core'
				hidden={tab !== "pty-core"}
			>
				<CorePty theme={theme} active={tab === "pty-core"} />
			</div>
		</Panel>
	);
}
export function Monitoring({ query, setQuery, theme }: Props) {
	return (
		<div className='stack'>
			<MonitoringCore query={query} setQuery={setQuery} />
			<VmConsole theme={theme} />
		</div>
	);
}
