#!/usr/bin/env bash
# Self-test du cablage shadow 7.3 : faux binaires en dossier temp,
# aucun reseau, aucun secret, aucun port reel contacte.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
script="$here/send-command-core-shadow.sh"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
fail=0
check() { # nom, attendu, obtenu
  if [[ "$2" == "$3" ]]; then echo "ok - $1"; else echo "FAIL - $1 attendu=$2 obtenu=$3"; fail=1; fi
}

cat > "$tmp/send-command-v5" <<'EOF'
#!/usr/bin/env bash
echo "v5:$*"
EOF
cat > "$tmp/eve-core" <<'EOF'
#!/usr/bin/env bash
echo "core:$* base=$EVE_RUN_CLIENT_BASE"
EOF
chmod +x "$tmp/send-command-v5" "$tmp/eve-core"
printf 'jeton-factice\n' > "$tmp/token"
mkdir -p "$tmp/v5dir"

out="$(EVE_SEND_COMMAND_V5="$tmp/send-command-v5" bash "$script" echo bonjour)"; code=$?
check "defaut route v5" "0:v5:echo bonjour" "$code:$out"

out="$(EVE_RUN_ROUTE=v5 EVE_SEND_COMMAND_V5="$tmp/send-command-v5" bash "$script" echo retour)"; code=$?
check "retour v5 explicite apres shadow" "0:v5:echo retour" "$code:$out"

out="$(EVE_RUN_ROUTE=core-shadow EVE_CORE_BIN="$tmp/eve-core" \
  EVE_RUN_CLIENT_BASE="http://127.0.0.1:18080" \
  EVE_RUN_CLIENT_TOKEN_FILE="$tmp/token" EVE_RUN_CLIENT_V5_DIR="$tmp/v5dir" \
  bash "$script" echo shadow)"; code=$?
check "route core-shadow isolee" \
  "0:core:run-client --isolated -- echo shadow base=http://127.0.0.1:18080" "$code:$out"

EVE_RUN_ROUTE=core-shadow EVE_CORE_BIN="$tmp/eve-core" \
  EVE_RUN_CLIENT_BASE="http://127.0.0.1:2027" \
  EVE_RUN_CLIENT_TOKEN_FILE="$tmp/token" EVE_RUN_CLIENT_V5_DIR="$tmp/v5dir" \
  bash "$script" echo interdit >/dev/null 2>&1; code=$?
check "port 2027 refuse" "2" "$code"

EVE_RUN_ROUTE=core-shadow EVE_CORE_BIN="$tmp/eve-core" \
  EVE_RUN_CLIENT_BASE="http://192.168.1.2:18080" \
  EVE_RUN_CLIENT_TOKEN_FILE="$tmp/token" EVE_RUN_CLIENT_V5_DIR="$tmp/v5dir" \
  bash "$script" echo interdit >/dev/null 2>&1; code=$?
check "non-loopback refuse" "2" "$code"

EVE_RUN_ROUTE=prod EVE_SEND_COMMAND_V5="$tmp/send-command-v5" \
  bash "$script" echo interdit >/dev/null 2>&1; code=$?
check "route prod refusee" "2" "$code"

bash "$script" echo sans-config >/dev/null 2>&1; code=$?
check "defaut sans EVE_SEND_COMMAND_V5 refuse" "2" "$code"

if [[ "$fail" -eq 0 ]]; then echo "send-command-core-shadow: 7/7 ok"; else echo "send-command-core-shadow: ECHECS"; fi
exit "$fail"
