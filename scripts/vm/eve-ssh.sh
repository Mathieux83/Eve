#!/usr/bin/env bash
# eve-ssh.sh "commande PowerShell" — SSH direct vers le PC Windows cible,
# enregistré automatiquement dans Eve Console.
#
# Remplace l'appel ssh direct : la session est enregistrée dans
# status-source.json AVANT lancement (kind=ssh, statut running), puis mise
# à jour à la fin (done/failed, exit_code, duration_s). Le bridge pousse le
# snapshot toutes les ~5 s ; la Console affiche la session dans la section
# de son Sous-Agent parent, ou dans « Sessions SSH » sans parent.
# Si l'enregistrement initial échoue, la session n'est PAS lancée.
#
# Usage :
#   eve-ssh.sh "hostname"
#   EVE_WORKER_NAME="Worker X" eve-ssh.sh "cargo test"
#   EVE_SSH_WORKTREE=projet-w1 EVE_SSH_BRANCH=test-w1 eve-ssh.sh "git status"
#
# Variables :
#   EVE_WORKER_NAME   nom du Sous-Agent parent (optionnel)
#   EVE_SSH_WORKTREE  worktree affiché (défaut : extrait du `cd` de la commande)
#   EVE_SSH_BRANCH    branche affichée (optionnel)
#   EVE_SSH_MACHINE   machine cible affichée (défaut : hôte de la cible,
#                     ou « pc-cible » si l'hôte est une adresse IP)
#   EVE_SSH_TARGET    cible SSH utilisateur@hôte (obligatoire, ou via
#                     EVE_ENV_FILE ci-dessous ; aucun défaut personnel)
#   EVE_STATE_DIR     dossier d'état (défaut : $HOME/.local/state/eve)
#   EVE_STATUS_SOURCE chemin de status-source.json
#                     (défaut : $EVE_STATE_DIR/status-source.json)
#   EVE_SSH_KEY       clé privée SSH (défaut : $HOME/.ssh/id_ed25519)
#   EVE_CONNECT_PROXY shim ProxyCommand (défaut : connect-proxy.py voisin ;
#                     valeur vide explicite = connexion SSH directe)
#   EVE_ENV_FILE      fichier de config chargé seulement si EVE_SSH_TARGET
#                     est absent (défaut : $HOME/.config/eve/eve.env ;
#                     valeur vide = chargeur désactivé)
#
# Garanties : écritures atomiques sous flock (tmp + mv), rétention des 20
# dernières sessions SSH terminées par heure de départ (les running ne sont
# jamais purgées), résumé et commande expurgés des secrets et des identifiants de
# machine (adresses 100.x, dossiers utilisateur Windows/Linux) sous leurs
# formes plausibles (jamais de token/mot de passe/code reconnaissable ;
# les commandes ordinaires restent lisibles), code de sortie propagé
# (exit explicite :
# son code ; erreur terminante : 1 ; sinon 0 si la dernière opération
# réussit, sinon code du dernier natif exécuté en échec ou 1),
# interruption (INT/TERM) clôturée en failed 130.
# Chargeur de config : les appelants lancent souvent ce script sans
# sourcer la config et sans variable ; dans ce cas seulement, charger
# ~/.config/eve/eve.env (EVE_ENV_FILE pour surcharger le chemin,
# valeur vide = chargeur désactivé). Une configuration partielle
# explicite de l'appelant est respectée telle quelle (refus si
# incomplète, aucun remplissage silencieux) et aucune variable déjà
# posée n'est écrasée (snapshot/restauration, valeur vide explicite
# comprise).
_eve_env_file="${EVE_ENV_FILE-$HOME/.config/eve/eve.env}"
if [[ -n "$_eve_env_file" && -f "$_eve_env_file" ]] && \
   { [[ -z "${EVE_SSH_TARGET:-}" ]]; }; then
  _eve_saved="$(export -p | grep -E '^declare -x EVE_' || true)"
  set -a
  # shellcheck disable=SC1090
  . "$_eve_env_file"
  set +a
  [[ -n "$_eve_saved" ]] && eval "$_eve_saved"
  unset _eve_saved
fi
unset _eve_env_file
set -uo pipefail

if [[ $# -ne 1 ]]; then
  echo "usage: eve-ssh.sh \"commande PowerShell\"" >&2
  exit 1
fi
cmd="$1"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
STATE_DIR="${EVE_STATE_DIR:-$HOME/.local/state/eve}"
STATUS_SOURCE="${EVE_STATUS_SOURCE:-$STATE_DIR/status-source.json}"
TARGET="${EVE_SSH_TARGET:-}"
if [[ -z "$TARGET" ]]; then
  echo "eve-ssh: EVE_SSH_TARGET obligatoire (cible SSH utilisateur@hôte, aucun défaut)" >&2
  exit 1
fi
SSH_KEY="${EVE_SSH_KEY:-$HOME/.ssh/id_ed25519}"
CONNECT_PROXY="${EVE_CONNECT_PROXY-$SCRIPT_DIR/connect-proxy.py}"
SSH=(ssh -i "$SSH_KEY" -o IdentitiesOnly=yes -o BatchMode=yes
     -o "UserKnownHostsFile=$HOME/.ssh/known_hosts" -o ConnectTimeout=30)
[[ -n "$CONNECT_PROXY" ]] && SSH+=(-o "ProxyCommand=\"$CONNECT_PROXY\" %h %p")
SSH+=("$TARGET")

id="ssh-$(date +%s)-$$-$RANDOM"
started_epoch=$(date +%s)

# Met à jour status-source.json de façon atomique et sérialisée.
# $1 = statut (running|done|failed), $2 = exit_code, $3 = duration_s.
# Retourne non-zéro si l'écriture échoue (jamais d'écrasement silencieux :
# un JSON illisible fait échouer l'enregistrement au lieu d'être réinitialisé).
update_status() {
  local status="$1" exit_code="${2:-}" duration="${3:-}"
  mkdir -p "$(dirname "$STATUS_SOURCE")" || return 1
  (
    flock -x 9 || exit 1
    EVE_SSH_ID="$id" EVE_SSH_STATUS="$status" EVE_SSH_EXIT="$exit_code" \
    EVE_SSH_DURATION="$duration" EVE_SSH_CMD="$cmd" \
    EVE_SSH_STARTED="$started_epoch" \
    python3 - "$STATUS_SOURCE" <<'PYEOF'
import json, os, re, sys
from datetime import datetime

path = sys.argv[1]
sid = os.environ["EVE_SSH_ID"]
status = os.environ["EVE_SSH_STATUS"]
raw_cmd = os.environ["EVE_SSH_CMD"]

KW = (r"token|password|passwd|pwd|pass|passphrase|secret|api[_-]?key|apikey|"
      r"authorization|auth(?!or)|code|pin|otp|totp|mfa|2fa|cvv|cvc|credential|"
      r"credentials|private[_-]?key|access[_-]?key|key|session|sessionid|sid|"
      r"csrf|bearer|jwt|sig|signature|refresh|mdp")
# Préfixe/suffixe de clé : séparés par _ ou - (MY_TOKEN, secret_key) pour
# ne pas manger les mots ordinaires (monkey, design, ping, ssh-keygen) ;
# les mots-clés longs tolèrent en plus un préfixe collé court (mytoken).
PRE = r"(?:[\w-]*[_-])?"
SUF = r"(?:[_-][\w-]*)?"
SEG = r"(?:\"[^\"]*\"|'[^']*'|[^;|])*"  # segment, quotés d'abord (; quoté consommé)

def sanitize(text):
    # Expurge les secrets sous toutes leurs formes plausibles sans
    # déformer les commandes ordinaires : userinfo d'URL (avec ou sans
    # schéma), en-têtes Authorization et Cookie (tout le segment, paires
    # Cookie chaînées), JWT, Bearer/Basic, ConvertTo-SecureString
    # (argument comme pipeline), formes françaises, affectations
    # sensibles (MY_TOKEN=…, secret_key=…, JSON {"password":"…"} et
    # {'password': '…'}, valeurs quotées contenant ; ou |, passphrase
    # multi-mots jusqu'à fin de segment, SetEnvironmentVariable,
    # Set-Item Env:… -Value), flags exacts (-Password, -ApiKey, --user=,
    # --cookie, -u/-p seulement si la valeur ressemble à un secret ou
    # contexte sshpass/mysql, formes collées et combinées -su), paires
    # « mot-clé valeur » (« password is … » compris, valeur jamais un
    # flag ni un autre mot-clé), codes collés (pin1234), XML composé,
    # jetons en chemin d'URL, préfixes connus (AKIA, ghp_, sk_live…) et
    # jetons longs à classes mixtes (les chemins et SHA hex minuscules
    # restent lisibles). La spec exige « jamais de token/mot de
    # passe/code » ; les commandes ordinaires (ping, -Path, Get-Process,
    # code -n, git push -u) doivent rester intactes — les deux sont
    # testés.
    # Identifiants de machine : adresses du réseau privé 100.x et dossiers
    # utilisateur (Windows et Linux) expurgés ; Public/Default restent.
    text = re.sub(r"\b100\.\d{1,3}\.\d{1,3}\.\d{1,3}\b", "•••", text)
    text = re.sub(r"(?i)([A-Za-z]:\\Users\\)(?!(?:Public|Default)(?:\\|[\"'\s;|]|$))[^\\\"']+", r"\1•••", text)
    text = re.sub(r"(?i)([A-Za-z]:/Users/)(?!(?:Public|Default)(?:/|[\"'\s;|]|$))[^/\"']+", r"\1•••", text)
    text = re.sub(r"(/home/)[^/\"'\s]+", r"\1•••", text)
    text = re.sub(r"://(?!git@)[^\s/]*@", "://•••@", text)
    text = re.sub(r"(?i)(?<![\w/])(authorization)\b" + SEG, r"\1=•••", text)
    text = re.sub(r"(?i)(set-cookie|cookie)\s*[=:]\s*(\"[^\"]*\"|'[^']*'|[^;|\"']+(?:\s*;\s*(?:[\w.-]+=(?:\"[^\"]*\"|'[^']*'|[^;|\"']+)|HttpOnly|Secure|SameSite|Partitioned))*)", r"\1=•••", text)
    text = re.sub(r"eyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+", "•••", text)
    text = re.sub(r"(?i)\b(Bearer|Basic)\s+\S+", r"\1 •••", text)
    text = re.sub(r"(?i)(\"[^\"]*\"|'[^']*')\s*\|\s*(ConvertTo-SecureString)", r"••• | \2", text)
    text = re.sub(r"(?i)(ConvertTo-SecureString)\b" + SEG, r"\1 •••", text)
    text = re.sub(r"(?i)(mot\s+de\s+passe|code\s+de\s+(?:verification|vérification|confirmation|securite|sécurité)|code\s+sms)\s*(?:est\s+)?[=:]?\s*" + SEG,
                  r"\1 •••", text)
    text = re.sub(r"(?i)(SetEnvironmentVariable\(\s*['\"][^'\"]*(?:" + KW + r")[^'\"]*['\"]\s*,\s*['\"])[^'\"]*(['\"])",
                  r"\1•••\2", text)
    text = re.sub(r"(?i)(Env:" + PRE + r"(?:" + KW + r")" + SUF + r"\s+-Value\s+)(\"[^\"]*\"|'[^']*'|\S+)",
                  r"\1•••", text)
    text = re.sub(r"(?i)(<add\s+key=[\"'][^\"']*(?:" + KW + r")[^\"']*[\"']\s+value=[\"'])[^\"']*([\"'])", r"\1•••\2", text)
    text = re.sub(r"(?i)(<add\s+value=[\"'])[^\"']*([\"']\s+key=[\"'][^\"']*(?:" + KW + r")[^\"']*[\"'])", r"\1•••\2", text)
    text = re.sub(r"(?i)(?<![\w-])(" + PRE + r"(?:password|passwd|passphrase)" + SUF + r")[\"']?\s*[=:]\s*" + SEG,
                  r"\1=•••", text)
    text = re.sub(r"(?i)(?<![\w-])(" + PRE + r"(?:" + KW + r")" + SUF + r")[\"']?\s*[=:]\s*(\"[^\"]*\"|'[^']*'|[^\s;|]+)",
                  r"\1=•••", text)
    text = re.sub(r"(?i)(?<![\w-])((?:my|db|env|app|api|user|admin|sys|svc|prod|dev|test|main|oauth|jwt|aws|gcp|azure|sql|ssh|ftp|smtp|https?|git|npm|docker|k8s|ci|cd)(?:token|password|passwd|secret|credential|credentials|passphrase|pass)[\w-]*)[\"']?\s*[=:]\s*(\"[^\"]*\"|'[^']*'|[^\s;|]+)",
                  r"\1=•••", text)
    text = re.sub(r"(?i)(?<![\w-])(-(?:password|passwd|pwd|pass|token|secret|apikey|api[_-]?key|credential|credentials)|--(?:user|password|token|pass|api[_-]?key|cookie))(?=[\s=:])\s*[=:]?\s*(\"[^\"]*\"|'[^']*'|\S+)",
                  r"\1 •••", text)
    text = re.sub(r"(?i)(sshpass|psexec|mysql|mysqldump|mariadb)\b([^;|]*?)(?<![\w-])-p\s+(\"[^\"]*\"|'[^']*'|(?![-])[^\s;|]+)",
                  r"\1\2-p •••", text)
    text = re.sub(r"(?i)(?<![\w-])-u\s+(\"[^\"]*\"|'[^']*'|[^\s;|]*:[^\s;|]*)", r"-u •••", text)
    text = re.sub(r"(?i)(?<![\w-])-p\s+(?![\"'](?:(?:\[[^\]]+\]|[\d.]+):)?\d+(?:-\d+)?:\d+(?:-\d+)?(?:/(?:tcp|udp))?[\"'])(\"[^\"]*\"|'[^']*')", r"-p •••", text)
    text = re.sub(r"(?i)(?<![\w-])-p\s+(?![\"']?(?:(?:\[[^\]]+\]|[\d.]+):)?\d+(?:-\d+)?:\d+(?:-\d+)?(?:/(?:tcp|udp))?(?:\s|;|\||$|['\"]))(?!\d+(?:-\d+)?(?:,\d+(?:-\d+)?)*(?:\s|;|\||$))(?=[^\s;|]*\d)(?=[^\s;|]*(?:(?-i:[A-Z])|[^A-Za-z0-9._\s;-]))([^\s;|]+)", r"-p •••", text)
    text = re.sub(r"(?i)(?<![\w-])-p\s+(?![\"']?(?:(?:\[[^\]]+\]|[\d.]+):)?\d+(?:-\d+)?:\d+(?:-\d+)?(?:/(?:tcp|udp))?(?:\s|;|\||$|['\"]))(?!\d+(?:-\d+)?(?:,\d+(?:-\d+)?)*(?:\s|;|\||$))(?=[^\s;|]{12,})(?=[^\s;|]*\d)([^\s;|]+)", r"-p •••", text)
    text = re.sub(r"(?i)(?<![\w-])-[a-z]*b\s+(\"[^\"]*=[^\"]*\"|'[^']*=[^']*'|[^\s;|]*=[^\s;|]*)", r"-b •••", text)
    text = re.sub(r"(?i)(?<![\w-])-[a-z]*b(?=[^\s;|]*=)([^\s;|]+)", r"-b•••", text)
    text = re.sub(r"(?i)(?<![\w-])-[a-z]*u(?=\s+[^\s;|]*:)\s+([^\s;|]+)", r"-u •••", text)
    text = re.sub(r"(?i)(?<![\w-])-[a-z]*u(?=[^\s;|]*:)([^\s;|]+)", r"-u•••", text)
    text = re.sub(r"(?i)(?<![\w-])-p(?!\d+(?:-\d+)?(?:,\d+(?:-\d+)?)*(?:\s|$|;|\|))(?!(?:(?:\[[^\]]+\]|[\d.]+):)?\d+(?:-\d+)?:\d+(?:-\d+)?(?:/(?:tcp|udp))?(?:\s|;|\||$))(?=[^\s;|]*\d)([^\s;|]+)", r"-p•••", text)
    # Userinfo sans schéma, après les règles -u (qui consomment user:pass
    # entier, @ compris) ; mot de passe glouton jusqu'au dernier @ avant
    # l'hôte, comme la règle ://.
    text = re.sub(r"(?i)\b(?!(?:mailto|https?|ftp|ssh|git)\b)[\w.-]+:[^\s]+@(?=(?:\d{1,3}(?:\.\d{1,3}){3}|[\w.-]+\.[a-z]{2,}|localhost|[\w-]+)(?::\d+)?(?:[/\s\"']|$))", "•••@", text)
    text = re.sub(r"(?i)\b" + PRE + r"(password|passwd|passphrase|secret|credential|credentials)" + SUF + r"\s+(?:is\s+|est\s+)?" + SEG,
                  r"\1 •••", text)
    text = re.sub(r"(?i)\b" + PRE + r"(token|api[_-]?key|apikey|authorization|bearer|jwt|mdp)" + SUF + r"\s+(?:is\s+|est\s+)?(?!(?:code|pin|otp|totp|token|password|secret|pass)\b)(\"[^\"]*\"|'[^']*'|(?![-.])(?!\S*[/\\])[^\s;|]+)",
                  r"\1 •••", text)
    text = re.sub(r"(?i)\b" + PRE + r"(code|pin|otp|totp|mfa|2fa|cvv|cvc|session|sessionid|sid|sig|signature|key|auth(?!or)|refresh|csrf|pass|pwd|private[_-]?key|access[_-]?key)" + SUF + r"\s+(?:is\s+|est\s+)?(?!(?:code|pin|otp|totp|token|password|secret|pass)\b)(\"[^\"]*\"|'[^']*'|(?![-.])(?!\S*[/\\])(?=[^\s;|]*\d)[^\s;|]+)",
                  r"\1 •••", text)
    text = re.sub(r"(?i)\b(pin|otp|totp|code)(\d{3,})", r"\1•••", text)
    text = re.sub(r"(?i)<((?:[\w-]*[_-])?(?:" + KW + r")(?:[_-][\w-]*|(?-i:[A-Z])[\w-]*)?)>[^<]*</\1>", r"<\1>•••</\1>", text)
    text = re.sub(r"<([a-z]+(?:Token|Password|Secret|Key|Code|Pin|Credential|Auth)[\w-]*)>[^<]*</\1>", r"<\1>•••</\1>", text)
    text = re.sub(r"(?i)((?:https?://[^\s/\"']+|[\w.-]+\.[a-z]{2,}(?::\d+)?)(?:/[^/\s\"']+)*?/(?:[\w-]*[-_])?(?:reset|tokens?|verif\w*|auth(?:entication|orization)?|invit\w*|confirm|password|activ\w*|magic(?:-?links?)?|validat\w*|otps?|sessions?|codes?)(?:[-_][\w-]*)?)(/[^/\s\"']+)+", r"\1/•••", text)
    text = re.sub(r"(?i)((?:https?://[^\s/\"']+|[\w.-]+\.[a-z]{2,}(?::\d+)?)(?:/[^/\s\"']+)*?/(?:[\w-]*[-_])?(?:reset|tokens?|verif\w*|auth(?:entication|orization)?|invit\w*|confirm|password|activ\w*|magic(?:-?links?)?|validat\w*|otps?|sessions?|codes?))[-_](?=[\w-]*\d)[\w-]+", r"\1-•••", text)
    text = re.sub(r"\bA(?:KIA|SIA)[0-9A-Z]{16}\b", "•••", text)
    text = re.sub(r"(?i)\b(sk_live|sk|ghp|gho|ghs|ghu|ghr|github_pat|xox[baprs])[_-][A-Za-z0-9_-]{8,}", "•••", text)
    text = re.sub(r"(?<![A-Za-z0-9+=_-])(?=[A-Za-z0-9+=_-]*\d)(?=[A-Za-z0-9+=_-]*(?:[A-Z]|[+=]))[A-Za-z0-9+=_-]{32,}(?![A-Za-z0-9+=_-])", "•••", text)
    text = re.sub(r"(?<![A-Za-z0-9+/=_-])(?=[A-Za-z0-9+/=_-]*[+=])[A-Za-z0-9+/=_-]{32,}(?![A-Za-z0-9+/=_-])", "•••", text)
    return text

clean_cmd = sanitize(raw_cmd)
if len(clean_cmd) > 4000:
    clean_cmd = clean_cmd[:4000] + " … [tronquée]"
first_line = clean_cmd.splitlines()[0] if clean_cmd.splitlines() else ""
summary = first_line[:120]

worktree = os.environ.get("EVE_SSH_WORKTREE", "")
if not worktree:
    m = re.search(r"(?i)\b(?:cd|set-location)\s+[\"']?([^\"';\n]+)", raw_cmd)
    if m:
        worktree = m.group(1).strip().rstrip("\\/").split("\\")[-1].split("/")[-1]
branch = os.environ.get("EVE_SSH_BRANCH", "")
parent = os.environ.get("EVE_WORKER_NAME", "")
machine = os.environ.get("EVE_SSH_MACHINE", "")
if not machine:
    target = os.environ.get("EVE_SSH_TARGET", "")
    host = target.rsplit("@", 1)[-1]
    machine = "pc-cible" if re.fullmatch(r"\d{1,3}(?:\.\d{1,3}){3}", host) else host
started = datetime.fromtimestamp(int(os.environ["EVE_SSH_STARTED"])).astimezone().isoformat()

if os.path.exists(path):
    try:
        with open(path, encoding="utf-8") as f:
            data = json.load(f)
    except Exception as e:
        print(f"eve-ssh: status-source illisible, enregistrement refusé : {e}", file=sys.stderr)
        sys.exit(1)
else:
    data = {"agents": [], "tasks": []}
agents = data.setdefault("agents", [])

entry = next((a for a in agents if a.get("ssh_id") == sid), None)
if entry is None:
    entry = {"ssh_id": sid, "name": f"SSH — {summary[:48]}" if summary else "SSH"}
    agents.append(entry)
entry.update({
    "task": summary,
    "status": status,
    "started_at": started,
    "kind": "ssh",
    "command": clean_cmd,
    "machine": machine,
})
if parent:
    entry["parent"] = parent
if worktree:
    entry["worktree"] = worktree
if branch:
    entry["branch"] = branch
if status == "running":
    entry["progress"] = "Session SSH en cours"
else:
    code = int(os.environ["EVE_SSH_EXIT"])
    dur = int(os.environ["EVE_SSH_DURATION"])
    entry["exit_code"] = code
    entry["duration_s"] = dur
    entry["progress"] = (f"Terminé : exit {code}, {dur} s" if code == 0
                         else f"Échec : exit {code}, {dur} s")

# Rétention : 20 dernières sessions SSH terminées par instant de départ
# (tri sur l'instant parsé, offsets mixtes compris) ; les sessions en
# cours ne sont jamais purgées.
def started_instant(a):
    try:
        return datetime.fromisoformat(a.get("started_at") or "").timestamp()
    except Exception:
        return 0.0

finished = [a for a in agents if a.get("kind") == "ssh" and a.get("status") in ("done", "failed")]
if len(finished) > 20:
    finished.sort(key=started_instant)
    drop = {id(a) for a in finished[:-20]}
    data["agents"] = [a for a in agents if id(a) not in drop]

tmp = path + ".tmp"
with open(tmp, "w", encoding="utf-8") as f:
    json.dump(data, f, ensure_ascii=False, indent=2)
os.replace(tmp, path)
PYEOF
  ) 9>"$STATUS_SOURCE.lock"
}

# Trap installé AVANT l'enregistrement initial et gardé jusqu'à la clôture
# finale : aucune fenêtre ne laisse une session running zombie. Le drapeau
# finished empêche un signal reçu pendant la clôture finale d'écraser un
# done déjà posé (la clôture en cours se termine sous flock).
ssh_pid=""
finished=0
# shellcheck disable=SC2317,SC2329 # invoquee indirectement via trap INT/TERM ci-dessous
on_signal() {
  [[ -n "$ssh_pid" ]] && kill "$ssh_pid" 2>/dev/null
  if [[ "$finished" -eq 0 ]]; then
    update_status failed 130 $(( $(date +%s) - started_epoch )) || true
  fi
  exit 130
}
trap on_signal INT TERM

if ! update_status running; then
  echo "eve-ssh: enregistrement impossible, session non lancée" >&2
  trap - INT TERM
  exit 1
fi

# -EncodedCommand : aucun souci de quoting. Sémantique du code propagé :
# un `exit N` explicite propage N ; une erreur terminante (throw, cmdlet
# -ErrorAction Stop) donne 1 ; sinon 0 si la dernière opération réussit,
# sinon le code du dernier programme natif exécuté s'il a échoué
# ($LASTEXITCODE non nul — un cmdlet en échec après un natif en échec
# rapporte donc le code natif : les deux ont échoué), sinon 1 (échec
# cmdlet seul). Le try/catch capture les erreurs terminantes, le saut de
# ligne neutralise un commentaire terminal, $__eve_ok fige $? avant que
# le bloc ne le réinitialise. PowerShell masquerait sinon les codes natifs
# et ne donnerait aucun code pour un cmdlet en échec.
full_cmd="try { $cmd
\$__eve_ok = \$? } catch { exit 1 }; if (\$__eve_ok) { exit 0 } elseif (\$null -ne \$LASTEXITCODE -and \$LASTEXITCODE -ne 0) { exit \$LASTEXITCODE } else { exit 1 }"

if ! encoded=$(printf %s "$full_cmd" | iconv -f UTF-8 -t UTF-16LE | base64 -w0) || [[ -z "$encoded" ]]; then
  echo "eve-ssh: encodage de la commande impossible" >&2
  update_status failed 1 $(( $(date +%s) - started_epoch )) || true
  exit 1
fi

"${SSH[@]}" "powershell -EncodedCommand $encoded" &
ssh_pid=$!
wait "$ssh_pid"
code=$?
# Clôture finale : INT/TERM ignorés dès maintenant (les enfants héritent
# de l'ignorance, le python de clôture ne peut pas être tué avant son
# os.replace) ; finished reste en ceinture-bretelles.
trap '' INT TERM
finished=1
duration=$(( $(date +%s) - started_epoch ))
if [[ $code -eq 0 ]]; then
  update_status "done" "$code" "$duration" || echo "eve-ssh: clôture du statut impossible (session laissée running)" >&2
else
  update_status "failed" "$code" "$duration" || echo "eve-ssh: clôture du statut impossible (session laissée running)" >&2
fi
exit $code
