#!/usr/bin/env bash
# Tests 15b — aucun envoi réel : EVE_SEND_PRINT_PAYLOAD=1 imprime le JSON
# et sort avant tout append SSH.
set -uo pipefail
cd "$(dirname "$0")" || exit 1
SCRIPT=../send-command.sh
# Fixtures fictives : le mode payload n'envoie rien, mais les variables
# obligatoires sont validées avant tout envoi (voir section 5d).
export EVE_SSH_TARGET="${EVE_SSH_TARGET:-utilisateur@pc-exemple.invalid}"
export EVE_REMOTE_DIR="${EVE_REMOTE_DIR:-C:\\Users\\Public\\eve-chat}"
pass=0; fail=0
ok()   { echo "ok   $1"; pass=$((pass+1)); }
ko()   { echo "FAIL $1: $2"; fail=$((fail+1)); }

# Garde anti-envoi : sans le mode test, on n'invoque jamais le script.
grep -q 'EVE_SEND_PRINT_PAYLOAD' "$SCRIPT" || { echo "FAIL garde: mode test absent, aucun appel (anti-envoi)"; exit 1; }

payload() { EVE_SEND_PRINT_PAYLOAD=1 "$SCRIPT" "$@" 2>/dev/null; }
# assert_json <nom> <json> <expr-python-sur-d>
assert_json() {
  if printf '%s' "$2" | python3 -c "import json,sys; d=json.load(sys.stdin); assert ($3), d"; then ok "$1"; else ko "$1" "$2"; fi
}

# 1. Sans option : payload strictement inchangé (id/ts/cmd, cwd si fourni)
j=$(payload "echo bonjour")
assert_json payload_sans_option_identique "$j" "list(d)==['id','ts','cmd'] and d['cmd']=='echo bonjour'"
j=$(payload "echo bonjour" 'C:\tmp')
assert_json payload_sans_option_avec_cwd "$j" "list(d)==['id','ts','cmd','cwd'] and d['cwd']==r'C:\tmp'"

# 2. Avec lane/tags : ordre d'apparition, git:/heavy/net, dédup 1re occurrence
j=$(payload --lane worker-a --heavy --git Eve --tag custom --net --heavy --tag custom "build" 'C:\repo')
assert_json payload_avec_lane_tags "$j" "d['lane']=='worker-a' and d['tags']==['heavy','git:Eve','custom','net'] and d['cwd']==r'C:\repo'"
j=$(payload --tag git:Eve "x")
assert_json payload_tag_git_direct "$j" "d['tags']==['git:Eve'] and 'lane' not in d"

# 3. Séparateur -- : commande commençant par un tiret
j=$(payload --lane w1 -- "-commande")
assert_json payload_separateur "$j" "d['cmd']=='-commande' and d['lane']=='w1'"

# 4. Limites : 8 tags ok, lane/tag de 64 ok
j=$(payload --tag a --tag b --tag c --tag d --tag e --tag f --tag g --tag h "x")
assert_json payload_8_tags_ok "$j" "len(d['tags'])==8"
long64=$(printf 'a%.0s' $(seq 64))
j=$(payload --lane "$long64" --tag "$long64" "x")
assert_json payload_64_ok "$j" "len(d['lane'])==64 and len(d['tags'][0])==64"
long60=$(printf 'r%.0s' $(seq 60))
j=$(payload --git "$long60" "x")
assert_json payload_git_repo60_ok "$j" "d['tags']==['git:'+'r'*60] and len(d['tags'][0])==64"
j=$(payload --tag "git:$long60" "x")
assert_json payload_tag_git_repo60_ok "$j" "len(d['tags'][0])==64"

# 5. Options invalides : exit != 0, usage stderr, aucun payload stdout
invalide() {
  local nom="$1"; shift
  out=$(EVE_SEND_PRINT_PAYLOAD=1 "$SCRIPT" "$@" 2>/tmp/sc-err.$$); rc=$?
  if [[ $rc -ne 0 && -z "$out" ]] && grep -qi usage /tmp/sc-err.$$; then ok "options_invalides_refusees/$nom";
  else ko "options_invalides_refusees/$nom" "rc=$rc out=$out err=$(cat /tmp/sc-err.$$)"; fi
  rm -f /tmp/sc-err.$$
}
long65=$(printf 'a%.0s' $(seq 65))
invalide option_inconnue --bogus "x"
invalide lane_sans_valeur --lane
invalide lane_vide --lane "" "x"
invalide tag_vide --tag "" "x"
invalide git_vide --git "" "x"
invalide git_tag_sans_repo --tag "git:" "x"
invalide lane_trop_longue --lane "$long65" "x"
invalide tag_trop_long --tag "$long65" "x"
invalide lane_controle --lane "$(printf 'a\tb')" "x"
invalide tag_controle --tag "$(printf 'a\nb')" "x"
invalide trop_de_tags --tag a --tag b --tag c --tag d --tag e --tag f --tag g --tag h --tag i "x"
invalide commande_absente --lane w1
invalide aucune_commande
invalide trop_d_arguments "x" "cwd" "extra"
# 5b. Ronde 15b : tag git: final, unicité repo, lane, valeurs en « - »
long61=$(printf 'r%.0s' $(seq 61))
invalide git_repo61 --git "$long61" "x"
invalide tag_git_repo61 --tag "git:$long61" "x"
invalide git_espaces --git "  " "x"
invalide tag_git_espaces --tag "git:  " "x"
invalide git_espace_avant --git " Eve" "x"
invalide git_espace_apres --git "Eve " "x"
invalide tag_git_espace_avant --tag "git: Eve" "x"
invalide tag_git_espace_apres --tag "git:Eve " "x"
invalide tag_git_bord_externe --tag " git:Eve" "x"
invalide deux_git --git Eve --git Autre "x"
invalide deux_git_identiques --git Eve --git Eve "x"
invalide tag_git_plus_git --tag git:Eve --git Autre "x"
invalide git_plus_tag_git --git Eve --tag git:Autre "x"
invalide deux_tag_git --tag git:Eve --tag git:Autre "x"
invalide deux_tag_git_identiques --tag git:Eve --tag git:Eve "x"
invalide lane_repetee --lane w1 --lane w2 "x"
invalide lane_repetee_identique --lane w1 --lane w1 "x"
invalide lane_valeur_tiret --lane -w1 "x"
invalide tag_valeur_tiret --tag -custom "x"
invalide git_valeur_tiret --git -Eve "x"
invalide lane_valeur_option --lane --heavy "x"
# 5b2. Ronde 2 : préfixe git: insensible à la casse (unicité, bords,
# repo vide, longueur) ; seul, émis tel quel.
j=$(payload --tag GIT:Eve "x")
assert_json payload_tag_GIT_majuscule_seul "$j" "d['tags']==['GIT:Eve']"
j=$(payload --tag gIt:Eve "x")
assert_json payload_tag_gIt_mixte_seul "$j" "d['tags']==['gIt:Eve']"
j=$(payload --tag "GIT:$long60" "x")
assert_json payload_tag_GIT_repo60_ok "$j" "len(d['tags'][0])==64"
invalide tag_GIT_plus_git --tag GIT:Eve --git Eve "x"
invalide tag_GIT_espaces --tag "GIT:  " "x"
invalide tag_GIT_plus_tag_git --tag GIT:Eve --tag git:Autre "x"
invalide git_plus_tag_GIT --git Eve --tag GIT:Autre "x"
invalide git_plus_tag_Git_meme_repo --git Eve --tag Git:Eve "x"
invalide deux_tag_GIT_identiques --tag GIT:Eve --tag GIT:Eve "x"
invalide tag_Git_bord_externe --tag " Git:Eve" "x"
invalide tag_Git_espace_avant --tag "Git: Eve" "x"
invalide tag_gIt_espace_apres --tag "gIt:Eve " "x"
invalide tag_GIT_sans_repo --tag "GIT:" "x"
invalide tag_GIT_repo61 --tag "GIT:$long61" "x"

# 5b3. Ronde 3 : Unicode aligné exécuteur Rust — 64 caractères
# accentués (128 octets) acceptés même en locale C, 65 refusés,
# contrôle C1 (U+0080-U+009F) refusé, tag sans espace de bord.
accent64=$(printf '\xc3\xa9%.0s' $(seq 64))
accent65=$(printf '\xc3\xa9%.0s' $(seq 65))
accent60=$(printf '\xc3\xa9%.0s' $(seq 60))
accent61=$(printf '\xc3\xa9%.0s' $(seq 61))
j=$(LC_ALL=C EVE_SEND_PRINT_PAYLOAD=1 "$SCRIPT" --lane "$accent64" --tag "$accent64" "x" 2>/dev/null)
assert_json payload_64_accentues_locale_C "$j" "d['lane']=='é'*64 and d['tags']==['é'*64]"
j=$(payload --git "$accent60" "x")
assert_json payload_git_repo60_accentues_ok "$j" "d['tags']==['git:'+'é'*60] and len(d['tags'][0])==64"
invalide lane_65_accentues --lane "$accent65" "x"
invalide tag_65_accentues --tag "$accent65" "x"
invalide git_repo61_accentues --git "$accent61" "x"
invalide lane_controle_c1 --lane "$(printf 'a\xc2\x85b')" "x"
invalide tag_controle_c1 --tag "$(printf 'a\xc2\x85b')" "x"
invalide tag_c1_borne_haute --tag "$(printf 'a\xc2\x9fb')" "x"
invalide lane_del --lane "$(printf 'a\x7fb')" "x"
j=$(payload --tag "$(printf 'a\xc2\xa0b')" "x")
assert_json payload_nbsp_interne_ok "$j" "d['tags']==['a\\u00a0b']"
invalide tag_espace_avant --tag " heavy" "x"
invalide tag_espace_apres --tag "heavy " "x"
invalide tag_espaces_seuls --tag "   " "x"
j=$(payload --tag "a b" "x")
assert_json payload_tag_espace_interne_ok "$j" "d['tags']==['a b']"

# 5c. EVE_SEND_PRINT_PAYLOAD : seul « 1 » exact = dry-run. 0/autre =
# nominal, prouvé sans envoi réel via un stub ssh en tête de PATH
# (le stub échoue : le script doit tenter l'append, pas imprimer le JSON).
stubdir=$(mktemp -d)
printf '#!/bin/sh\necho called >>"%s/ssh.log"\nexit 1\n' "$stubdir" >"$stubdir/ssh"
chmod +x "$stubdir/ssh"
for val in 0 yes; do
  : >"$stubdir/ssh.log"
  out=$(EVE_SEND_PRINT_PAYLOAD="$val" PATH="$stubdir:$PATH" "$SCRIPT" "echo x" 2>"$stubdir/err"); rc=$?
  if [[ $rc -ne 0 && -z "$out" && -s "$stubdir/ssh.log" ]] && grep -q 'ssh append failed' "$stubdir/err"; then
    ok "print_payload_${val}_nominal"
  else ko "print_payload_${val}_nominal" "rc=$rc out=$out err=$(cat "$stubdir/err")"; fi
done
rm -rf "$stubdir"

# 5d. Variables obligatoires : sans EVE_SSH_TARGET / EVE_REMOTE_DIR,
# refus explicite avant payload/envoi (aucun défaut personnel).
for var in EVE_SSH_TARGET EVE_REMOTE_DIR; do
  errf=$(mktemp)
  out=$(env -u "$var" EVE_SEND_PRINT_PAYLOAD=1 "$SCRIPT" "x" 2>"$errf"); rc=$?
  if [[ $rc -ne 0 && -z "$out" ]] && grep -q "$var obligatoire" "$errf"; then
    ok "variable_obligatoire/$var"
  else ko "variable_obligatoire/$var" "rc=$rc out=$out err=$(cat "$errf")"; fi
  rm -f "$errf"
done

# 5e. Chargeur EVE_ENV_FILE : chargé seulement si les deux variables
# obligatoires sont absentes (fixtures fictives, mode payload).
envfile=$(mktemp)
printf 'EVE_SSH_TARGET=utilisateur@pc-envfile.invalid\nEVE_REMOTE_DIR=C:\\\\Users\\\\Public\\\\eve-chat\n' >"$envfile"
j=$(env -u EVE_SSH_TARGET -u EVE_REMOTE_DIR EVE_ENV_FILE="$envfile" EVE_SEND_PRINT_PAYLOAD=1 "$SCRIPT" "x" 2>/dev/null)
assert_json env_file_charge_si_variables_absentes "$j" "d['cmd']=='x'"
rm -f "$envfile"

# 6. Garanties durcies conservées (lecture du script ; motifs littéraux)
g=1
# shellcheck disable=SC2016
grep -q 'id="$(date +%s%N)-$$-$RANDOM"' "$SCRIPT" || g=0
grep -q 'for _attempt in 1 2 3 4 5; do' "$SCRIPT" || g=0
# shellcheck disable=SC2016
grep -q 'cmp -s "$txtfile1" "$txtfile2"' "$SCRIPT" || g=0
grep -q 'EVE_SEND_TIMEOUT:-600' "$SCRIPT" || g=0
# shellcheck disable=SC2016
grep -q 'UserKnownHostsFile=$HOME/.ssh/known_hosts' "$SCRIPT" || g=0
grep -q 'EVE_SSH_TARGET obligatoire' "$SCRIPT" || g=0
grep -q 'EVE_REMOTE_DIR obligatoire' "$SCRIPT" || g=0
grep -Eq '\$\{?EVE_WORKER_NAME' "$SCRIPT" && g=0   # affinité explicite seulement
if [[ $g -eq 1 ]]; then ok garanties_durcies_conservees; else ko garanties_durcies_conservees grep; fi


# 7. EVE_SEND_TIMEOUT / EVE_SEND_POLL : entiers positifs exigés
# (poll >= 1), refus explicite avant tout envoi, même en mode payload.
for spec in "EVE_SEND_TIMEOUT=0" "EVE_SEND_TIMEOUT=-5" "EVE_SEND_TIMEOUT=abc" \
            "EVE_SEND_TIMEOUT=1.5" "EVE_SEND_POLL=0" "EVE_SEND_POLL=-1" \
            "EVE_SEND_POLL=xyz" "EVE_SEND_TIMEOUT=99999999"; do
  var="${spec%%=*}"
  errf=$(mktemp)
  out=$(env "$spec" EVE_SEND_PRINT_PAYLOAD=1 "$SCRIPT" "x" 2>"$errf"); rc=$?
  if [[ $rc -ne 0 && -z "$out" ]] && grep -q "$var" "$errf"; then
    ok "timeout_poll_invalide/$spec"
  else ko "timeout_poll_invalide/$spec" "rc=$rc out=$out err=$(cat "$errf")"; fi
  rm -f "$errf"
done
j=$(EVE_SEND_TIMEOUT=060 EVE_SEND_POLL=01 EVE_SEND_PRINT_PAYLOAD=1 "$SCRIPT" "x" 2>/dev/null)
assert_json timeout_poll_valides_zeros_initiaux "$j" "d['cmd']=='x'"

# 8. Parcours complet mocké (stub ssh) : apostrophe de EVE_REMOTE_DIR
# doublée dans le PowerShell, code distant propagé, code hors 0-255
# mappé sur 1 avec le code réel affiché.
stubdir=$(mktemp -d)
cat >"$stubdir/ssh" <<'STUBEOF'
#!/bin/sh
# Dernier argument = commande PowerShell distante.
for last; do :; done
printf '%s\n' "$last" >>"$STUB_LOG"
case "$last" in
  *commands.jsonl*) exit 0 ;;
  *.exit*) printf '%s' "$STUB_EXIT" ;;
  *.txt*) printf 'sortie distante\n' ;;
esac
exit 0
STUBEOF
chmod +x "$stubdir/ssh"
run_stub() { # $1=code distant simulé ; pose rc/out/err
  : >"$stubdir/ssh.log"
  out=$(STUB_LOG="$stubdir/ssh.log" STUB_EXIT="$1" \
        EVE_REMOTE_DIR="C:\\Users\\Public\\eve'chat" \
        EVE_SEND_TIMEOUT=10 EVE_SEND_POLL=1 \
        PATH="$stubdir:$PATH" "$SCRIPT" "echo x" 2>"$stubdir/err"); rc=$?
  err=$(cat "$stubdir/err")
}
run_stub 0
if [[ $rc -eq 0 && "$out" == *"sortie distante"* ]]; then ok stub_code_0; else ko stub_code_0 "rc=$rc out=$out err=$err"; fi
if grep -q "eve''chat" "$stubdir/ssh.log" && ! grep -q "eve'chat" "$stubdir/ssh.log"; then
  ok remote_dir_apostrophe_doublee
else ko remote_dir_apostrophe_doublee "$(cat "$stubdir/ssh.log")"; fi
run_stub 7
if [[ $rc -eq 7 ]]; then ok stub_code_7_propage; else ko stub_code_7_propage "rc=$rc err=$err"; fi
for code in 256 300 -1; do
  run_stub "$code"
  if [[ $rc -eq 1 ]] && grep -q -- "$code" <<<"$err"; then
    ok "code_hors_plage_mappe_1/$code"
  else ko "code_hors_plage_mappe_1/$code" "rc=$rc err=$err"; fi
done
rm -rf "$stubdir"

# 9. Régression : poll énorme borné par le deadline. timeout=1 +
# poll=9999999 dormait ~115 jours (sleep du poll avant re-contrôle).
# Stub ssh toujours PENDING ; garde externe `timeout 10` : si le bug
# revient, le processus est tué sans le message de timeout du script.
stubdir=$(mktemp -d)
cat >"$stubdir/ssh" <<'STUBEOF'
#!/bin/sh
for last; do :; done
case "$last" in
  *commands.jsonl*) exit 0 ;;
  *.exit*) printf 'PENDING' ;;
esac
exit 0
STUBEOF
chmod +x "$stubdir/ssh"
debut=$(date +%s)
out=$(timeout 10 env EVE_SEND_TIMEOUT=1 EVE_SEND_POLL=9999999 \
        PATH="$stubdir:$PATH" "$SCRIPT" "echo x" 2>"$stubdir/err"); rc=$?
duree=$(( $(date +%s) - debut ))
if [[ $rc -eq 124 && $duree -lt 5 ]] &&
   grep -q "timeout: pas de résultat après 1 s" "$stubdir/err"; then
  ok poll_enorme_borne_par_deadline
else
  ko poll_enorme_borne_par_deadline "rc=$rc duree=${duree}s err=$(cat "$stubdir/err")"
fi
rm -rf "$stubdir"

# 10. Régression : ssh qui pend (blackhole après établissement,
# ConnectTimeout ne couvre que la connexion) borné par le
# deadline global, sur append, poll et lecture .txt. Stub qui
# dort 30 s sur l'opération visée ; timeout=2, garde externe
# 10 s : rc 124, message de timeout et durée totale < 6 s.
for hang in append poll txt; do
  stubdir=$(mktemp -d)
  cat >"$stubdir/ssh" <<'STUBEOF'
#!/bin/sh
for last; do :; done
case "$last" in
  *commands.jsonl*)
    [ "$STUB_HANG" = append ] && exec sleep 30
    exit 0 ;;
  *.exit*)
    [ "$STUB_HANG" = poll ] && exec sleep 30
    printf '0' ;;
  *.txt*)
    [ "$STUB_HANG" = txt ] && exec sleep 30
    printf 'sortie distante\n' ;;
esac
exit 0
STUBEOF
  chmod +x "$stubdir/ssh"
  debut=$(date +%s)
  out=$(timeout 10 env STUB_HANG="$hang" EVE_SEND_TIMEOUT=2 EVE_SEND_POLL=1 \
          PATH="$stubdir:$PATH" "$SCRIPT" "echo x" 2>"$stubdir/err"); rc=$?
  duree=$(( $(date +%s) - debut ))
  if [[ $rc -eq 124 && $duree -ge 1 && $duree -lt 6 ]] &&
     grep -q "timeout: pas de résultat après 2 s" "$stubdir/err"; then
    ok "ssh_qui_pend_borne/$hang (${duree}s)"
  else
    ko "ssh_qui_pend_borne/$hang" "rc=$rc duree=${duree}s err=$(cat "$stubdir/err")"
  fi
  rm -rf "$stubdir"
done

# 10b. Un ssh qui rend lui-même 124 avant le deadline n'est pas
# un timeout : append réessayé puis échec append (rc 1), pas 124.
stubdir=$(mktemp -d)
printf '#!/bin/sh\nexit 124\n' >"$stubdir/ssh"
chmod +x "$stubdir/ssh"
out=$(timeout 10 env EVE_SEND_TIMEOUT=10 EVE_SEND_POLL=1 \
        PATH="$stubdir:$PATH" "$SCRIPT" "echo x" 2>"$stubdir/err"); rc=$?
if [[ $rc -eq 1 ]] && grep -q "ssh append failed" "$stubdir/err"; then
  ok ssh_124_rapide_pas_timeout
else
  ko ssh_124_rapide_pas_timeout "rc=$rc err=$(cat "$stubdir/err")"
fi
rm -rf "$stubdir"

echo "--- $pass ok, $fail fail"
[[ $fail -eq 0 ]]
