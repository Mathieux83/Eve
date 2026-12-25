import { useEffect, useMemo, useState } from "react";
import { EmptyState } from "../components";
import { Panel } from "../components";
import { Toggle } from "../components";
import { ToneBadge } from "../components";
import { CorePanel } from "../CorePanel";
import { useCoreMonitor } from "../CoreOverview";
import { isTauri } from "../lib/eve-client";
import {
	getCoreRegistryCards,
	registrySkills,
	subscribeCoreRegistry,
	type CoreAgentCard,
} from "../lib/eve-core-agents";
import type { Props } from "./shared";
import { match } from "./shared";

/**
 * Panneau Eve (point 3.2) : grille 2 colonnes équilibrée
 * Réglages interface | Réglages, puis Skills | Outils.
 * Skills = union réelle du registre Core ; Outils = versions mesurées
 * publiées par l'agent VM dans le snapshot monitor. Aucune valeur
 * template, aucun doublon : la colonne lecture montre l'état réel,
 * la colonne Réglages le modifie.
 */
export function PanelSection({
	query,
	setQuery,
	toast,
	alerts,
	setAlerts,
	dense,
	setDense,
	chatPref,
	setChatPref,
	theme,
	readOnly,
}: Props) {
	const [cards, setCards] = useState<CoreAgentCard[]>(() => getCoreRegistryCards());
	useEffect(() => subscribeCoreRegistry(setCards), []);
	const { state: monitor } = useCoreMonitor();
	const vm = monitor.vm;
	const tools = vm?.tools ?? [];

	const skills = useMemo(() => registrySkills(cards), [cards]);
	const entries: [string, string][] = [
		["Thème", theme === "dark" ? "Sombre" : "Clair"],
		["Densité", dense ? "Compacte" : "Normale (Mix)"],
		[
			"Chat ouvert au démarrage",
			chatPref ? "Oui (préférence enregistrée)" : "Non (préférence enregistrée)",
		],
		["Alertes de blocage", alerts ? "Activées" : "Désactivées"],
	];
	const shownEntries = entries.filter(([k, v]) => match(query, k, v));
	const shownSkills = skills.filter((s) => match(query, s.name, s.modes.join(" ")));
	const shownTools = tools.filter((t) => match(query, t.name, t.version));
	const nothing =
		!shownEntries.length && !shownSkills.length && !shownTools.length;
	return (
		<div className='stack'>
			<p className='alert alert-info'>
				{isTauri()
					? "Panneau Eve branché Eve Core shadow : les 7 fichiers de configuration ci-dessous sont réels (agent VM, diff + confirmation avant écriture, write-queue v5 fallback conservée). Skills = registre Core, outils = versions mesurées par l'agent VM."
					: "Template navigateur : le panneau Core shadow ci-dessous tente la connexion réelle ; skills et outils viennent de Core quand il répond, rien n'est inventé sinon."}
			</p>
			{readOnly ? (
				<p className='alert' role='alert'>
					Panneau Eve refuse sur iPhone (scopes lecture Dashboard uniquement) :
					aucun canal panel demande, aucune requete envoyee, aucune donnee affichee.
					Les reglages ci-dessous restent locaux a cet appareil.
				</p>
			) : (
				<CorePanel query={query} toast={toast} readOnly={readOnly} />
			)}
			{nothing && (
				<Panel title='Panneau Eve'>
					<EmptyState
						title='Aucun élément ne correspond'
						detail='Essayez un autre terme de recherche.'
						onReset={() => setQuery("")}
					/>
				</Panel>
			)}
			<div className='grid-2'>
				<Panel title='Réglages interface'>
					{shownEntries.length ? (
						<dl className='kv'>
							{shownEntries.map(([k, v]) => (
								<div key={k}>
									<dt>{k}</dt>
									<dd>{v}</dd>
								</div>
							))}
						</dl>
					) : (
						<p className='muted'>Aucune entrée ne correspond.</p>
					)}
				</Panel>
				<Panel title='Réglages'>
					<ul className='rows'>
						<li className='row'>
							<span className='row-main'>
								<strong>Chat ouvert au démarrage</strong>
								<span className='muted'>
									Préférence enregistrée, effet au prochain chargement
								</span>
							</span>
							<Toggle
								label='Chat ouvert au démarrage'
								checked={chatPref}
								onChange={(v) => {
									setChatPref(v);
									toast(
										`Chat au démarrage : ${v ? "ouvert" : "fermé"} au prochain chargement.`,
									);
								}}
							/>
						</li>
						<li className='row'>
							<span className='row-main'>
								<strong>Alertes de blocage</strong>
								<span className='muted'>
									Bandeau vue d’ensemble et pastille du haut
								</span>
							</span>
							<Toggle
								label='Alertes de blocage'
								checked={alerts}
								onChange={(v) => {
									setAlerts(v);
									toast(
										`Alertes de blocage : ${v ? "activées" : "désactivées"}.`,
									);
								}}
							/>
						</li>
						<li className='row'>
							<span className='row-main'>
								<strong>Densité compacte</strong>
								<span className='muted'>
									Paddings et hauteurs réduits immédiatement
								</span>
							</span>
							<Toggle
								label='Densité compacte'
								checked={dense}
								onChange={(v) => {
									setDense(v);
									toast(
										`Densité compacte : ${v ? "activée" : "désactivée"}.`,
									);
								}}
							/>
						</li>
					</ul>
				</Panel>
			</div>
			<div className='grid-2'>
				<Panel title={`Skills du registre Core (${skills.length})`}>
					{skills.length === 0 ? (
						<p className='muted'>
							Registre Core pas encore reçu : aucun skill inventé.
						</p>
					) : shownSkills.length ? (
						<ul className='rows'>
							{shownSkills.map((s) => (
								<li key={s.name} className='row'>
									<span className='row-main'>
										<span className='mono ellipsis' title={s.name}>
											{s.name}
										</span>
										<span className='muted'>
											{s.modes.join(" · ")} · {s.agents} identité
											{s.agents > 1 ? "s" : ""}
										</span>
									</span>
									<ToneBadge tone='success'>registre</ToneBadge>
								</li>
							))}
						</ul>
					) : (
						<p className='muted'>Aucun skill ne correspond.</p>
					)}
				</Panel>
				<Panel title='Outils VM (versions mesurées)'>
					{tools.length === 0 ? (
						<p className='muted'>
							{vm
								? "Agent VM connecté mais versions d'outils pas encore publiées (agent à jour requis) : aucune version inventée."
								: "Snapshot VM pas encore reçu : aucune version inventée."}
						</p>
					) : shownTools.length ? (
						<ul className='rows'>
							{shownTools.map((t) => (
								<li key={t.name} className='row'>
									<span>{t.name}</span>
									<span className='mono muted'>{t.version}</span>
								</li>
							))}
						</ul>
					) : (
						<p className='muted'>Aucun outil ne correspond.</p>
					)}
				</Panel>
			</div>
		</div>
	);
}
