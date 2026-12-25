/**
 * Partagé entre les deux terminaux (Core et relay) sans tirer xterm en
 * runtime : seul le type ITheme est importé, effacé à la compilation.
 * Chaque terminal reste un chunk dynamique chargé à son ouverture.
 */
import type { ITheme } from "@xterm/xterm";

export type PtyTheme = 'dark' | 'light';

/** Palettes alignées sur les tokens --term-bg/--term-text de styles.css (Look inchangé). */
export const ptyTermThemes: Record<PtyTheme, ITheme> = {
  dark: {
    background: '#0A0D11', foreground: '#D6E4F0', cursor: '#6EA8FE', cursorAccent: '#0A0D11',
    selectionBackground: '#2A3A4D',
    black: '#1C232D', red: '#F08A8A', green: '#4CC38A', yellow: '#E5B567',
    blue: '#6EA8FE', magenta: '#C792EA', cyan: '#7DC4E4', white: '#E6E9EF',
    brightBlack: '#66788C', brightRed: '#FFB3B3', brightGreen: '#7EE2B8', brightYellow: '#F5D08A',
    brightBlue: '#9CC2FF', brightMagenta: '#DDB8FF', brightCyan: '#A5DDF5', brightWhite: '#FFFFFF',
  },
  light: {
    background: '#EEF1F5', foreground: '#17202B', cursor: '#2159D6', cursorAccent: '#EEF1F5',
    selectionBackground: '#C9D8F2',
    black: '#17202B', red: '#C0392B', green: '#157347', yellow: '#8A5806',
    blue: '#2159D6', magenta: '#7B2D8E', cyan: '#1D6FA5', white: '#5A6675',
    brightBlack: '#5A6675', brightRed: '#D64541', brightGreen: '#1E9E63', brightYellow: '#B7791F',
    brightBlue: '#2E6BE6', brightMagenta: '#9B4DCA', brightCyan: '#2A86C4', brightWhite: '#17202B',
  },
};

export const ptyTouchKeys: { label: string; aria: string; seq: string }[] = [
  { label: 'Ctrl+C', aria: 'Envoyer Ctrl+C (interrompre)', seq: '\x03' },
  { label: 'Ctrl+L', aria: 'Envoyer Ctrl+L (effacer l’écran)', seq: '\x0c' },
  { label: 'Tab', aria: 'Envoyer Tab (complétion)', seq: '\t' },
  { label: '↑', aria: 'Flèche haut (historique précédent)', seq: '\x1b[A' },
  { label: '↓', aria: 'Flèche bas (historique suivant)', seq: '\x1b[B' },
  { label: '←', aria: 'Flèche gauche', seq: '\x1b[D' },
  { label: '→', aria: 'Flèche droite', seq: '\x1b[C' },
];
