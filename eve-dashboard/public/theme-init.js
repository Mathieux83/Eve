// Anti-flash du template Mix, externalisé pour la CSP stricte Tauri
// (script-src 'self', aucun inline) : pose data-theme avant le rendu.
// Choix stocké d'abord, sinon défaut de la variante du chemin (Mix = prefers-color-scheme).
try {
  var t = localStorage.getItem('eve-theme');
  if (t !== 'dark' && t !== 'light') {
    var p = location.pathname;
    t = p === '/continuite' ? 'dark' : p === '/saas-moderne' ? 'light'
      : (matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark');
  }
  document.documentElement.dataset.theme = t;
} catch (e) {
  document.documentElement.dataset.theme = matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark';
}
