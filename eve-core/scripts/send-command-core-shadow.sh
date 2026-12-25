#!/usr/bin/env bash
# send-command-core-shadow.sh - cablage shadow point 7.3 (Adam ID 11).
#
# Defaut fail-closed : route v5 (script send-command existant, chemin
# explicite EVE_SEND_COMMAND_V5, aucun defaut personnel).
# Route Core seulement si EVE_RUN_ROUTE=core-shadow, avec base loopback
# HTTP port explicite hors 2027 : ce script ne peut pas toucher le Core
# prod/shadow 2027, ni basculer la prod, ni supprimer v5. Le retour v5
# = relancer sans EVE_RUN_ROUTE (ou =v5), prouve par le self-test.
# Toute autre valeur (core, prod, ...) est refusee exit 2.
#
# Env route core-shadow :
#   EVE_CORE_BIN               binaire eve-core (run-client --isolated)
#   EVE_RUN_CLIENT_BASE        http://127.0.0.1:<port hors 2027>
#   EVE_RUN_CLIENT_TOKEN_FILE  fichier jeton isole (jamais en argument)
#   EVE_RUN_CLIENT_V5_DIR      file v5 de retour (commands.jsonl/results)
# Env route v5 :
#   EVE_SEND_COMMAND_V5        chemin du send-command.sh v5 existant
set -uo pipefail

route="${EVE_RUN_ROUTE:-v5}"
case "$route" in
  v5)
    if [[ -z "${EVE_SEND_COMMAND_V5:-}" ]]; then
      echo "send-command shadow: EVE_SEND_COMMAND_V5 absent (route v5 par defaut)" >&2
      exit 2
    fi
    exec "$EVE_SEND_COMMAND_V5" "$@"
    ;;
  core-shadow)
    base="${EVE_RUN_CLIENT_BASE:-}"
    if [[ ! "$base" =~ ^http://(127\.0\.0\.1|localhost|\[::1\]):([0-9]{1,5})(/.*)?$ ]]; then
      echo "send-command shadow refuse: base loopback http port explicite requise" >&2
      exit 2
    fi
    port="${BASH_REMATCH[2]}"
    if [[ "$port" == "2027" || "$port" == "0" ]]; then
      echo "send-command shadow refuse: port 2027 (Core prod/shadow) interdit ici" >&2
      exit 2
    fi
    for var in EVE_CORE_BIN EVE_RUN_CLIENT_TOKEN_FILE EVE_RUN_CLIENT_V5_DIR; do
      if [[ -z "${!var:-}" ]]; then
        echo "send-command shadow refuse: $var absent" >&2
        exit 2
      fi
    done
    if [[ $# -eq 0 ]]; then
      echo "usage: send-command-core-shadow.sh <commande>" >&2
      exit 2
    fi
    exec "$EVE_CORE_BIN" run-client --isolated -- "$@"
    ;;
  *)
    echo "send-command shadow refuse: EVE_RUN_ROUTE=$route inconnu (v5|core-shadow, aucune bascule prod ici)" >&2
    exit 2
    ;;
esac
