//! Page iPhone minimale (point 5.3) : `GET /iphone`, appairage par token
//! colle ou fragment QR `#<token>`. Le fragment n'est jamais envoye au
//! serveur par le navigateur ; la page le lit, l'efface de l'URL
//! (replaceState) et le garde en localStorage. Le token ne transite que
//! dans le hello WSS (`sys.hello`, canal chat lecture seule, scopes
//! iphone existants) : jamais en query, jamais journalise cote page.
//! La page ne contient aucun secret : elle est servie avant auth, apres
//! l'allowlist de pairs et le controle d'origine (transport).

pub const IPHONE_PAGE_HTML: &str = r#"<!DOCTYPE html>
<html lang="fr">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
<meta name="referrer" content="no-referrer">
<title>Eve — iPhone</title>
<style>
  :root { color-scheme: dark; }
  * { box-sizing: border-box; }
  body { margin: 0; font-family: -apple-system, system-ui, sans-serif;
         background: #101014; color: #f2f2f5; }
  header { position: sticky; top: 0; padding: 14px 16px 10px;
           background: #101014; border-bottom: 1px solid #2a2a33; }
  h1 { font-size: 20px; margin: 0 0 4px; }
  #statut { font-size: 14px; color: #a7a7b3; overflow-wrap: anywhere; }
  main { padding: 12px 16px 32px; max-width: 720px; margin: 0 auto; }
  form { display: flex; flex-direction: column; gap: 10px; margin: 16px 0; }
  label { font-size: 15px; }
  input { font-size: 17px; padding: 12px; border-radius: 10px;
          border: 1px solid #3a3a46; background: #1a1a21; color: inherit; }
  button { font-size: 17px; padding: 12px; border-radius: 10px; border: 0;
           background: #4f7cff; color: #fff; }
  button.secondaire { background: #26262f; color: #f2f2f5; }
  .aide { font-size: 14px; color: #a7a7b3; line-height: 1.45; }
  #messages { list-style: none; margin: 0; padding: 0;
              display: flex; flex-direction: column; gap: 10px; }
  #messages li { background: #1a1a21; border-radius: 12px; padding: 10px 12px; }
  .meta { font-size: 13px; color: #a7a7b3; margin-bottom: 4px;
          overflow-wrap: anywhere; }
  .texte { font-size: 16px; line-height: 1.45; white-space: pre-wrap;
           overflow-wrap: anywhere; }
  [hidden] { display: none !important; }
</style>
</head>
<body>
<header>
  <h1>Eve — chat (lecture seule)</h1>
  <div id="statut" role="status">Non appairé.</div>
</header>
<main>
  <form id="appairage">
    <label for="token">Token iPhone</label>
    <input id="token" type="password" autocomplete="off" autocapitalize="none"
           autocorrect="off" spellcheck="false" placeholder="Coller le token">
    <button type="submit">Appairer et connecter</button>
    <p class="aide">Ou ouvrir le lien QR : le token arrive apres le
      <strong>#</strong>, il n'est jamais envoyé au serveur, il est effacé
      de l'adresse et gardé uniquement sur cet iPhone (localStorage).
      Lecture seule : l'envoi se fait depuis le Dashboard ou le terminal.</p>
  </form>
  <ul id="messages" aria-live="polite"></ul>
  <form id="actions" hidden>
    <button type="button" id="reconnecter" class="secondaire">Reconnecter</button>
    <button type="button" id="oublier" class="secondaire">Oublier le token sur cet iPhone</button>
  </form>
</main>
<script>
"use strict";
var CLE = "eve-iphone-token";
var statut = document.getElementById("statut");
var liste = document.getElementById("messages");
var formAppairage = document.getElementById("appairage");
var formActions = document.getElementById("actions");
var champ = document.getElementById("token");
var ws = null;
var delaiReconnexion = 2000;
var oublie = false;

function dire(texte) { statut.textContent = texte; }

function tokenStocke() {
  try { return localStorage.getItem(CLE) || ""; } catch (e) { return ""; }
}
function stocker(token) {
  try { localStorage.setItem(CLE, token); } catch (e) { /* stockage refusé : session seule */ }
}

// Fragment QR : lu une fois, efface de l'URL avant tout le reste,
// jamais envoye au serveur (le navigateur ne transmet pas le fragment).
if (location.hash.length > 1) {
  var fragment = decodeURIComponent(location.hash.slice(1)).trim();
  history.replaceState(null, "", location.pathname);
  if (fragment.indexOf("token=") === 0) { fragment = fragment.slice(6).trim(); }
  if (fragment) { stocker(fragment); }
  fragment = "";
}

function rendreMessage(m) {
  var li = document.createElement("li");
  li.id = "msg-" + m.id;
  var meta = document.createElement("div");
  meta.className = "meta";
  var quand = m.created_at ? new Date(m.created_at).toLocaleString("fr-FR") : "";
  meta.textContent = (m.author || "?") + (quand ? " · " + quand : "");
  var texte = document.createElement("div");
  texte.className = "texte";
  texte.textContent = m.deleted ? "(message supprimé)" : (m.text || "");
  li.appendChild(meta);
  li.appendChild(texte);
  return li;
}

function afficher(messages) {
  liste.textContent = "";
  (messages || []).forEach(function (m) { liste.appendChild(rendreMessage(m)); });
  window.scrollTo(0, document.body.scrollHeight);
}

function ajouter(m) {
  if (!m || !m.id) { return; }
  var existant = document.getElementById("msg-" + m.id);
  var li = rendreMessage(m);
  if (existant) { existant.replaceWith(li); } else { liste.appendChild(li); }
  window.scrollTo(0, document.body.scrollHeight);
}

function connecter() {
  var token = tokenStocke();
  if (!token) { dire("Non appairé : colle le token iPhone."); return; }
  oublie = false;
  formAppairage.hidden = true;
  formActions.hidden = false;
  var scheme = location.protocol === "https:" ? "wss:" : "ws:";
  dire("Connexion à Eve Core…");
  ws = new WebSocket(scheme + "//" + location.host + "/ws");
  ws.onopen = function () {
    ws.send(JSON.stringify({
      v: 1, kind: "control", type: "sys.hello",
      id: "iphone-" + Date.now(), ts: new Date().toISOString(),
      channel: "sys", actor: { client_id: "iphone" },
      payload: {
        client_id: "iphone", token: token,
        protocol_versions: [1], channels: ["sys", "chat"]
      }
    }));
  };
  ws.onmessage = function (ev) {
    var env;
    try { env = JSON.parse(ev.data); } catch (e) { return; }
    var p = env.payload || {};
    if (env.type === "sys.welcome") {
      delaiReconnexion = 2000;
      dire("Connecté en lecture seule (canaux : " +
           (p.channels || []).join(", ") + ").");
    } else if (env.type === "chat.snapshot") {
      afficher(p.messages);
    } else if (env.type === "chat.message_posted" ||
               env.type === "chat.message_edited" ||
               env.type === "chat.message_deleted") {
      ajouter(p.message);
    } else if (env.type === "sys.error") {
      dire("Refusé par Eve Core : " + (p.code || "erreur") +
           (p.message ? " — " + p.message : ""));
    }
  };
  ws.onclose = function () {
    ws = null;
    if (oublie) { return; }
    dire("Déconnecté. Reconnexion dans " +
         Math.round(delaiReconnexion / 1000) + " s…");
    setTimeout(function () { if (!oublie && tokenStocke()) { connecter(); } },
               delaiReconnexion);
    delaiReconnexion = Math.min(delaiReconnexion * 2, 30000);
  };
  ws.onerror = function () { if (ws) { ws.close(); } };
}

formAppairage.addEventListener("submit", function (ev) {
  ev.preventDefault();
  var token = champ.value.trim();
  champ.value = "";
  if (!token) { dire("Token vide : colle le token iPhone."); return; }
  stocker(token);
  token = "";
  connecter();
});
document.getElementById("reconnecter").addEventListener("click", function () {
  if (ws) { ws.close(); }
  delaiReconnexion = 2000;
  connecter();
});
document.getElementById("oublier").addEventListener("click", function () {
  oublie = true;
  try { localStorage.removeItem(CLE); } catch (e) { /* déjà absent */ }
  if (ws) { ws.close(); }
  liste.textContent = "";
  formActions.hidden = true;
  formAppairage.hidden = false;
  dire("Token oublié sur cet iPhone.");
});

if (tokenStocke()) { connecter(); }
</script>
</body>
</html>
"#;
