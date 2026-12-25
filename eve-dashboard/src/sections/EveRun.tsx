import { CoreRun } from "../CoreRun";
import type { Props } from "./shared";

/**
 * Section Eve Run allégée (point 2.2) : CoreRun seul, source unique
 * Eve Core. Le lanceur executor v5 (EveRunReal) et les vues Pyramide /
 * Liste template (runPlans) sont supprimés ; l'executor v5 prod reste
 * intact et jamais fermé, il n'est simplement plus lancé depuis ici.
 */
export function EveRun({ query, toast, readOnly }: Props) {
	return (
		<div className='stack'>
			<CoreRun query={query} toast={toast} readOnly={readOnly} />
		</div>
	);
}
