import { isIphoneMode, sameOriginWsUrl, storedIphoneToken } from "./iphone-mode.ts";
/**
 * Provisionnement de la connexion Eve Core.
 *
 * Dans l'exe Tauri, la configuration vient de la commande Rust
 * `core_config` : Rust lit le fichier `dashboard-pc.token` (même patron
 * que le token chat/PTY, lu côté Rust) et renvoie URL WSS tailnet +
 * client + jeton. Le jeton ne vit qu'en mémoire frontend : jamais
 * journalisé, jamais écrit dans le stockage local. Un profil WebView2
 * vierge se connecte donc sans aucune injection manuelle.
 *
 * Hors Tauri (dev navigateur uniquement), repli historique
 * stockage local / variables Vite, défaut WSS tailnet (le shadow Core
 * est en TLS, plus en ws clair loopback).
 */

export interface CoreConfig {
  url: string;
  clientId: string;
  token: string;
  kind: "dashboard-pc" | "iphone";
  /** Lecture seule globale (Panneau/Run/PTY) ; le chat a son propre droit. */
  readOnly: boolean;
  /** Envoi/edition/suppression douce des messages propres (scope chat:write). */
  chatWrite: boolean;
}

const BUILD_CORE_HOST = (import.meta as unknown as { env?: Record<string, string | undefined> }).env?.VITE_EVE_CORE_HOST;
export const DEFAULT_CORE_URL = BUILD_CORE_HOST && BUILD_CORE_HOST.endsWith(".ts.net")
  ? "wss://" + BUILD_CORE_HOST + ":2027/ws"
  : "ws://127.0.0.1:2027/ws";

interface RustCoreConfig {
  url: string;
  client_id: string;
  token: string;
}

export interface CoreConfigDeps {
  iphone?: { url: string; token: string };
  /** Présent dans l'exe Tauri : provisionnement Rust, source unique. */
  invoke?: (cmd: string) => Promise<RustCoreConfig>;
  stored?: (key: string) => string;
  env?: Record<string, string | undefined>;
}

export async function resolveCoreConfig(deps: CoreConfigDeps): Promise<CoreConfig> {
  if (deps.invoke) {
    // Erreur Rust propagée telle quelle : état honnête, aucun repli
    // silencieux vers un ancien jeton du stockage local.
    const config = await deps.invoke('core_config');
    return { url: config.url, clientId: config.client_id, token: config.token, kind: "dashboard-pc", readOnly: false, chatWrite: true };
  }
  if (deps.iphone) {
    return { url: deps.iphone.url, clientId: "iphone", token: deps.iphone.token, kind: "iphone", readOnly: true, chatWrite: true };
  }
  const stored = deps.stored ?? (() => '');
  const env = deps.env ?? {};
  return {
    url: stored('eve-core-url') || env.VITE_EVE_CORE_URL || DEFAULT_CORE_URL,
    clientId: stored('eve-core-client-id') || env.VITE_EVE_CORE_CLIENT_ID || 'dashboard-pc',
    token: stored('eve-core-token') || env.VITE_EVE_CORE_TOKEN || '',
    kind: "dashboard-pc",
    readOnly: false,
    chatWrite: true,
  };
}

/** Charge la configuration réelle : invoke Rust dans l'exe, repli dev sinon. */
export async function loadCoreConfig(): Promise<CoreConfig> {
  const inTauri = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
  if (inTauri) {
    const { invoke } = await import('@tauri-apps/api/core');
    return resolveCoreConfig({ invoke: (cmd) => invoke<RustCoreConfig>(cmd) });
  }
  if (isIphoneMode()) {
    return resolveCoreConfig({ iphone: { url: sameOriginWsUrl(window.location), token: storedIphoneToken() } });
  }
  const env = (import.meta as unknown as { env?: Record<string, string | undefined> }).env ?? {};
  const stored = (key: string) => {
    try {
      return window.localStorage.getItem(key) ?? '';
    } catch {
      return '';
    }
  };
  return resolveCoreConfig({ stored, env });
}
