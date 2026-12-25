#!/usr/bin/env bash
# Hook Muse eve-chat-inbox (Alba ID35, Étape 5 point 12, 2026-12-25).
# Poll 15 s, script seul : silent si aucun message Chat Core non acquitté
# dans l'inbox durable de l'agent VM, wake (agent LLM = Eve) sinon.
# Anti-doublon : même signature d'inbox non acquittée réveillée au plus
# une fois par 10 min (le worker acquitte après réponse ; si le réveil
# échoue, re-réveil après 10 min, jamais de perte silencieuse).
# Aucun secret lu. Le payload porte kind/id/texte tronqué des messages
# non acquittés ; le worker relit l'inbox complète avant de répondre.
set -uo pipefail
source "$HATCH_HOOK_RUNTIME"

STATE_DIR="${EVE_CHAT_INBOX_STATE_DIR:-$HOME/.local/share/eve-vm-agent/state}"
INBOX="$STATE_DIR/chat-inbox.jsonl"
ACK="$STATE_DIR/chat-inbox.ack"
REWAKE_AFTER_S=600

if [ ! -f "$INBOX" ]; then
  silent "eve-chat-inbox: inbox absente (agent VM pas encore déployé ou aucun message)" '{}'
  exit 0
fi

# Calcule les enregistrements non acquittés : sortie JSON une ligne
# {count, signature, records:[{kind,message_id,text,correction,deleted}]}
result=$(python3 - "$INBOX" "$ACK" <<'PY'
import hashlib, json, sys
inbox_path, ack_path = sys.argv[1], sys.argv[2]
acked = set()
try:
    with open(ack_path, encoding="utf-8") as f:
        acked = {line.strip() for line in f if line.strip()}
except FileNotFoundError:
    pass
records = []
try:
    with open(inbox_path, encoding="utf-8") as f:
        for line in f:
            line = line.strip()
            if not line:
                continue
            try:
                rec = json.loads(line)
            except json.JSONDecodeError:
                continue
            if rec.get("key") in acked:
                continue
            records.append({
                "kind": rec.get("kind"),
                "message_id": rec.get("message_id"),
                "text": (rec.get("text") or "")[:500],
                "correction": bool(rec.get("correction")),
                "deleted": bool(rec.get("deleted")),
                "key": rec.get("key"),
            })
except FileNotFoundError:
    pass
signature = hashlib.sha256(
    "\n".join(sorted(r["key"] or "" for r in records)).encode()
).hexdigest()[:16] if records else ""
print(json.dumps({"count": len(records), "signature": signature,
                  "records": records[-10:]}, ensure_ascii=False))
PY
) || { silent "eve-chat-inbox: lecture inbox impossible" '{}'; exit 0; }

count=$(printf '%s' "$result" | python3 -c 'import json,sys; print(json.load(sys.stdin)["count"])')
if [ "$count" = "0" ]; then
  silent "eve-chat-inbox: aucun message non acquitté" '{}'
  exit 0
fi

signature=$(printf '%s' "$result" | python3 -c 'import json,sys; print(json.load(sys.stdin)["signature"])')
now=$(date +%s)
last_sig=$(hook_state_get last_signature 2>/dev/null || echo "")
last_wake=$(hook_state_get last_wake_epoch 2>/dev/null || echo 0)
case "$last_wake" in ''|*[!0-9]*) last_wake=0 ;; esac

if [ "$signature" = "$last_sig" ] && [ $((now - last_wake)) -lt "$REWAKE_AFTER_S" ]; then
  silent "eve-chat-inbox: $count message(s) non acquitté(s), réveil déjà émis il y a $((now - last_wake)) s" '{}'
  exit 0
fi

if [ "${HATCH_HOOK_DRY_RUN:-0}" != "1" ]; then
  hook_state_set last_signature "$signature" 2>/dev/null || true
  hook_state_set last_wake_epoch "$now" 2>/dev/null || true
fi
wake "Chat Core : $count message(s) de Mathieux en attente dans l'inbox Eve (répondre via outbox, puis acquitter)" "$result"
