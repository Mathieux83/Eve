#!/usr/bin/env bash
# Tests de status-agent.sh — fichier de statut temporaire, aucun envoi.
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SCRIPT="$SCRIPT_DIR/../status-agent.sh"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
export EVE_STATUS_SOURCE="$TMP/status-source.json"
pass=0; fail=0
ok() { echo "ok   $1"; pass=$((pass + 1)); }
ko() { echo "FAIL $1: $2"; fail=$((fail + 1)); }

# 1. Parcours nominal : upsert puis set-status, entrées SSH préservées.
cat >"$EVE_STATUS_SOURCE" <<'EOF'
{"agents": [{"name": "SSH — hostname", "kind": "ssh", "status": "done", "started_at": "2026-12-21T00:00:00+01:00"}], "tasks": []}
EOF
if "$SCRIPT" upsert --name "Worker Test" --task "tâche" --status running \
     --started-at "2026-12-21T01:00:00+01:00" --progress "en cours" >/dev/null &&
   "$SCRIPT" set-status --name "Worker Test" --status "done" \
     --progress "Terminé" >/dev/null &&
   python3 - "$EVE_STATUS_SOURCE" <<'PYEOF'
import json, sys
data = json.load(open(sys.argv[1], encoding="utf-8"))
agents = {a["name"]: a for a in data["agents"]}
assert agents["Worker Test"]["status"] == "done"
assert agents["SSH — hostname"]["kind"] == "ssh"
assert data["generated_at"]
PYEOF
then ok parcours_nominal; else ko parcours_nominal "upsert/set-status"; fi

# 2. Option sans valeur : erreur claire, pas de crash set -u, pas d'écriture.
avant="$(cat "$EVE_STATUS_SOURCE")"
for args in "upsert --name" "set-status --name Worker --status" \
            "upsert --name Worker --task"; do
  # shellcheck disable=SC2086 # découpage voulu des arguments du cas
  out=$("$SCRIPT" $args 2>"$TMP/err"); rc=$?
  if [[ $rc -ne 0 && -z "$out" ]] && grep -q "sans valeur" "$TMP/err" &&
     ! grep -qi "unbound" "$TMP/err"; then
    ok "option_sans_valeur/$args"
  else ko "option_sans_valeur/$args" "rc=$rc err=$(cat "$TMP/err")"; fi
done
if [[ "$(cat "$EVE_STATUS_SOURCE")" == "$avant" ]]; then
  ok option_sans_valeur_sans_ecriture
else ko option_sans_valeur_sans_ecriture "fichier modifié"; fi

# 3. EVE_TIMEZONE invalide : erreur claire nommant la variable, fichier
# intact ; fuseau valide accepté.
out=$(EVE_TIMEZONE="Pas/UnFuseau" "$SCRIPT" set-status \
        --name "Worker Test" --status failed 2>"$TMP/err"); rc=$?
if [[ $rc -ne 0 ]] && grep -q "EVE_TIMEZONE" "$TMP/err" &&
   ! grep -q "Traceback" "$TMP/err"; then
  ok timezone_invalide_erreur_claire
else ko timezone_invalide_erreur_claire "rc=$rc err=$(cat "$TMP/err")"; fi
if [[ "$(cat "$EVE_STATUS_SOURCE")" == "$avant" ]]; then
  ok timezone_invalide_sans_ecriture
else ko timezone_invalide_sans_ecriture "fichier modifié"; fi
if EVE_TIMEZONE="Europe/Paris" "$SCRIPT" set-status \
     --name "Worker Test" --status "done" >/dev/null; then
  ok timezone_valide_accepte
else ko timezone_valide_accepte "rc=$?"; fi

# 4. Options dupliquées refusées (la dernière valeur ne gagne plus),
# sans écriture.
avant="$(cat "$EVE_STATUS_SOURCE")"
for args in \
  "upsert --name A --name B --task t --status running --started-at 2026-12-21T01:00:00+01:00" \
  "upsert --name A --task t --task u --status running --started-at 2026-12-21T01:00:00+01:00" \
  "set-status --name Worker --status done --status failed" \
  "upsert --name A --task t --status running --started-at 2026-12-21T01:00:00+01:00 --started-at 2026-12-21T02:00:00+01:00" \
  "set-status --name Worker --status done --progress a --progress b" \
  "upsert --name A --task t --status running --started-at 2026-12-21T01:00:00+01:00 --parent P --parent Q"; do
  # shellcheck disable=SC2086 # découpage voulu des arguments du cas
  out=$("$SCRIPT" $args 2>"$TMP/err"); rc=$?
  if [[ $rc -ne 0 && -z "$out" ]] && grep -q "dupliquée" "$TMP/err"; then
    ok "option_dupliquee_refusee/$args"
  else ko "option_dupliquee_refusee/$args" "rc=$rc err=$(cat "$TMP/err")"; fi
done
if [[ "$(cat "$EVE_STATUS_SOURCE")" == "$avant" ]]; then
  ok option_dupliquee_sans_ecriture
else ko option_dupliquee_sans_ecriture "fichier modifié"; fi

# 5. --started-at : ISO 8601 avec offset exigé, date réelle ; fraction
# et Z acceptés. Refus sans écriture.
for bad in "2026-12-21T01:00:00" "2026-12-21" "demain" \
           "2026-13-21T01:00:00+01:00" "2026-12-21 01:00:00+01:00" \
           "2026-12-21T25:00:00+01:00" "2026-12-21T01:00+01:00"; do
  out=$("$SCRIPT" upsert --name "Worker Test" --task t --status running \
          --started-at "$bad" 2>"$TMP/err"); rc=$?
  if [[ $rc -ne 0 ]] && grep -q "started-at invalide" "$TMP/err" &&
     ! grep -q "Traceback" "$TMP/err"; then
    ok "started_at_invalide/$bad"
  else ko "started_at_invalide/$bad" "rc=$rc err=$(cat "$TMP/err")"; fi
done
if [[ "$(cat "$EVE_STATUS_SOURCE")" == "$avant" ]]; then
  ok started_at_invalide_sans_ecriture
else ko started_at_invalide_sans_ecriture "fichier modifié"; fi
for good in "2026-12-21T01:00:00+01:00" "2026-12-21T01:00:00.123+01:00" \
            "2026-12-21T00:00:00Z" "2026-12-21T01:00:00-05:30"; do
  if "$SCRIPT" upsert --name "Worker Test" --task t --status running \
       --started-at "$good" >/dev/null; then
    ok "started_at_valide/$good"
  else ko "started_at_valide/$good" "rc=$?"; fi
done

# 6. identity_id registre 61 : stocké, validé 0-60, refus sans écriture.
if "$SCRIPT" upsert --name "Lola (ID 29)" --task "1.1" --status running \
     --started-at "2026-12-25T10:20:00+01:00" --progress "en cours" \
     --parent "Kevin (ID 2)" --identity-id 29 --parent-identity-id 2 >/dev/null &&
   python3 - "$EVE_STATUS_SOURCE" <<'PYEOF'
import json, sys
data = json.load(open(sys.argv[1], encoding="utf-8"))
lola = [a for a in data["agents"] if a["name"] == "Lola (ID 29)"][0]
assert lola["identity_id"] == 29
assert lola["parent_identity_id"] == 2
PYEOF
then ok identity_id_stocke; else ko identity_id_stocke "upsert identity"; fi
avant="$(cat "$EVE_STATUS_SOURCE")"
out=$("$SCRIPT" upsert --name "X" --task t --status running \
  --started-at "2026-12-25T10:20:00+01:00" --identity-id 99 2>"$TMP/err"); rc=$?
if [[ $rc -ne 0 ]] && grep -q "identity_id invalide" "$TMP/err" &&
   [[ "$(cat "$EVE_STATUS_SOURCE")" == "$avant" ]]; then
  ok identity_id_invalide_refuse
else ko identity_id_invalide_refuse "rc=$rc"; fi

echo "--- $pass ok, $fail fail"
[[ $fail -eq 0 ]]
