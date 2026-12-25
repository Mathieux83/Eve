/**
 * Navigation ciblée Vue d'ensemble -> section cible (bed... étape 1, étendue
 * point 3.3 aux cartes Core et à l'historique Eve Run réel) : le clic sur
 * une mini-carte mémorise l'élément exact, la section cible force sa vue,
 * déplie les ancêtres, scrolle, surligne et donne le focus.
 * État module : les sections sont démontées à la navigation.
 */
export type NavTargetKind = 'agent-node' | 'run-command' | 'core-agent' | 'run-real' | 'plan-node';

let pending: { kind: NavTargetKind; id: string } | null = null;
const listeners = new Set<() => void>();

export function requestNavTarget(kind: NavTargetKind, id: string): void {
  pending = { kind, id };
  // Section cible déjà montée (ex. recherche globale depuis Plans) :
  // elle doit réagir sans remontage ni polling.
  listeners.forEach((cb) => cb());
}

export function subscribeNavTarget(cb: () => void): () => void {
  listeners.add(cb);
  return () => listeners.delete(cb);
}

export function peekNavTarget(kind: NavTargetKind): string | null {
  return pending?.kind === kind ? pending.id : null;
}

export function consumeNavTarget(kind: NavTargetKind, id: string): void {
  if (pending?.kind === kind && pending.id === id) pending = null;
}

/** Scroll + focus sur l'élément ciblé, en respectant prefers-reduced-motion. */
export function revealNavTarget(kind: NavTargetKind, id: string): boolean {
  const el = document.querySelector<HTMLElement>(`[data-nav-target="${kind}:${id}"]`);
  if (!el) return false;
  const reduced = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  el.scrollIntoView({ behavior: reduced ? 'auto' : 'smooth', block: 'center' });
  el.focus({ preventScroll: true });
  return true;
}
