/**
 * Mode iPhone (point 5.3 corrige par Mathieux) : le vrai Eve Dashboard
 * servi par Eve Core sur GET /iphone, responsive : chat actionnable
 * (envoi/edition/suppression douce de ses messages, scope chat:write),
 * autres sections en lecture seule.
 * Le token arrive en fragment QR (#... ou #token=...), jamais envoye au
 * serveur : lu une fois, efface de URL (replaceState), garde en
 * localStorage sur iPhone seul. WSS meme origine (port 2027), client
 * iphone, scopes Sara : agents/plans/monitor/run en lecture, chat lecture+ecriture.
 * Panneau et PTY refuses en totalite cote Core : jamais demandes ici
 * (ni canal, ni fetch), refus explicite affiche sans requete.
 */
export const IPHONE_TOKEN_KEY = "eve-iphone-token";
export const IPHONE_UNAUTHORIZED_EVENT = "eve-iphone-unauthorized";
export const IPHONE_CHANNELS: string[] = [
  "sys", "agents", "monitor", "plans", "chat", "run",
];

export function isIphonePath(pathname: string): boolean {
  return pathname === "/iphone" || pathname === "/iphone/";
}

/**
 * Normalise un token iPhone quelle que soit sa forme d'arrivee : fragment
 * QR brut (#<token>), #token=<token> eventuellement suivi de parametres,
 * URL QR complete collee dans le formulaire, espaces/retours de ligne du
 * copier-coller. Sans cela, une URL collee ou un parametre apres le token
 * partait tel quel dans le hello WSS et Eve Core repondait unauthorized.
 */
export function normalizeIphoneTokenInput(input: string): string {
  let value = input.trim();
  const hashIndex = value.lastIndexOf("#");
  if (hashIndex >= 0) value = value.slice(hashIndex + 1);
  try {
    value = decodeURIComponent(value);
  } catch {
    /* valeur brute conservee */
  }
  value = value.split("&")[0].trim();
  if (value.startsWith("token=")) value = value.slice(6);
  return value.replace(/\s+/g, "");
}

export function tokenFromFragment(hash: string): string {
  if (!hash || hash === "#") return "";
  return normalizeIphoneTokenInput(hash);
}

export type IphoneFragmentDecision =
  | { action: "ignore"; token: "" }
  | { action: "erase" | "store-reload"; token: string };

/**
 * Decision pure a l'arrivee d'un fragment QR. Cas reel 25/12 18:23 :
 * onglet /iphone deja ouvert avec l'ancien token, scan du nouveau QR =
 * navigation fragment seul, Safari ne recharge pas la page, la capture
 * initiale ne rejoue pas et l'ancien token reconnecte en unauthorized.
 * Nouveau token different du stocke : stocker + recharger (config et
 * singleton repartent du nouveau token). Meme token : effacer seul.
 */
export function decideIphoneFragment(hash: string, stored: string): IphoneFragmentDecision {
  const token = tokenFromFragment(hash);
  if (!token) return { action: "ignore", token: "" };
  if (token === stored) return { action: "erase", token };
  return { action: "store-reload", token };
}

export function sameOriginWsUrl(loc: { protocol: string; host: string }): string {
  const scheme = loc.protocol === "https:" ? "wss:" : "ws:";
  return scheme + "//" + loc.host + "/ws";
}

export function isIphoneMode(): boolean {
  return typeof window !== "undefined" && isIphonePath(window.location.pathname);
}

export function storedIphoneToken(): string {
  try {
    return window.localStorage.getItem(IPHONE_TOKEN_KEY) ?? "";
  } catch {
    return "";
  }
}

export function storeIphoneToken(token: string): void {
  try {
    window.localStorage.setItem(IPHONE_TOKEN_KEY, token);
  } catch {
    /* stockage refuse : session seule, appairage a refaire */
  }
}

export function forgetIphoneToken(): void {
  try {
    window.localStorage.removeItem(IPHONE_TOKEN_KEY);
  } catch {
    /* deja absent */
  }
}

/** Capture le fragment QR avant tout rendu, efface URL, stocke le token. */
export function captureIphoneFragment(): void {
  if (!isIphoneMode()) return;
  const token = tokenFromFragment(window.location.hash);
  if (window.location.hash) {
    window.history.replaceState(null, "", window.location.pathname);
  }
  if (token) storeIphoneToken(token);
}

/**
 * Surveille les scans QR onglet deja ouvert (hashchange sans reload) :
 * nouveau token = efface de l'URL, stocke, page rechargee pour repartir
 * proprement ; jamais l'ancien token en boucle unauthorized.
 */
export function watchIphoneFragment(): void {
  if (!isIphoneMode()) return;
  window.addEventListener("hashchange", () => {
    const decision = decideIphoneFragment(window.location.hash, storedIphoneToken());
    if (decision.action === "ignore") return;
    window.history.replaceState(null, "", window.location.pathname);
    if (decision.action === "store-reload") {
      storeIphoneToken(decision.token);
      window.location.reload();
    }
  });
}