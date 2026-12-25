import { CoreAgents } from "../CoreAgents";
import type { Props } from "./shared";

/**
 * Sous-Agents (point 1.3) : source unique Eve Core. La pyramide/Liste
 * template (agentPlans/mockAgents) est retirée ; sans affectation ou
 * sans connexion, CoreAgents affiche un état vide honnête, jamais de
 * données fictives.
 */
export function Agents({ query, setQuery }: Props) {
	return (
		<div className='stack'>
			<CoreAgents query={query} setQuery={setQuery} />
		</div>
	);
}
