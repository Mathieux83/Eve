import { skills } from "../data";
import { tools } from "../data";
import { EmptyState } from "../components";
import { Panel } from "../components";
import { Toggle } from "../components";
import { ToneBadge } from "../components";
import type { Tone } from "../components";
import { CorePanel } from "../CorePanel";
import { isTauri } from "../lib/eve-client";
import type { Props } from "./shared";
import { match } from "./shared";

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
}: Props) {
	const entries: [string, string][] = [
		[
			"Chat ouvert au démarrage",
			chatPref
				? "Oui (préférence enregistrée)"
				: "Non (préférence enregistrée)",
		],
		["Densité", dense ? "Compacte" : "Selon variante"],
		["Alertes de blocage", alerts ? "Activées" : "Désactivées"],
	];
	const shownEntries = entries.filter(([k, v]) => match(query, k, v));
	const shownSkills = skills.filter((s) =>
		match(query, s.name, s.detail, s.status),
	);
	const shownTools = tools.filter((t) => match(query, t.name, t.version));
	const nothing =
		!shownEntries.length &&
		!shownSkills.length &&
		!shownTools.length;
	const skillTone = (status: string): Tone =>
		status === "Actif" ? "success" : "neutral";
	return (
		<div className='stack'>
			<p className='alert alert-info'>
				{isTauri()
					? "Panneau Eve branché Eve Core shadow (étape 6) : les 7 fichiers de configuration ci-dessous sont réels (agent VM, diff + confirmation avant écriture, write-queue v5 fallback conservée). Réglages, skills et outils restent des valeurs du template, étiquetées fictives."
					: "Template navigateur : le panneau Core shadow ci-dessous tente la connexion réelle ; réglages, skills et outils sont fictifs."}
			</p>
			<CorePanel query={query} toast={toast} />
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
				<Panel title='Réglages interface (template)'>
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
						<p className='muted'>
							Aucune entrée ne correspond.
						</p>
					)}
				</Panel>
				<div className='stack'>
					<Panel title='Réglages (template)'>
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
					<Panel title='Skills installés (template fictif)'>
						{shownSkills.length ? (
							<ul className='rows'>
								{shownSkills.map((s) => (
									<li key={s.name} className='row'>
										<span className='row-main'>
											<span className='mono ellipsis' title={s.name}>
												{s.name}
											</span>
											<span className='muted'>{s.detail}</span>
										</span>
										<ToneBadge tone={skillTone(s.status)}>{s.status}</ToneBadge>
									</li>
								))}
							</ul>
						) : (
							<p className='muted'>Aucun skill ne correspond.</p>
						)}
					</Panel>
					<Panel title='Outils (template fictif)'>
						{shownTools.length ? (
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
		</div>
	);
}
