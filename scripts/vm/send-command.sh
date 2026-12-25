#!/usr/bin/env bash
# send-command.sh [--lane <worker>] [--tag <tag>]... [--git <repo>]
#                 [--heavy] [--net] [--] "commande" [cwd]
# Envoie une commande à l'exécuteur Eve Run du PC Windows cible et
# attend son résultat.
# Affiche la sortie, exit = code de sortie distant (124 = timeout).
#
# Variables obligatoires (aucun défaut personnel) :
#   EVE_SSH_TARGET  cible SSH utilisateur@hôte
#   EVE_REMOTE_DIR  dossier runtime Eve Run sur le PC cible
#                   (contient commands.jsonl et results\)
# Variables optionnelles : EVE_SSH_KEY (défaut $HOME/.ssh/id_ed25519),
# EVE_CONNECT_PROXY (défaut connect-proxy.py voisin ; vide = SSH direct),
# EVE_ENV_FILE (défaut $HOME/.config/eve/eve.env, chargé seulement si
# EVE_SSH_TARGET et EVE_REMOTE_DIR sont absents ; vide = désactivé),
# EVE_SEND_TIMEOUT / EVE_SEND_POLL (secondes, entiers positifs exigés,
# poll >= 1 ; défauts 600 / 3). EVE_SEND_TIMEOUT est le budget total
# (append, polls, lectures .txt, attentes) : chaque opération SSH
# est bornée par le temps restant avant le deadline global via la
# commande timeout (coreutils, VM Linux cible), jamais par le poll
# ou ConnectTimeout seuls. Un réseau qui pend après l'append rend
# donc 124 au deadline au lieu de bloquer indéfiniment.
# Un code de sortie distant hors 0-255
# est mappé sur 1, code réel affiché sur stderr.
#
# 15b (22 déc. 2026) : champs JSON additifs lane/tags (multi-voies).
# Sans option, payload strictement inchangé (id/ts/cmd + cwd si fourni).
# Affinité explicite seulement : EVE_WORKER_NAME n'est jamais injecté.
# Tags dans l'ordre d'apparition, dédupliqués sur la 1re occurrence
# (l'ordre attendu est préservé), max 8 après déduplication.
# EVE_SEND_PRINT_PAYLOAD=1 (exactement « 1 », sinon comportement
# nominal) : imprime le JSON et sort avant tout envoi (mode test,
# voir tests-send-command.sh).
# Validations avant envoi (alignées exécuteur Rust) : lane/tag
# <= 64 caractères Unicode (pas octets, locale indépendante), aucun
# caractère de contrôle (C0, DEL, C1 U+0080-U+009F), tag sans espace
# de bord ; tag final git:<repo> <= 64 car. au total
# (repo <= 60, sans espace de bord, non vide après trim) ; un seul
# tag git:, préfixe insensible à la casse (GIT:/Git:/gIt: comptent,
# émis tels quels, l'exécuteur est insensible à la casse) ;
# --lane non répétable ; valeur d'option commençant par « - » rejetée
# (une commande en « - »
# passe après « -- »).
#
# Robustesse (21 déc. 2026, suite aux tests 7 et 10) :
# - id unique par processus (date + PID + aléatoire) : deux lancements
#   parallèles ne peuvent pas partager un id.
# - append dans commands.jsonl réessayé (violation de partage Windows
#   possible quand deux appends arrivent en même temps).
# - polling : la réponse est normalisée (CR/espaces retirés) et seule
#   une valeur purement numérique compte comme « terminé ». PENDING,
#   vide, erreur SSH ou texte parasite = on continue d'attendre.
#   (Avant : « PENDING\r » != « PENDING » passait pour terminé, la
#   lecture du .txt échouait et le script sortait trop tôt.)
# - lecture du .txt réessayée : le .exit peut être visible une fraction
#   de seconde avant que le .txt soit lisible (flush/verrou).
# - sortie acceptée seulement après deux lectures successives
#   identiques du .txt (évite une sortie tronquée).
# - chaque ssh (append/poll/lecture) passe par timeout borné au
#   temps restant ; code ssh préservé si l'opération finit à
#   temps, 124 + message de timeout si le deadline est atteint.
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
   { [[ -z "${EVE_SSH_TARGET:-}" && -z "${EVE_REMOTE_DIR:-}" ]]; }; then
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

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REMOTE_DIR="${EVE_REMOTE_DIR:-}"
while [[ "$REMOTE_DIR" == *\\ || "$REMOTE_DIR" == */ ]]; do
  REMOTE_DIR="${REMOTE_DIR%?}"
done
TARGET="${EVE_SSH_TARGET:-}"
SSH_KEY="${EVE_SSH_KEY:-$HOME/.ssh/id_ed25519}"
CONNECT_PROXY="${EVE_CONNECT_PROXY-$SCRIPT_DIR/connect-proxy.py}"
SSH=(ssh -i "$SSH_KEY" -o IdentitiesOnly=yes -o BatchMode=yes
     -o "UserKnownHostsFile=$HOME/.ssh/known_hosts" -o ConnectTimeout=30)
[[ -n "$CONNECT_PROXY" ]] && SSH+=(-o "ProxyCommand=\"$CONNECT_PROXY\" %h %p")
SSH+=("$TARGET")

TIMEOUT="${EVE_SEND_TIMEOUT:-600}"
POLL="${EVE_SEND_POLL:-3}"
# Entiers positifs stricts (poll >= 1) : sinon le deadline déborde ou
# la boucle de polling tourne à vide. 10# neutralise les zéros initiaux
# (08/09 ne sont pas de l'octal valide en arithmétique bash).
for _spec in "EVE_SEND_TIMEOUT:$TIMEOUT" "EVE_SEND_POLL:$POLL"; do
  _name="${_spec%%:*}"; _value="${_spec#*:}"
  if [[ ! "$_value" =~ ^[0-9]{1,7}$ ]] || (( 10#$_value < 1 )); then
    echo "erreur: $_name doit être un entier positif (reçu : $_value)" >&2
    exit 1
  fi
done
TIMEOUT=$((10#$TIMEOUT))
POLL=$((10#$POLL))
# Chemin distant inséré entre apostrophes PowerShell : les doubler.
REMOTE_DIR_PS="${REMOTE_DIR//\'/\'\'}"

usage() {
  echo "usage: send-command.sh [--lane <worker>] [--tag <tag>]... [--git <repo>] [--heavy] [--net] [--] \"commande\" [cwd]" >&2
  [[ -n "${1:-}" ]] && echo "erreur: $1" >&2
  exit 1
}

# Validation lane/tag : non vide, <= 64 caractères Unicode, aucun
# contrôle (C0, DEL, C1) — comme l'exécuteur Rust. Via python3 :
# ${#...} et [[:cntrl:]] dépendent de la locale (octets en POSIX,
# C1 manquant), python3 compte les caractères, toujours pareil.
check_token() { # $1=nom $2=valeur
  [[ -n "$2" ]] || usage "$1 sans valeur"
  local rc=0
  TOKEN="$2" python3 - <<'PYEOF' || rc=$?
import os, sys
v = os.environ["TOKEN"]
try:
    v.encode("utf-8")  # rejette l'UTF-8 invalide (surrogates)
except UnicodeEncodeError:
    sys.exit(3)
if len(v) > 64:
    sys.exit(2)
if any(ord(c) < 0x20 or 0x7F <= ord(c) <= 0x9F for c in v):
    sys.exit(3)
PYEOF
  case $rc in
    0) ;;
    2) usage "$1 trop long (>64) : $2" ;;
    3) usage "$1 contient un caractère de contrôle ou UTF-8 invalide" ;;
    *) usage "$1 : validation impossible (python3 rc=$rc)" ;;
  esac
}

lane=""
tags=()
add_tag() { # dédup 1re occurrence, ordre d'apparition préservé
  check_token tag "$1" # tag final <= 64, donc repo git: <= 60
  [[ "$1" == ' '* || "$1" == *' ' ]] && usage "tag : espaces de bord interdits : $1"
  local t repo trimmed is_git=0
  trimmed="${1#"${1%%[! ]*}"}"; trimmed="${trimmed%"${trimmed##*[! ]}"}"
  if [[ "$trimmed" == [Gg][Ii][Tt]:* ]]; then # préfixe insensible casse
    is_git=1
    [[ "$1" == "$trimmed" ]] || usage "tag git: espaces de bord interdits : $1"
    repo="${1:4}"
    [[ -n "${repo// /}" ]] || usage "tag git: sans repo"
    [[ "$repo" == ' '* || "$repo" == *' ' ]] && usage "repo git: espaces de bord interdits : $repo"
  fi
  for t in "${tags[@]:-}"; do
    # Unicité git: avant dédup : même un doublon git: exact est refusé.
    (( is_git )) && [[ "$t" == [Gg][Ii][Tt]:* ]] &&
      usage "plusieurs tags git: interdits (un seul repo)"
    [[ "$t" == "$1" ]] && return 0
  done
  tags+=("$1")
}

# Valeur d'option : présente et ne commençant pas par « - ».
opt_value() { # $1=option, reste = arguments restants
  [[ $# -ge 2 ]] || usage "$1 sans valeur"
  [[ "$2" == -* ]] && usage "$1 : valeur commençant par - rejetée : $2"
  return 0
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --) shift; break ;;
    --lane)  opt_value "$@"; [[ -z "$lane" ]] || usage "--lane répété interdit"
             check_token lane "$2"; lane="$2"; shift 2 ;;
    --tag)   opt_value "$@"; add_tag "$2"; shift 2 ;;
    --git)   opt_value "$@"; add_tag "git:$2"; shift 2 ;;
    --heavy) add_tag heavy; shift ;;
    --net)   add_tag net; shift ;;
    -*)      usage "option inconnue : $1" ;;
    *)       break ;;
  esac
done
(( ${#tags[@]} <= 8 )) || usage "trop de tags (>8)"
[[ $# -ge 1 && -n "$1" ]] || usage "commande absente"
[[ $# -le 2 ]] || usage "trop d'arguments"
cmd="$1"
cwd="${2:-}"
if [[ -z "$TARGET" ]]; then
  echo "erreur: EVE_SSH_TARGET obligatoire (cible SSH utilisateur@hôte, aucun défaut)" >&2
  usage
fi
if [[ -z "$REMOTE_DIR" ]]; then
  echo "erreur: EVE_REMOTE_DIR obligatoire (dossier runtime Eve Run sur le PC cible, aucun défaut)" >&2
  usage
fi
id="$(date +%s%N)-$$-$RANDOM"

# Construit la ligne JSON (fonction testable sans envoi) et l'encode en
# base64 (aucun souci de quoting). Tags joints par \n : aucun tag ne peut
# contenir de caractère de contrôle (validé ci-dessus).
build_payload() {
  local tags_joined=""
  (( ${#tags[@]} )) && tags_joined=$(printf '%s\n' "${tags[@]}")
  CMD="$cmd" CWD="$cwd" CID="$id" LANE="$lane" TAGS="$tags_joined" python3 - <<'PYEOF'
import base64, json, os
from datetime import datetime

obj = {
    "id": os.environ["CID"],
    "ts": datetime.now().astimezone().isoformat(),
    "cmd": os.environ["CMD"],
}
if os.environ.get("CWD"):
    obj["cwd"] = os.environ["CWD"]
if os.environ.get("LANE"):
    obj["lane"] = os.environ["LANE"]
if os.environ.get("TAGS"):
    obj["tags"] = os.environ["TAGS"].split("\n")
line = json.dumps(obj, ensure_ascii=False) + "\n"
if os.environ.get("EVE_SEND_PRINT_PAYLOAD") == "1":
    print(line, end="")
else:
    print(base64.b64encode(line.encode("utf-8")).decode("ascii"))
PYEOF
}
b64=$(build_payload) || { echo "payload build failed" >&2; exit 1; }
if [[ "${EVE_SEND_PRINT_PAYLOAD:-}" == "1" ]]; then
  printf '%s\n' "$b64"
  exit 0
fi

# Deadline global : posé avant l'append, il borne appends, polls,
# lectures .txt et attentes. timeout (coreutils) tue le groupe de
# processus ssh au temps restant ; sans lui, aucune borne totale
# n'est garantie (ConnectTimeout ne couvre que l'établissement),
# donc refus explicite plutôt qu'envoi non borné.
if ! command -v timeout >/dev/null 2>&1; then
  echo "erreur: commande timeout (coreutils) introuvable, borne SSH impossible" >&2
  exit 1
fi
deadline=$(( $(date +%s) + TIMEOUT ))

timeout_exit() {
  echo "timeout: pas de résultat après ${TIMEOUT} s (l'exécuteur Eve Run tourne-t-il ?)" >&2
  exit 124
}

# ssh borné au temps restant. Retourne le code ssh si l'opération
# finit à temps (code préservé), 124 si le deadline est atteint
# avant ou pendant l'opération. Un ssh qui rend lui-même 124
# avant le deadline garde son code : seul l'appelant conclut au
# timeout, via deadline_reached.
ssh_bounded() {
  local now remaining
  now=$(date +%s)
  remaining=$((deadline - now))
  (( remaining > 0 )) || return 124
  timeout --kill-after=1 "$remaining" "${SSH[@]}" "$@"
}

deadline_reached() { (( $(date +%s) >= deadline )); }

# Attente bornée au temps restant (retry append/lecture, poll) :
# dort au plus $1 s, jamais au-delà du deadline. Retourne 124 si
# le deadline est déjà atteint.
sleep_bounded() {
  local now remaining
  now=$(date +%s)
  remaining=$((deadline - now))
  (( remaining > 0 )) || return 124
  (( $1 < remaining )) && remaining=$1
  sleep "$remaining"
}

ps_append="powershell -Command \"\$t=[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('$b64')); [IO.File]::AppendAllText('$REMOTE_DIR_PS\\commands.jsonl', \$t, [Text.UTF8Encoding]::new(\$false))\""
appended=0
for _attempt in 1 2 3 4 5; do
  ssh_bounded "$ps_append" >/dev/null 2>&1
  _rc=$?
  if (( _rc == 0 )); then
    appended=1
    break
  fi
  if (( _rc == 124 )) && deadline_reached; then
    timeout_exit
  fi
  (( _attempt < 5 )) && { sleep_bounded 1 || timeout_exit; }
done
if [[ $appended -ne 1 ]]; then
  echo "ssh append failed" >&2
  exit 1
fi
echo "commande $id envoyée à Eve Run, attente du résultat..." >&2

txtfile1="$(mktemp)"
txtfile2="$(mktemp)"
trap 'rm -f "$txtfile1" "$txtfile2"' EXIT

read_txt() {
  ssh_bounded "powershell -Command \"[IO.File]::ReadAllText('$REMOTE_DIR_PS\\results\\$id.txt', [Text.Encoding]::UTF8)\"" 2>/dev/null
}

# Attend un code de sortie numérique valide (deadline global
# posé avant l'append), puis lit la sortie : deux lectures
# successives identiques exigées (évite une sortie tronquée si
# le .txt est encore en cours d'écriture).
while :; do
  raw=$(ssh_bounded "powershell -Command \"if (Test-Path '$REMOTE_DIR_PS\\results\\$id.exit') { [IO.File]::ReadAllText('$REMOTE_DIR_PS\\results\\$id.exit') } else { 'PENDING' }\"" 2>/dev/null); _rc=$?
  if (( _rc == 124 )) && deadline_reached; then
    timeout_exit
  fi
  trimmed=$(printf '%s' "$raw" | tr -d '\r\n\t ')
  if [[ "$trimmed" =~ ^-?[0-9]+$ ]]; then
    code="$trimmed"
    got=0
    for _attempt in 1 2 3 4 5 6 7 8 9 10; do
      read_txt >"$txtfile1"; _rc1=$?
      if (( _rc1 == 124 )) && deadline_reached; then timeout_exit; fi
      if (( _rc1 == 0 )); then
        read_txt >"$txtfile2"; _rc2=$?
        if (( _rc2 == 124 )) && deadline_reached; then timeout_exit; fi
        if (( _rc2 == 0 )) && cmp -s "$txtfile1" "$txtfile2"; then
          got=1
          break
        fi
      fi
      (( _attempt < 10 )) && { sleep_bounded 1 || timeout_exit; }
    done
    if [[ $got -eq 1 ]]; then
      cat "$txtfile1"
    else
      echo "avertissement: commande $id terminée (exit $code) mais sortie results\\$id.txt illisible ou instable après 10 essais" >&2
    fi
    # Bash tronque les codes hors 0-255 (300 -> 44, -1 -> 255) : le
    # mapper explicitement sur 1 en affichant le code réel. Comparaison
    # en longueur d'abord : un code énorme déborderait l'arithmétique.
    _digits="${code#-}"
    _digits="${_digits#"${_digits%%[!0]*}"}"
    if [[ "$code" == -* || ${#_digits} -gt 3 ]] || (( 10#${_digits:-0} > 255 )); then
      echo "erreur: code de sortie distant hors plage 0-255 : $code (mappé sur 1)" >&2
      exit 1
    fi
    exit "$((10#$code))"
  fi
  now=$(date +%s)
  if (( now >= deadline )); then
    timeout_exit
  fi
  # Dormir au plus le temps restant : un POLL énorme (validé seul,
  # jusqu'à 9 999 999) ne doit pas dépasser le deadline (timeout=1
  # + poll=9999999 dormait ~115 jours).
  sleep_bounded "$POLL" || timeout_exit
done
