#!/usr/bin/env bash
# Tests du scan assainissement embarqué dans .github/workflows/ci.yml.
# Le scan est extrait du workflow (source unique), puis exécuté sur
# une copie temporaire de l'arbre suivi mutée cas par cas : dépôt
# propre, placeholder documenté, secret env non quoté, secret quoté,
# secret à suffixe multi-segments, tirets, camelCase, acronymes
# collés, acronyme+chiffres collé, longue suite de majuscules
# en temps borné, formes adverses répétées en temps borné,
# borne de nom 128 caractères, suffixe chiffres collé,
# allowlist au hash différent, allowlist obsolète, nom de
# fichier suivi, binaire suivi, fichier illisible. Les valeurs
# fictives sont construites dynamiquement pour que ce fichier
# de test ne contienne lui-même aucun motif détecté.
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../../.." && pwd)"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
pass=0; fail=0
ok() { echo "ok   $1"; pass=$((pass + 1)); }
ko() { echo "FAIL $1: $2"; fail=$((fail + 1)); }

# Extraction du heredoc du job assainissement.
if ! python3 - "$ROOT/.github/workflows/ci.yml" "$TMP/scan.py" <<'PYEOF'
import pathlib, re, sys
ci = pathlib.Path(sys.argv[1]).read_text(encoding="utf-8")
m = re.search(r"python3 - <<'PYEOF'\n(.*?)\n          PYEOF", ci, re.S)
assert m, "heredoc du scan introuvable dans ci.yml"
script = "\n".join(
    line[10:] if line.startswith("          ") else line
    for line in m.group(1).splitlines()
)
pathlib.Path(sys.argv[2]).write_text(script + "\n", encoding="utf-8")
PYEOF
then
  echo "FAIL extraction_scan"
  exit 1
fi

# Copie de l'arbre suivi (état du working tree) dans un dépôt git
# temporaire : l'allowlist épinglée y retrouve ses fixtures. Une
# seule copie réutilisée, mutations revertées entre cas.
DEPOT="$TMP/depot"
mkdir -p "$DEPOT"
python3 - "$ROOT" "$DEPOT" <<'PYEOF'
import pathlib, shutil, subprocess, sys
root, dest = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2])
files = subprocess.check_output(
    ["git", "-C", str(root), "ls-files", "-z"]).decode().split("\0")
for name in files:
    if not name:
        continue
    src, dst = root / name, dest / name
    dst.parent.mkdir(parents=True, exist_ok=True)
    if src.is_symlink():
        dst.symlink_to(src.readlink())
    else:
        shutil.copyfile(src, dst)
PYEOF
git -C "$DEPOT" init -q
git -C "$DEPOT" add -A

stage() { git -C "$DEPOT" add -A; }
run_scan() { # pose rc/out
  out=$(cd "$DEPOT" && python3 "$TMP/scan.py" 2>&1); rc=$?
}

# Valeurs fictives construites (aucun motif littéral dans ce fichier).
fake_hex=$(printf '0123456789abcdef%.0s' 1 2)
fake_40=$(printf '%s%.8s' "$fake_hex" "$fake_hex")
fake_ip=$(printf '100.%s.0.99' 64)

# 1. Dépôt propre : passe, 0 hit.
run_scan
if [[ $rc -eq 0 ]] && grep -q "0 hit" <<<"$out"; then
  ok depot_propre
else ko depot_propre "rc=$rc out=$out"; fi

# 2. Placeholders documentés : pas de faux positif.
printf 'EVE_CHAT_TOKEN=<votre-token>\nMY_TOKEN=exemple-de-token-123456\n' \
  >"$DEPOT/exemple.env"
stage; run_scan
rm "$DEPOT/exemple.env"; stage
if [[ $rc -eq 0 ]]; then ok placeholders_documentes
else ko placeholders_documentes "rc=$rc out=$out"; fi

# 3. Secret env non quoté (32 hex, préfixe _) : détecté.
printf 'EVE_CHAT_TOKEN=%s\n' "$fake_hex" >"$DEPOT/fuite.env"
stage; run_scan
rm "$DEPOT/fuite.env"; stage
if [[ $rc -ne 0 ]] && grep -q "fuite.env:1 \[secret_assignment\]" <<<"$out"; then
  ok secret_env_non_quote_detecte
else ko secret_env_non_quote_detecte "rc=$rc out=$out"; fi

# 4. Secret quoté : toujours détecté.
printf 'MY_SECRET="%s"\n' "$fake_hex" >"$DEPOT/fuite.txt"
stage; run_scan
rm "$DEPOT/fuite.txt"; stage
if [[ $rc -ne 0 ]] && grep -q "fuite.txt:1 \[secret_assignment\]" <<<"$out"; then
  ok secret_quote_detecte
else ko secret_quote_detecte "rc=$rc out=$out"; fi

# 5. Fixture allowlistée remplacée sur la même ligne par une autre
# valeur du même motif : hash différent = échec.
python3 - "$DEPOT/docs/config.example.env" "EVE_CIBLE=$fake_ip" <<'PYEOF'
import pathlib, sys
path = pathlib.Path(sys.argv[1])
lines = path.read_text(encoding="utf-8").splitlines()
lines[3] = sys.argv[2]  # ligne 4, allowlistée tailnet_ip
path.write_text("\n".join(lines) + "\n", encoding="utf-8")
PYEOF
stage; run_scan
cp "$ROOT/docs/config.example.env" "$DEPOT/docs/config.example.env"; stage
if [[ $rc -ne 0 ]] &&
   grep -q "allowlist_hash_mismatch:tailnet_ip" <<<"$out"; then
  ok allowlist_hash_different_refuse
else ko allowlist_hash_different_refuse "rc=$rc out=$out"; fi

# 6. Fixture allowlistée supprimée (motif absent) : obsolète = échec.
python3 - "$DEPOT/docs/config.example.env" <<'PYEOF'
import pathlib, sys
path = pathlib.Path(sys.argv[1])
lines = path.read_text(encoding="utf-8").splitlines()
lines[3] = "# fixture retiree"
path.write_text("\n".join(lines) + "\n", encoding="utf-8")
PYEOF
stage; run_scan
cp "$ROOT/docs/config.example.env" "$DEPOT/docs/config.example.env"; stage
if [[ $rc -ne 0 ]] &&
   grep -q "allowlist_obsolete:tailnet_ip" <<<"$out"; then
  ok allowlist_obsolete_refusee
else ko allowlist_obsolete_refusee "rc=$rc out=$out"; fi

# 7. Nom de fichier suivi porteur du motif : détecté.
printf 'note\n' >"$DEPOT/note-$fake_ip.txt"
stage; run_scan
rm "$DEPOT/note-$fake_ip.txt"; stage
if [[ $rc -ne 0 ]] && grep -q "filename:tailnet_ip" <<<"$out"; then
  ok nom_de_fichier_scanne
else ko nom_de_fichier_scanne "rc=$rc out=$out"; fi

# 8. Binaire suivi porteur d'un secret en chaîne imprimable : détecté,
# jamais sauté en silence.
FAKE_HEX="$fake_hex" python3 - "$DEPOT/blob.bin" <<'PYEOF'
import os, pathlib, sys
data = b"\x00\x01\x02EVE_CHAT_TOKEN=" + \
    os.environ["FAKE_HEX"].encode() + b"\x00\x03"
pathlib.Path(sys.argv[1]).write_bytes(data)
PYEOF
stage; run_scan
rm "$DEPOT/blob.bin"; stage
if [[ $rc -ne 0 ]] && grep -q "blob.bin \[binary:secret_assignment\]" <<<"$out"; then
  ok binaire_suivi_scanne
else ko binaire_suivi_scanne "rc=$rc out=$out"; fi

# 9. Fichier suivi illisible (symlink cassé) : échec, pas un saut.
ln -s /nonexistent-eve-cible "$DEPOT/lien.txt"
stage; run_scan
rm "$DEPOT/lien.txt"; stage
if [[ $rc -ne 0 ]] && grep -q "lien.txt \[unreadable:" <<<"$out"; then
  ok fichier_illisible_refuse
else ko fichier_illisible_refuse "rc=$rc out=$out"; fi

# 10. Suffixe multi-segments : nom env composé après le mot-clé
# (plusieurs segments _) détecté, forme non quotée. Avant le
# correctif, seul le segment adjacent au = était admis et ces
# trois noms passaient en CI verte.
printf 'AWS_SECRET_ACCESS_KEY=%s\nMY_TOKEN_VALUE_EXTRA=%s\nMY_SECRET_KEY_VALUE=%s\n' \
  "$fake_40" "$fake_hex" "$fake_hex" >"$DEPOT/fuite.env"
stage; run_scan
rm "$DEPOT/fuite.env"; stage
if [[ $rc -ne 0 ]] &&
   grep -q "fuite.env:1 \[secret_assignment\]" <<<"$out" &&
   grep -q "fuite.env:2 \[secret_assignment\]" <<<"$out" &&
   grep -q "fuite.env:3 \[secret_assignment\]" <<<"$out"; then
  ok secret_suffixe_multi_segments_detecte
else ko secret_suffixe_multi_segments_detecte "rc=$rc out=$out"; fi

# 10b. Préfixe et suffixe multi-segments, forme quotée : détecté.
printf 'A_B_TOKEN_X_Y="%s"\n' "$fake_hex" >"$DEPOT/fuite.txt"
stage; run_scan
rm "$DEPOT/fuite.txt"; stage
if [[ $rc -ne 0 ]] && grep -q "fuite.txt:1 \[secret_assignment\]" <<<"$out"; then
  ok secret_prefixe_suffixe_multi_segments_quote_detecte
else ko secret_prefixe_suffixe_multi_segments_quote_detecte "rc=$rc out=$out"; fi

# 11. Multi-segments sans faux positif : placeholder documenté
# et identifiant snake_case de code restent admis.
printf 'MY_TOKEN_VALUE_EXTRA=exemple-de-token-123456\nMY_SECRET_KEY_VALUE=identifiant_snake_case_de_code\n' \
  >"$DEPOT/exemple.env"
stage; run_scan
rm "$DEPOT/exemple.env"; stage
if [[ $rc -eq 0 ]]; then ok multi_segments_sans_faux_positif
else ko multi_segments_sans_faux_positif "rc=$rc out=$out"; fi

# 12. Tirets : nom séparé par - avant/après le mot-clé détecté,
# formes quotée JSON et env non quotée.
printf '"client-secret-value": "%s"\n"api-key-value": "%s"\nMY-TOKEN-VALUE=%s\n' \
  "$fake_hex" "$fake_hex" "$fake_hex" >"$DEPOT/fuite.txt"
stage; run_scan
rm "$DEPOT/fuite.txt"; stage
if [[ $rc -ne 0 ]] &&
   grep -q "fuite.txt:1 \[secret_assignment\]" <<<"$out" &&
   grep -q "fuite.txt:2 \[secret_assignment\]" <<<"$out" &&
   grep -q "fuite.txt:3 \[secret_assignment\]" <<<"$out"; then
  ok secret_tirets_detecte
else ko secret_tirets_detecte "rc=$rc out=$out"; fi

# 13. camelCase : frontière de casse autour du mot-clé terminal
# ou suivi d'un segment capitalisé, formes quotées et non quotée.
printf 'accessToken="%s"\nclientSecret: "%s"\nmyTokenValue="%s"\ntokenValue: "%s"\ntokenValue=%s\n' \
  "$fake_hex" "$fake_hex" "$fake_hex" "$fake_hex" "$fake_hex" \
  >"$DEPOT/fuite.txt"
stage; run_scan
rm "$DEPOT/fuite.txt"; stage
if [[ $rc -ne 0 ]] &&
   grep -q "fuite.txt:1 \[secret_assignment\]" <<<"$out" &&
   grep -q "fuite.txt:2 \[secret_assignment\]" <<<"$out" &&
   grep -q "fuite.txt:3 \[secret_assignment\]" <<<"$out" &&
   grep -q "fuite.txt:4 \[secret_assignment\]" <<<"$out" &&
   grep -q "fuite.txt:5 \[secret_assignment\]" <<<"$out"; then
  ok secret_camelcase_detecte
else ko secret_camelcase_detecte "rc=$rc out=$out"; fi

# 14. Suffixe chiffres collé au mot-clé : détecté (env, camelCase,
# et avant un segment séparé).
printf 'MY_TOKEN2=%s\naccessToken2="%s"\nMY_SECRET2_VALUE=%s\n' \
  "$fake_hex" "$fake_hex" "$fake_hex" >"$DEPOT/fuite.txt"
stage; run_scan
rm "$DEPOT/fuite.txt"; stage
if [[ $rc -ne 0 ]] &&
   grep -q "fuite.txt:1 \[secret_assignment\]" <<<"$out" &&
   grep -q "fuite.txt:2 \[secret_assignment\]" <<<"$out" &&
   grep -q "fuite.txt:3 \[secret_assignment\]" <<<"$out"; then
  ok secret_suffixe_chiffres_detecte
else ko secret_suffixe_chiffres_detecte "rc=$rc out=$out"; fi

# 15. Sans faux positif : compteur numérique (16+ chiffres),
# suffixe minuscules collé (tokenizer, secretary), placeholders
# et identifiant snake_case restent admis.
printf 'tokenCount=12345678901234567890\naccessTokenCount: 1234567890123456\nMY_TOKEN_COUNT=1234567890123456\ntokenCount="1234567890123456"\ntokenizer="%s"\nsecretary="%s"\nclient-secret-value: "exemple-de-secret-123456"\nmyTokenValue=identifiant_snake_case_de_code\ntokenValue="placeholder-token-123456"\n' \
  "$fake_hex" "$fake_hex" >"$DEPOT/exemple.txt"
stage; run_scan
rm "$DEPOT/exemple.txt"; stage
if [[ $rc -eq 0 ]]; then ok tirets_camelcase_sans_faux_positif
else ko tirets_camelcase_sans_faux_positif "rc=$rc out=$out"; fi

# 16. Acronymes collés : préfixe [A-Z]{2,} (APIToken, JWTSecret,
# DBPassword, myAPIToken, IDToken, APISecret), segment OAuth
# (OAuthToken), suffixe acronyme (accessTokenID), mot-clé en
# majuscules collé (TOKENValue, AccessTOKEN), et compositions
# (AccessTOKENValue, APITokenID, OAuthSecret, tokenID).
printf 'APIToken="%s"\nJWTSecret="%s"\nDBPassword="%s"\nmyAPIToken="%s"\nOAuthToken="%s"\nIDToken="%s"\nAPISecret="%s"\naccessTokenID="%s"\nTOKENValue="%s"\nAccessTOKEN="%s"\nAccessTOKENValue="%s"\nAPITokenID="%s"\nOAuthSecret="%s"\ntokenID="%s"\n' \
  "$fake_hex" "$fake_hex" "$fake_hex" "$fake_hex" "$fake_hex" \
  "$fake_hex" "$fake_hex" "$fake_hex" "$fake_hex" "$fake_hex" \
  "$fake_hex" "$fake_hex" "$fake_hex" "$fake_hex" \
  >"$DEPOT/fuite.txt"
stage; run_scan
rm "$DEPOT/fuite.txt"; stage
detect_ok=1
for n in $(seq 1 14); do
  grep -q "fuite.txt:$n \[secret_assignment\]" <<<"$out" || detect_ok=0
done
if [[ $rc -ne 0 && $detect_ok -eq 1 ]]; then
  ok secret_acronymes_detecte
else ko secret_acronymes_detecte "rc=$rc out=$out"; fi

# 17. Acronymes sans faux positif : suffixe minuscules collé
# (APITokenizer, APISecretary, OAuthTokenizer, TOKENizer,
# AccessTOKENizer), compteur numérique et placeholders restent
# admis (tokenizer/secretary/tokenCount déjà au cas 15).
printf 'APITokenizer="%s"\nAPISecretary="%s"\nOAuthTokenizer="%s"\nTOKENizer="%s"\nAccessTOKENizer="%s"\nAPITokenCount=1234567890123456\naccessTokenIDCount: 1234567890123456\nTOKENValue="placeholder-token-123456"\nAPIToken=exemple-de-token-123456\nOAuthToken="votre-token-123456789"\n' \
  "$fake_hex" "$fake_hex" "$fake_hex" "$fake_hex" "$fake_hex" \
  >"$DEPOT/exemple.txt"
stage; run_scan
rm "$DEPOT/exemple.txt"; stage
if [[ $rc -eq 0 ]]; then ok acronymes_sans_faux_positif
else ko acronymes_sans_faux_positif "rc=$rc out=$out"; fi

# 18. Acronyme+chiffres collé : segment [A-Z]{2,16}[0-9]{1,8}
# en préfixe (EC2Token, DB2Password, XY2Secret, myEC2Token,
# EC2AccessToken) détecté ; S3Secret et API2Token, déjà
# détectés avant, le restent.
printf 'EC2Token="%s"\nDB2Password="%s"\nXY2Secret="%s"\nmyEC2Token="%s"\nEC2AccessToken="%s"\nS3Secret="%s"\nAPI2Token="%s"\n' \
  "$fake_hex" "$fake_hex" "$fake_hex" "$fake_hex" \
  "$fake_hex" "$fake_hex" "$fake_hex" \
  >"$DEPOT/fuite.txt"
stage; run_scan
rm "$DEPOT/fuite.txt"; stage
detect_ok=1
for n in $(seq 1 7); do
  grep -q "fuite.txt:$n \[secret_assignment\]" <<<"$out" || detect_ok=0
done
if [[ $rc -ne 0 && $detect_ok -eq 1 ]]; then
  ok secret_acronyme_chiffres_detecte
else ko secret_acronyme_chiffres_detecte "rc=$rc out=$out"; fi

# 19. Acronyme+chiffres sans faux positif : suffixe minuscules
# collé (EC2Tokenizer, DB2Passwordless), compteur numérique
# et placeholder restent admis.
printf 'EC2Tokenizer="%s"\nDB2Passwordless="%s"\nEC2TokenCount=1234567890123456\nEC2Token=exemple-de-token-123456\n' \
  "$fake_hex" "$fake_hex" >"$DEPOT/exemple.txt"
stage; run_scan
rm "$DEPOT/exemple.txt"; stage
if [[ $rc -eq 0 ]]; then ok acronyme_chiffres_sans_faux_positif
else ko acronyme_chiffres_sans_faux_positif "rc=$rc out=$out"; fi

# 20. Longue suite de majuscules : 16000 majuscules collées au
# mot-clé, à un segment ou à l'affectation ne partitionnent
# plus entre deux acronymes (quadratique avant le correctif :
# ~1,85 s à 4000 majuscules, extrapolé ~30 s par ligne à
# 16000). Suite de plus de 16 majuscules non reconnue comme
# acronyme (borne) : aucun hit, scan complet borné à 10 s.
run_maj=$(printf 'A%.0s' $(seq 1 16000))
printf '%sToken="%s"\n%sAccessToken="%s"\n%s="%s"\n' \
  "$run_maj" "$fake_hex" "$run_maj" "$fake_hex" \
  "$run_maj" "$fake_hex" >"$DEPOT/longue-suite.txt"
stage
debut=$(date +%s)
run_scan
duree=$(( $(date +%s) - debut ))
rm "$DEPOT/longue-suite.txt"; stage
echo "info longue_suite_majuscules: scan complet ${duree}s"
if [[ $rc -eq 0 && $duree -lt 10 ]]; then
  ok longue_suite_majuscules_temps_borne
else
  ko longue_suite_majuscules_temps_borne "rc=$rc duree=${duree}s out=$out"
fi

# 21. Ambiguïté acronyme+chiffres éliminée sans perte de
# détection : compositions mot-clé majuscules après acronyme
# (APITOKEN2, APITOKENID2), chiffres+minuscule collée
# (API2accessToken, tokenAPI2value), acronymes+chiffres
# composés (JWTAPI2Token, ABCD2Token), bornes 16 majuscules
# / 8 chiffres atteintes, nom de 128 caractères exactement.
nom128=$(printf 'a%.0s' $(seq 1 123))
maj16=$(printf 'A%.0s' $(seq 1 16))
printf 'APITOKEN2="%s"\nAPITOKENID2="%s"\nAPI2accessToken="%s"\ntokenAPI2value="%s"\nJWTAPI2Token="%s"\nABCD2Token="%s"\nAPI12345678Token="%s"\n%s2Token="%s"\ntokenAPI123456789="%s"\n%sToken="%s"\n' \
  "$fake_hex" "$fake_hex" "$fake_hex" "$fake_hex" "$fake_hex" \
  "$fake_hex" "$fake_hex" "$maj16" "$fake_hex" "$fake_hex" \
  "$nom128" "$fake_hex" >"$DEPOT/fuite.txt"
stage; run_scan
rm "$DEPOT/fuite.txt"; stage
detect_ok=1
for n in $(seq 1 10); do
  grep -q "fuite.txt:$n \\[secret_assignment\\]" <<<"$out" || detect_ok=0
done
if [[ $rc -ne 0 && $detect_ok -eq 1 ]]; then
  ok secret_acronyme_chiffres_compositions_detecte
else
  ko secret_acronyme_chiffres_compositions_detecte "rc=$rc out=$out"
fi

# 22. Bornes documentées : nom camelCase de 129 caractères,
# suite de 17 majuscules avant chiffres et 9 chiffres avant
# le mot-clé ne sont pas reconnus (aucun hit) ; un nom à
# séparateurs plus long que 128 caractères reste détecté
# depuis un segment ultérieur (suffixe reconnu <= 128).
nom129=$(printf 'a%.0s' $(seq 1 124))
maj17=$(printf 'A%.0s' $(seq 1 17))
printf '%sToken="%s"\n%s2Token="%s"\nAPI123456789Token="%s"\n' \
  "$nom129" "$fake_hex" "$maj17" "$fake_hex" "$fake_hex" \
  >"$DEPOT/exemple.txt"
stage; run_scan
rm "$DEPOT/exemple.txt"; stage
if [[ $rc -eq 0 ]]; then ok bornes_nom_acronyme_documentees
else ko bornes_nom_acronyme_documentees "rc=$rc out=$out"; fi
sep_long=$(printf 'segment_%.0s' $(seq 1 40))
printf '%sTOKEN=%s\n' "$sep_long" "$fake_hex" >"$DEPOT/fuite.env"
stage; run_scan
rm "$DEPOT/fuite.env"; stage
if [[ $rc -ne 0 ]] &&
   grep -q "fuite.env:1 \\[secret_assignment\\]" <<<"$out"; then
  ok nom_separateurs_long_detecte_depuis_segment
else
  ko nom_separateurs_long_detecte_depuis_segment "rc=$rc out=$out"
fi

# 23. Formes adverses répétées : API2Token/ABC2Token à
# 360/720/1440 caractères + X (quartique avant le correctif :
# ~5,6 s à 720 caractères pour une seule ligne), EC2Token
# 8000 caractères, DB2Password 4000 caractères, noms longs
# à underscores/tirets. Aucun hit, scan complet borné à 10 s.
{
  for n in 40 80 160; do
    printf '%sX="%s"\n' "$(printf 'API2Token%.0s' $(seq 1 "$n"))" "$fake_hex"
    printf '%sX="%s"\n' "$(printf 'ABC2Token%.0s' $(seq 1 "$n"))" "$fake_hex"
  done
  printf '%sX="%s"\n' "$(printf 'EC2Token%.0s' $(seq 1 1000))" "$fake_hex"
  printf '%sX="%s"\n' "$(printf 'DB2Password%.0s' $(seq 1 364))" "$fake_hex"
  printf '%sX="%s"\n' "$(printf 'segment_%.0s' $(seq 1 1000))" "$fake_hex"
  printf '%sX="%s"\n' "$(printf 'segment-%.0s' $(seq 1 1000))" "$fake_hex"
  printf '%stokenx="%s"\n' "$(printf 'a_%.0s' $(seq 1 4000))" "$fake_hex"
} >"$DEPOT/adverse.txt"
stage
debut=$(date +%s)
run_scan
duree=$(( $(date +%s) - debut ))
rm "$DEPOT/adverse.txt"; stage
echo "info formes_adverses_repetees: scan complet ${duree}s"
if [[ $rc -eq 0 && $duree -lt 10 ]]; then
  ok formes_adverses_repetees_temps_borne
else
  ko formes_adverses_repetees_temps_borne "rc=$rc duree=${duree}s out=$out"
fi

echo "--- $pass ok, $fail fail"
[[ $fail -eq 0 ]]
