#!/usr/bin/env bash
# merge-dry-run.sh — Pré-vérification de fusion à blanc (lecture seule).
#
# Simule des fusions avec `git merge-tree --write-tree --name-only` sur le PC
# Windows cible (via le wrapper SSH Eve). N'effectue JAMAIS de merge : aucune
# branche, aucun index, aucun arbre de travail n'est modifié. Les seuls objets
# créés sont des arbres/commits temporaires sans référence (nettoyés par gc).
#
# Usage :
#   merge-dry-run.sh <repo_pc> <ref_integration> <ref1> [ref2 ...]
#   Une ref peut être une branche (ex. ticket/exemple) ou
#   wt:<chemin_worktree_pc> pour tester l'état non commité d'un worktree
#   (snapshot via `git stash create`, sans toucher au worktree).
#
# Sortie : tableau paire | verdict | fichiers en conflit | commits testés,
# avec signalement des branches ayant bougé depuis le dernier essai.
# Codes de sortie : 0 = tout propre · 1 = conflits trouvés · 2 = erreur
# (référence inexistante, repo introuvable…) — une erreur n'est pas un conflit.
#
# État du dernier essai : $MERGE_DRY_RUN_STATE, sinon
# $EVE_STATE_DIR/merge-dry-run-state.json (EVE_STATE_DIR défaut :
# $HOME/.local/state/eve). Wrapper SSH : $EVE_SSH_WRAPPER, sinon
# ../vm/eve-ssh.sh relatif à ce script ; EVE_SSH_TARGET (obligatoire
# pour le wrapper) est héritée de l'environnement.

set -u
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
SSH_WRAPPER="${EVE_SSH_WRAPPER:-$SCRIPT_DIR/../vm/eve-ssh.sh}"
STATE_DIR="${EVE_STATE_DIR:-$HOME/.local/state/eve}"
STATE_FILE="${MERGE_DRY_RUN_STATE:-$STATE_DIR/merge-dry-run-state.json}"

if [ "$#" -lt 3 ]; then
  echo "Usage: $0 <repo_pc> <ref_integration> <ref1> [ref2 ...]" >&2
  exit 2
fi
REPO="$1"; INTEGRATION="$2"; shift 2
REFS=("$@")

export EVE_WORKER_NAME="${EVE_WORKER_NAME:-merge-dry-run}"

pc() { # pc <commande PowerShell> -> stdout ; code de sortie propagé
  "$SSH_WRAPPER" "$1"
}

git_pc() { # git_pc <args git...> dans le repo
  pc "git -C '$REPO' $*"
}

# --- 0. Le repo existe ? -----------------------------------------------------
repo_check="$(pc "if (Test-Path '$REPO\\.git') { 'REPO_OK' } else { 'REPO_MISSING' }" 2>/dev/null | tr -d '\r' | tail -n1)"
if [ "$repo_check" = "REPO_MISSING" ]; then
  echo "ERREUR : dépôt introuvable sur le PC : $REPO" >&2
  exit 2
elif [ "$repo_check" != "REPO_OK" ]; then
  echo "ERREUR : PC injoignable via SSH (vérification du dépôt impossible) — verdict inconnu, pas « propre »" >&2
  exit 2
fi

# --- 1. Vérifier et résoudre chaque référence --------------------------------
declare -A COMMIT_OF LABEL_OF MOVED_OF
resolve_ref() { # $1 = ref demandée ; remplit COMMIT_OF/LABEL_OF ; retourne 2 si absente
  local ref="$1" sha
  if [[ "$ref" == wt:* ]]; then
    local wt="${ref#wt:}" wt_check
    wt_check="$(pc "if (Test-Path '$wt') { 'WT_OK' } else { 'WT_MISSING' }" 2>/dev/null | tr -d '\r' | tail -n1)"
    if [ "$wt_check" = "WT_MISSING" ]; then
      echo "ERREUR : worktree introuvable sur le PC : $wt" >&2; return 2
    elif [ "$wt_check" != "WT_OK" ]; then
      echo "ERREUR : PC injoignable via SSH (vérification du worktree impossible)" >&2; return 2
    fi
    sha="$(pc "git -C '$wt' stash create" | tr -d '\r' | tail -n1)"
    if [ -z "$sha" ]; then
      sha="$(pc "git -C '$wt' rev-parse HEAD" | tr -d '\r' | tail -n1)"
      LABEL_OF["$ref"]="worktree $wt (aucun changement non commité, HEAD)"
    else
      LABEL_OF["$ref"]="worktree $wt (snapshot non commité)"
    fi
    COMMIT_OF["$ref"]="$sha"
  else
    sha="$(git_pc "rev-parse --verify --quiet '$ref^{commit}'" 2>/dev/null | tr -d '\r' | tail -n1)"
    if [ -z "$sha" ]; then
      echo "ERREUR : référence inexistante dans $REPO : $ref" >&2; return 2
    fi
    COMMIT_OF["$ref"]="$sha"; LABEL_OF["$ref"]="$ref"
  fi
}

INT_SHA="$(git_pc "rev-parse --verify --quiet '$INTEGRATION^{commit}'" 2>/dev/null | tr -d '\r' | tail -n1)"
if [ -z "$INT_SHA" ]; then
  echo "ERREUR : référence d'intégration inexistante dans $REPO : $INTEGRATION" >&2
  exit 2
fi
for r in "${REFS[@]}"; do resolve_ref "$r" || exit 2; done

# --- 2. Branches ayant bougé depuis le dernier essai --------------------------
if [ -f "$STATE_FILE" ]; then
  for r in "${REFS[@]}"; do
    old="$(MDR_STATE="$STATE_FILE" MDR_REPO="$REPO" MDR_REF="$r" python3 -c "
import json,os
try:
    d=json.load(open(os.environ['MDR_STATE'])); print(d.get(os.environ['MDR_REPO'],{}).get(os.environ['MDR_REF'],''))
except Exception: print('')
" 2>/dev/null)"
    if [ -n "$old" ] && [ "$old" != "${COMMIT_OF[$r]}" ]; then
      MOVED_OF["$r"]="A BOUGÉ depuis le dernier essai ($old -> ${COMMIT_OF[$r]})"
    elif [ -n "$old" ]; then
      MOVED_OF["$r"]="inchangée depuis le dernier essai"
    else
      MOVED_OF["$r"]="premier essai"
    fi
  done
else
  for r in "${REFS[@]}"; do MOVED_OF["$r"]="premier essai"; done
fi

# --- 3. Simulation ------------------------------------------------------------
# merge_sim <commitA> <commitB> : affiche "PROPRE" ou la liste des conflits.
merge_sim() {
  local out code
  out="$(git_pc "merge-tree --write-tree --name-only $1 $2" 2>/dev/null)"; code=$?
  if [ -z "$(echo "$out" | tr -d '[:space:]')" ]; then echo "INCONNU (sortie vide)"; return 2; fi
  if [ "$code" -eq 0 ]; then echo "PROPRE"; return 0; fi
  if [ "$code" -eq 1 ]; then
    # Ligne 1 = OID de l'arbre ; lignes suivantes jusqu'à la ligne vide = conflits.
    echo "$out" | tr -d '\r' | sed -n '2,/^$/p' | sed '/^$/d' | tr '\n' ',' | sed 's/,$//; s/,/, /g'
    return 1
  fi
  echo "ERREUR merge-tree (code $code)"; return 2
}

# temp_commit <tree> <parent1> <parent2> : commit temporaire sans référence.
temp_commit() {
  git_pc "commit-tree $1 -p $2 -p $3 -m 'merge-dry-run temporaire (sans branche)'" | tr -d '\r' | tail -n1
}

echo "Pré-vérification de fusion à blanc — $REPO"
echo "Intégration : $INTEGRATION @ $INT_SHA"
for r in "${REFS[@]}"; do echo "  ${LABEL_OF[$r]} @ ${COMMIT_OF[$r]} — ${MOVED_OF[$r]}"; done
echo
printf '%-42s | %-9s | %s\n' "PAIRE" "VERDICT" "FICHIERS EN CONFLIT"
printf '%s\n' "------------------------------------------+-----------+----------------------------------------"

FOUND=0
# Chaque branche contre l'intégration
for r in "${REFS[@]}"; do
  res="$(merge_sim "$INT_SHA" "${COMMIT_OF[$r]}")"; code=$?
  if [ "$code" -eq 0 ]; then verdict="PROPRE"; files="—";
  elif [ "$code" -eq 1 ]; then verdict="CONFLIT"; files="$res"; FOUND=1;
  else verdict="ERREUR"; files="$res"; FOUND=2; fi
  printf '%-42s | %-9s | %s\n' "$INTEGRATION + ${LABEL_OF[$r]}" "$verdict" "$files"
done

# Chaque paire, dans les deux ordres (intégration + A, puis + B)
n=${#REFS[@]}
for ((i=0;i<n;i++)); do
  for ((j=0;j<n;j++)); do
    [ "$i" -eq "$j" ] && continue
    a="${REFS[$i]}"; b="${REFS[$j]}"
    tree="$(git_pc "merge-tree --write-tree $INT_SHA ${COMMIT_OF[$a]}" 2>/dev/null | tr -d '\r' | head -n1)"
    if [ -z "$tree" ]; then
      printf '%-42s | %-9s | %s\n' "+ ${LABEL_OF[$a]} puis + ${LABEL_OF[$b]}" "ERREUR" "arbre intermédiaire illisible"; FOUND=2; continue
    fi
    mid="$(temp_commit "$tree" "$INT_SHA" "${COMMIT_OF[$a]}")"
    res="$(merge_sim "$mid" "${COMMIT_OF[$b]}")"; code=$?
    if [ "$code" -eq 0 ]; then verdict="PROPRE"; files="—";
    elif [ "$code" -eq 1 ]; then verdict="CONFLIT"; files="$res"; FOUND=1;
    else verdict="ERREUR"; files="$res"; FOUND=2; fi
    printf '%-42s | %-9s | %s\n' "+ ${LABEL_OF[$a]} puis + ${LABEL_OF[$b]}" "$verdict" "$files"
  done
done

echo
echo "Commits testés :"
echo "  $INTEGRATION @ $INT_SHA"
for r in "${REFS[@]}"; do echo "  ${LABEL_OF[$r]} @ ${COMMIT_OF[$r]} — ${MOVED_OF[$r]}"; done

# --- 4. Mémoriser l'essai ------------------------------------------------------
mkdir -p "$(dirname "$STATE_FILE")"
MDR_STATE="$STATE_FILE" MDR_REPO="$REPO" MDR_INT="$INTEGRATION" MDR_INTSHA="$INT_SHA" python3 -c "
import json, os
f = os.environ['MDR_STATE']
d = {}
if os.path.exists(f):
    try: d = json.load(open(f))
    except Exception: d = {}
d.setdefault(os.environ['MDR_REPO'], {})[os.environ['MDR_INT']] = os.environ['MDR_INTSHA']
json.dump(d, open(f, 'w'), indent=1)
"
for r in "${REFS[@]}"; do
  MDR_STATE="$STATE_FILE" MDR_REPO="$REPO" MDR_REF="$r" MDR_SHA="${COMMIT_OF[$r]}" python3 -c "
import json, os
f = os.environ['MDR_STATE']
d = json.load(open(f)) if os.path.exists(f) else {}
d.setdefault(os.environ['MDR_REPO'], {})[os.environ['MDR_REF']] = os.environ['MDR_SHA']
json.dump(d, open(f, 'w'), indent=1)
"
done

if [ "$FOUND" -eq 0 ]; then echo "Verdict global : PROPRE — aucun conflit simulé."; exit 0; fi
if [ "$FOUND" -eq 1 ]; then echo "Verdict global : CONFLITS à résoudre avant merge (le script ne merge jamais)."; exit 1; fi
echo "Verdict global : ERREUR pendant la simulation." >&2; exit 2
