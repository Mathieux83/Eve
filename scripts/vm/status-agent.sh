#!/usr/bin/env bash
# status-agent.sh — inscrit / met à jour un Sous-Agent (non-SSH) dans
# status-source.json, le snapshot poussé par le bridge vers Eve Console.
#
# Le wrapper eve-ssh.sh couvre les sessions SSH ; ce script couvre les
# agents eux-mêmes : tout coordinateur qui lance un worker l'inscrit au
# lancement (status running) et le passe en done/failed à la fin.
#
# Variables : EVE_STATE_DIR (défaut $HOME/.local/state/eve),
# EVE_STATUS_SOURCE (défaut $EVE_STATE_DIR/status-source.json),
# EVE_TIMEZONE (fuseau de generated_at ; défaut : fuseau local).
#
# Usage :
#   status-agent.sh upsert --name "Worker X" --task "..." \
#       --status running --started-at 2026-12-21T02:33:19+01:00 \
#       --progress "..." [--parent "Coordinateur Y"] \
#       [--identity-id 29] [--parent-identity-id 2]
# identity_id (registre permanent 61, 0-60) : mapping explicite vers
# Eve Core ; à défaut, le publisher parse "Nom (ID n)".
#   status-agent.sh set-status --name "Worker X" --status done \
#       [--progress "Terminé : ..."]
#
# Garanties : même flock que eve-ssh.sh (status-source.json.lock),
# écriture atomique (tmp + mv), entrées kind=ssh préservées telles
# quelles, generated_at rafraîchi (EVE_TIMEZONE ou fuseau local), statut validé
# (running|done|failed|blocked), options dupliquées refusées (la
# dernière valeur ne gagne plus en silence), --started-at validé
# au format ISO 8601 avec offset (ex. 2026-12-21T02:33:19+01:00,
# fraction et Z acceptés), JSON illisible = échec explicite
# (jamais de réinitialisation silencieuse).
set -euo pipefail

STATE_DIR="${EVE_STATE_DIR:-$HOME/.local/state/eve}"
STATUS_SOURCE="${EVE_STATUS_SOURCE:-$STATE_DIR/status-source.json}"

usage() {
  echo "usage: status-agent.sh upsert --name N --task T --status S --started-at ISO --progress P [--parent PARENT] [--identity-id 0-60] [--parent-identity-id 0-60]" >&2
  echo "       status-agent.sh set-status --name N --status S [--progress P]" >&2
  exit 1
}

[[ $# -ge 1 ]] || usage
mode="$1"; shift
name=""; task=""; status=""; started=""; progress=""; parent=""; identity_id=""; parent_identity_id=""
seen=" "
while [[ $# -gt 0 ]]; do
  case "$1" in
    --name|--task|--status|--started-at|--progress|--parent|--identity-id|--parent-identity-id)
      if [[ "$seen" == *" $1 "* ]]; then
        echo "status-agent: option dupliquée: $1" >&2
        usage
      fi
      seen+="$1 "
      if [[ $# -lt 2 ]]; then
        echo "status-agent: option $1 sans valeur" >&2
        usage
      fi
      case "$1" in
        --name) name="$2" ;;
        --task) task="$2" ;;
        --status) status="$2" ;;
        --started-at) started="$2" ;;
        --progress) progress="$2" ;;
        --parent) parent="$2" ;;
        --identity-id) identity_id="$2" ;;
        --parent-identity-id) parent_identity_id="$2" ;;
      esac
      shift 2 ;;
    *) echo "status-agent: option inconnue: $1" >&2; usage ;;
  esac
done

[[ -n "$name" && -n "$status" ]] || usage
case "$status" in
  running|done|failed|blocked) ;;
  *) echo "status-agent: statut invalide: $status (running|done|failed|blocked)" >&2; exit 1 ;;
esac
if [[ "$mode" == "upsert" ]]; then
  [[ -n "$task" && -n "$started" ]] || usage
elif [[ "$mode" != "set-status" ]]; then
  usage
fi

mkdir -p "$(dirname "$STATUS_SOURCE")"
(
  flock -x 9 || exit 1
  SA_MODE="$mode" SA_NAME="$name" SA_TASK="$task" SA_STATUS="$status" \
  SA_STARTED="$started" SA_PROGRESS="$progress" SA_PARENT="$parent" \
  SA_IDENTITY_ID="$identity_id" SA_PARENT_IDENTITY_ID="$parent_identity_id" \
  python3 - "$STATUS_SOURCE" <<'PYEOF'
import json, os, sys
from datetime import datetime
from zoneinfo import ZoneInfo, ZoneInfoNotFoundError

# Fuseau validé avant toute lecture/écriture : une valeur invalide est
# une erreur claire nommant la variable, pas un traceback, et le
# fichier de statut reste intact.
_tz_name = os.environ.get("EVE_TIMEZONE")
try:
    _tz = ZoneInfo(_tz_name) if _tz_name else None
except (ZoneInfoNotFoundError, ValueError):
    print(f"status-agent: EVE_TIMEZONE invalide : {_tz_name!r} "
          "(fuseau IANA attendu, ex. Europe/Paris)", file=sys.stderr)
    sys.exit(1)

path = sys.argv[1]
mode = os.environ["SA_MODE"]
name = os.environ["SA_NAME"]
status = os.environ["SA_STATUS"]

# --started-at validé avant toute lecture/écriture : ISO 8601 avec
# offset obligatoire (usage documenté 2026-12-21T02:33:19+01:00 ;
# fraction de seconde et Z acceptés), date réelle exigée. Sans
# offset, le tri par instant serait silencieusement faux.
_started = os.environ["SA_STARTED"]
if _started:
    import re
    _iso = (r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?"
            r"(?:Z|[+-]\d{2}:\d{2}(?::\d{2})?)")
    _ok = re.fullmatch(_iso, _started) is not None
    if _ok:
        try:
            _dt = datetime.fromisoformat(
                _started.replace("Z", "+00:00"))
            _ok = _dt.tzinfo is not None
        except ValueError:
            _ok = False
    if not _ok:
        print(f"status-agent: --started-at invalide : {_started!r} "
              "(ISO 8601 avec offset attendu, "
              "ex. 2026-12-21T02:33:19+01:00)", file=sys.stderr)
        sys.exit(1)

try:
    with open(path, encoding="utf-8") as f:
        data = json.load(f)
except FileNotFoundError:
    data = {"agents": [], "tasks": []}
except Exception as e:
    print(f"status-agent: status-source illisible, écriture refusée : {e}", file=sys.stderr)
    sys.exit(1)

agents = data.get("agents", [])
target = None
for a in agents:
    if a.get("kind") != "ssh" and a.get("name") == name:
        target = a
        break

if mode == "set-status" and target is None:
    print(f"status-agent: agent introuvable (non-SSH) : {name}", file=sys.stderr)
    sys.exit(1)

if target is None:
    target = {"name": name}
    agents.append(target)

target["status"] = status
if os.environ["SA_TASK"]:
    target["task"] = os.environ["SA_TASK"]
if os.environ["SA_STARTED"]:
    target["started_at"] = os.environ["SA_STARTED"]
if os.environ["SA_PROGRESS"]:
    target["progress"] = os.environ["SA_PROGRESS"]
if os.environ["SA_PARENT"]:
    target["parent"] = os.environ["SA_PARENT"]
for _env, _key in (("SA_IDENTITY_ID", "identity_id"),
                   ("SA_PARENT_IDENTITY_ID", "parent_identity_id")):
    _raw = os.environ.get(_env, "")
    if _raw:
        try:
            _id = int(_raw)
        except ValueError:
            _id = -1
        if not 0 <= _id <= 60:
            print(f"status-agent: {_key} invalide : {_raw!r} "
                  "(registre permanent 61, entier 0-60)", file=sys.stderr)
            sys.exit(1)
        target[_key] = _id

# Ordre d'affichage : agents non-SSH d'abord (running, puis blocked,
# puis done/failed, chacun du plus récent au plus ancien), sessions SSH
# ensuite dans leur ordre existant. L'app affiche dans l'ordre du
# fichier : sans ce tri, les agents en cours finissent sous le pli.
def _epoch(a):
    try:
        return datetime.fromisoformat(a.get("started_at", "")).timestamp()
    except Exception:
        return 0.0

_rank = {"running": 0, "blocked": 1, "done": 2, "failed": 2}
nonssh = [a for a in agents if a.get("kind") != "ssh"]
ssh = [a for a in agents if a.get("kind") == "ssh"]
nonssh.sort(key=lambda a: (_rank.get(a.get("status"), 3), -_epoch(a)))
data["agents"] = nonssh + ssh
data["generated_at"] = (datetime.now(_tz) if _tz
                        else datetime.now().astimezone()).isoformat(timespec="seconds")

tmp = path + ".tmp"
with open(tmp, "w", encoding="utf-8") as f:
    json.dump(data, f, ensure_ascii=False, indent=2)
os.replace(tmp, path)
print(f"status-agent: {name} -> {status}")
PYEOF
) 9>"$STATUS_SOURCE.lock"
