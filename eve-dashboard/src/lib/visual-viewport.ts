/**
 * Clavier iOS Safari (retest iPhone 26/12) : a l'ouverture du clavier, le
 * layout viewport (100dvh, window.innerHeight) ne retrecit pas ; seul le
 * visual viewport retrecit et se decale (offsetTop) pour garder l'input
 * focalise visible. Une app bornee a 100dvh + nav position:fixed depasse
 * alors de la zone visible : composer en haut d'ecran, nav au milieu,
 * vide noir dessous, messages hors zone.
 *
 * Correctif : publier en continu la geometrie du visual viewport en
 * variables CSS (--vv-height / --vv-offset-top) + data-keyboard sur <html>.
 * L'app iPhone (styles.css) se borne a --vv-height et se translate de
 * --vv-offset-top : elle occupe exactement la zone visible, clavier
 * ouvert comme ferme, composer colle au-dessus du clavier, aucun scroll
 * de page. Desktop/Tauri : jamais installe (App, iPhone seul).
 */

/** Au-dela, ce n'est plus la barre Safari (~50-90px) : c'est un clavier. */
export const KEYBOARD_MIN_HEIGHT = 120;

export interface VisualViewportMetrics {
  layoutHeight: number;
  visualHeight: number;
  visualOffsetTop: number;
  scale?: number;
}

export interface VisualViewportLayout {
  appHeight: number;
  offsetTop: number;
  keyboardOpen: boolean;
  keyboardHeight: number;
  /** Pinch-zoom (scale > 1.01) : geometrie a ne pas publier. */
  zoomed: boolean;
}

export function computeVisualViewportLayout(metrics: VisualViewportMetrics): VisualViewportLayout {
  const appHeight = Math.max(0, Math.round(metrics.visualHeight));
  const offsetTop = Math.max(0, Math.round(metrics.visualOffsetTop));
  const hidden = Math.max(0, Math.round(metrics.layoutHeight - metrics.visualHeight));
  // Pinch-zoom : le visual viewport retrecit aussi, ce n'est pas un clavier.
  const zoomed = (metrics.scale ?? 1) > 1.01;
  const keyboardOpen = !zoomed && hidden > KEYBOARD_MIN_HEIGHT;
  return { appHeight, offsetTop, keyboardOpen, keyboardHeight: keyboardOpen ? hidden : 0, zoomed };
}

export interface VisualViewportLike {
  height: number;
  offsetTop: number;
  scale?: number;
  addEventListener(type: string, cb: () => void): void;
  removeEventListener(type: string, cb: () => void): void;
}

export interface ViewportWindowLike {
  innerHeight: number;
  visualViewport?: VisualViewportLike | null;
  addEventListener(type: string, cb: () => void): void;
  removeEventListener(type: string, cb: () => void): void;
}

export interface ViewportRootLike {
  style: {
    setProperty(name: string, value: string): void;
    removeProperty(name: string): void;
  };
  dataset: { keyboard?: string };
}

/**
 * Synchronise --vv-height / --vv-offset-top / data-keyboard sur la racine
 * a chaque resize/scroll du visual viewport (ouverture/fermeture clavier,
 * recentrage Safari sur l'input, rotation). Sans visualViewport, repli
 * window.innerHeight + resize. Rend le cleanup complet.
 */
export function installVisualViewportSync(win: ViewportWindowLike, root: ViewportRootLike): () => void {
  const vv = win.visualViewport ?? null;
  const update = () => {
    const layout = computeVisualViewportLayout({
      layoutHeight: win.innerHeight,
      visualHeight: vv ? vv.height : win.innerHeight,
      visualOffsetTop: vv ? vv.offsetTop : 0,
      scale: vv?.scale,
    });
    // Pinch-zoom : ne pas publier la geometrie zoomee (borner l'app a la
    // hauteur zoomee la casserait), garder vars + data-keyboard precedents.
    // Zoom des l'installation : rien publie, repli CSS 100dvh/0px.
    if (layout.zoomed) return;
    root.style.setProperty("--vv-height", `${layout.appHeight}px`);
    root.style.setProperty("--vv-offset-top", `${layout.offsetTop}px`);
    root.dataset.keyboard = layout.keyboardOpen ? "open" : "closed";
  };
  update();
  vv?.addEventListener("resize", update);
  vv?.addEventListener("scroll", update);
  win.addEventListener("resize", update);
  win.addEventListener("orientationchange", update);
  return () => {
    vv?.removeEventListener("resize", update);
    vv?.removeEventListener("scroll", update);
    win.removeEventListener("resize", update);
    win.removeEventListener("orientationchange", update);
    root.style.removeProperty("--vv-height");
    root.style.removeProperty("--vv-offset-top");
    delete root.dataset.keyboard;
  };
}
