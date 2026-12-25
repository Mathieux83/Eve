/**
 * Mode iPhone (point 5.3 corrige par Mathieux) : le vrai Eve Dashboard
 * servi par Eve Core sur GET /iphone, responsive, lecture seule.
 * Le token arrive en fragment QR (#... ou #token=...), jamais envoye au
 * serveur : lu une fois, efface de URL (replaceState), garde en
 * localStorage sur iPhone seul. WSS meme origine (port 2027), client
 * iphone, scopes Sara : agents/plans/monitor/chat/run en lecture.
 * Panneau et PTY refuses en totalite cote Core : jamais demandes ici
 * (ni canal, ni fetch), refus explicite affiche sans requete.
 */
export const IPHONE_TOKEN_KEY = "eve-iphone-token";
export const IPHONE_CHANNELS: string[] = [
  "sys", "agents", "monitor", "plans", "chat", "run",
];

export function isIphonePath(pathname: string): boolean {
  return pathname === "/iphone" || pathname === "/iphone/";
}

export function tokenFromFragment(hash: string): string {
  if (!hash || hash === "#") return "";
  let fragment = hash.slice(1);
  try {
    fragment = decodeURIComponent(fragment);
  } catch {
    /* fragment brut conserve */
  }
  fragment = fragment.trim();
  if (fragment.startsWith("token=")) fragment = fragment.slice(6).trim();
  return fragment;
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