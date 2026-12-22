#!/usr/bin/env bash
# Tests du wrapper eve-ssh.sh — fichier de statut temporaire, sessions
# réelles vers le PC Windows cible. EVE_SSH_TARGET est obligatoire
# (aucun défaut) ; les fixtures ci-dessous sont fictives.
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
WRAPPER="$SCRIPT_DIR/../eve-ssh.sh"
if [[ -z "${EVE_SSH_TARGET:-}" ]]; then
  echo "FAIL EVE_SSH_TARGET obligatoire pour les tests (sessions réelles)" >&2
  exit 1
fi
export EVE_SSH_MACHINE="pc-test"
TMP="$(mktemp -d)"
export EVE_STATUS_SOURCE="$TMP/status-source.json"
fails=0

seed() {
  cat > "$EVE_STATUS_SOURCE" <<'EOF'
{"agents": [{"name": "Worker Test", "task": "worker de test", "status": "running", "started_at": "2026-12-21T00:40:00+01:00", "progress": ""}], "tasks": []}
EOF
}

check() { # check <description> <python expr sur data>
  if python3 - "$EVE_STATUS_SOURCE" "$2" <<'PYEOF'
import json, sys
data = json.load(open(sys.argv[1], encoding="utf-8"))
ssh = [a for a in data["agents"] if a.get("kind") == "ssh"]
assert eval(sys.argv[2]), f"assertion fausse : {sys.argv[2]}"
PYEOF
  then echo "OK   $1"; else echo "FAIL $1"; fails=$((fails+1)); fi
}

seed
# 1. Session simple
"$WRAPPER" "hostname" >/dev/null 2>&1
rc=$?
if [[ $rc -eq 0 ]]; then echo "OK   exit 0 propagé"; else echo "FAIL exit 0"; fails=$((fails+1)); fi
check "session simple done exit 0" "len(ssh)==1 and ssh[0]['status']=='done' and ssh[0]['exit_code']==0 and 'duration_s' in ssh[0]"
check "parent absent sans EVE_WORKER_NAME" "'parent' not in ssh[0]"
check "machine enregistrée" "ssh[0].get('machine')=='pc-test'"

# 2. Échec exit 3 (PowerShell et natif)
"$WRAPPER" "exit 3" >/dev/null 2>&1
rc=$?
if [[ $rc -eq 3 ]]; then echo "OK   exit 3 propagé"; else echo "FAIL exit 3"; fails=$((fails+1)); fi
check "session failed code 3" "any(a['status']=='failed' and a['exit_code']==3 for a in ssh)"
"$WRAPPER" "cmd /c exit 7" >/dev/null 2>&1
rc=$?
if [[ $rc -eq 7 ]]; then echo "OK   exit natif 7 propagé"; else echo "FAIL exit natif 7"; fails=$((fails+1)); fi
check "code natif enregistré" "any(a['status']=='failed' and a['exit_code']==7 for a in ssh)"
"$WRAPPER" "cmd /c exit 7; Write-Output ok" >/dev/null 2>&1
rc=$?
if [[ $rc -eq 0 ]]; then echo "OK   natif 7 puis cmdlet OK = 0"; else echo "FAIL mixte 7→OK"; fails=$((fails+1)); fi
"$WRAPPER" "cmd /c exit 7; Get-Item 'C:\introuvable-xyz'" >/dev/null 2>&1
rc=$?
if [[ $rc -eq 7 ]]; then echo "OK   natif 7 puis cmdlet KO = 7 (les deux ont échoué)"; else echo "FAIL mixte 7→KO"; fails=$((fails+1)); fi
"$WRAPPER" "cmd /c exit 0; Get-Item 'C:\introuvable-xyz'" >/dev/null 2>&1
rc=$?
if [[ $rc -eq 1 ]]; then echo "OK   natif 0 puis cmdlet KO = 1"; else echo "FAIL mixte 0→KO"; fails=$((fails+1)); fi
"$WRAPPER" "Get-Item 'C:\introuvable-xyz'; cmd /c exit 5" >/dev/null 2>&1
rc=$?
if [[ $rc -eq 5 ]]; then echo "OK   cmdlet KO puis natif 5 = 5"; else echo "FAIL mixte KO→5"; fails=$((fails+1)); fi
"$WRAPPER" "cmd /c exit 7; cmd /c exit 0; Get-Item 'C:\introuvable-xyz'" >/dev/null 2>&1
rc=$?
if [[ $rc -eq 1 ]]; then echo "OK   natif 7 puis natif 0 puis cmdlet KO = 1"; else echo "FAIL mixte 7→0→KO"; fails=$((fails+1)); fi
"$WRAPPER" "Get-Item 'C:\introuvable-xyz'" >/dev/null 2>&1
rc=$?
if [[ $rc -eq 1 ]]; then echo "OK   cmdlet seul KO = 1"; else echo "FAIL cmdlet seul"; fails=$((fails+1)); fi
"$WRAPPER" "throw 'boum'" >/dev/null 2>&1
rc=$?
if [[ $rc -eq 1 ]]; then echo "OK   erreur terminante = 1"; else echo "FAIL throw"; fails=$((fails+1)); fi
"$WRAPPER" "cmd /c exit 7; throw 'boum'" >/dev/null 2>&1
rc=$?
if [[ $rc -eq 1 ]]; then echo "OK   natif 7 puis throw = 1"; else echo "FAIL 7→throw"; fails=$((fails+1)); fi
"$WRAPPER" "hostname # commentaire terminal" >/dev/null 2>&1
rc=$?
if [[ $rc -eq 0 ]]; then echo "OK   commentaire terminal neutralisé"; else echo "FAIL commentaire"; fails=$((fails+1)); fi
"$WRAPPER" "exit" >/dev/null 2>&1
rc=$?
if [[ $rc -eq 0 ]]; then echo "OK   exit sans code = 0"; else echo "FAIL exit nu"; fails=$((fails+1)); fi
"$WRAPPER" "" >/dev/null 2>&1
rc=$?
if [[ $rc -eq 0 ]]; then echo "OK   commande vide = 0"; else echo "FAIL vide"; fails=$((fails+1)); fi

# 3. Parent présent
EVE_WORKER_NAME="Worker Test" "$WRAPPER" "hostname" >/dev/null 2>&1
check "parent enregistré" "any(a.get('parent')=='Worker Test' for a in ssh)"

# 4. Worktree/branche par env + extraction cd
EVE_SSH_WORKTREE="projet-w1" EVE_SSH_BRANCH="test-w1" "$WRAPPER" "hostname" >/dev/null 2>&1
check "puces env" "any(a.get('worktree')=='projet-w1' and a.get('branch')=='test-w1' for a in ssh)"
"$WRAPPER" "Set-Location 'C:\Users\alice\Documents\DEV\projet-w2'; hostname" >/dev/null 2>&1
check "worktree extrait du cd" "any(a.get('worktree')=='projet-w2' for a in ssh)"

# 5. Secrets expurgés (toutes les formes, par lots sous le plafond de rétention)
seed
"$WRAPPER" "Write-Output 'token=abc123secret'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'Authorization: Bearer xyz789token'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'Authorization: Basic dXNlcjpwYXNz'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'MY_TOKEN=zzz999'" >/dev/null 2>&1
"$WRAPPER" "Write-Output '-Password hunter2'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'https://user:motdepasse@exemple.fr/x'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'curl -u user:mdp123 https://exemple.fr'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'api_key clef456'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'Authorization: Token jeton789'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'code 482913'" >/dev/null 2>&1
"$WRAPPER" "Write-Output \"password='ma cle secrète'\"" >/dev/null 2>&1
"$WRAPPER" "Write-Output \"ConvertTo-SecureString 's3cr3t' -AsPlainText\"" >/dev/null 2>&1
"$WRAPPER" "Write-Output \"ConvertTo-SecureString -String 's3cr3t2' -AsPlainText -Force\"" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'https://ghp_court@github.com/x'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'passphrase=phrase42'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'client_secret valeur99'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'Authorization: Digest username=\"u\", response=\"digest123\"'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'code=482914'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'pin: 1234'" >/dev/null 2>&1
"$WRAPPER" "Write-Output '{\"password\":\"hunter3\"}'" >/dev/null 2>&1
check "secrets absents du statut (lot A)" "len(ssh)==20 and all(s not in (a.get('command') or '') and s not in (a.get('task') or '') for a in ssh for s in ['abc123secret','xyz789token','dXNlcjpwYXNz','zzz999','hunter2','motdepasse','mdp123','clef456','jeton789','482913','secrète','s3cr3t','s3cr3t2','ghp_court','phrase42','valeur99','digest123','482914','1234','hunter3'])"
seed
"$WRAPPER" "Write-Output '{\"api_key\": \"clef999\"}'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'Authorization CustomScheme jeton777'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVphYmNkZWZnaGlqa2xtbm9wcQ=='" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'secret_key=sk99secret'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'token_value=tv88secret'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'password_hash=ph77secret'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'credential=cred66secret'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'credentials: creds55secret'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'private_key=pk44secret'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'otp=654321'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'totp=765432'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'pass=pass33secret'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'DB_PASS=dbpass22'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'session=sess11secret'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'Cookie: sessionid=sess42secret'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'curl -uuser:mdp777 https://exemple.fr'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'curl --user=user:mdp888 https://exemple.fr'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'sshpass -p sshpass99 ssh hote'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'mysql -pmdp222 -e select'" >/dev/null 2>&1
"$WRAPPER" "Write-Output \"{'password': 'hunter4'}\"" >/dev/null 2>&1
check "secrets absents du statut (lot B)" "len(ssh)==20 and all(s not in (a.get('command') or '') and s not in (a.get('task') or '') for a in ssh for s in ['clef999','jeton777','QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVphYmNkZWZnaGlqa2xtbm9wcQ==','sk99secret','tv88secret','ph77secret','cred66secret','creds55secret','pk44secret','654321','765432','pass33secret','dbpass22','sess11secret','sess42secret','mdp777','mdp888','sshpass99','mdp222','hunter4'])"
seed
"$WRAPPER" "Write-Output 'password is hunter5'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'mot de passe : mdpfr66'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'code de verification : 445566'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'passphrase=correct horse battery'" >/dev/null 2>&1
"$WRAPPER" "Write-Output \"'pipe99secret' | ConvertTo-SecureString -AsPlainText\"" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'https://user:p@ss99@exemple.fr/x'" >/dev/null 2>&1
"$WRAPPER" "Write-Output '<password>xml88secret</password>'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.signature99'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'AKIAIOSFODNN7EXAMPLE'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'https://exemple.fr/reset/reset99secret'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'pin1234'" >/dev/null 2>&1
"$WRAPPER" "Write-Output \"password='a;b99secret'\"" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'Cookie: pref=dark; rememberme=cook88secret'" >/dev/null 2>&1
"$WRAPPER" "Write-Output '<accessToken>xml77secret</accessToken>'" >/dev/null 2>&1
"$WRAPPER" "Write-Output '<add key=\"ApiKey\" value=\"add66secret\"/>'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'mot de passe est mdpest88'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'code SMS : 556677'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'otp code 998877'" >/dev/null 2>&1
"$WRAPPER" "Write-Output '2fa=112233'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'cvv=987'" >/dev/null 2>&1
check "secrets absents du statut (lot C)" "len(ssh)==20 and all(s not in (a.get('command') or '') and s not in (a.get('task') or '') for a in ssh for s in ['hunter5','mdpfr66','445566','battery','pipe99secret','p@ss99','xml88secret','signature99','AKIAIOSFODNN7EXAMPLE','reset99secret','pin1234','1234','b99secret','cook88secret','xml77secret','add66secret','mdpest88','556677','998877','112233','987'])"
seed
"$WRAPPER" "Write-Output \"curl --cookie 'id=cc99secret' https://exemple.fr\"" >/dev/null 2>&1
"$WRAPPER" "Write-Output \"curl -b 'id=cb99secret' https://exemple.fr\"" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'curl -su bob:su99secret https://exemple.fr'" >/dev/null 2>&1
"$WRAPPER" "Write-Output \"[Environment]::SetEnvironmentVariable('MY_TOKEN','env88secret')\"" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'Set-Item Env:MY_TOKEN -Value env77secret'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'user:pass99secret@exemple.fr'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'https://exemple.fr/auth/token/tok66secret'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'mytoken=mt55secret'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'the password for admin is adm44secret'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'curl -b id=cb88secret https://exemple.fr'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'curl -bid=cb55secret https://exemple.fr'" >/dev/null 2>&1
"$WRAPPER" "Write-Output \"curl -sb 'id=cb77secret' https://exemple.fr\"" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'https://exemple.fr/reset-password/9f2c7a1b8e4d6f0a3c5b7d9e1f2a4b6c8d0e2f4a6b8c0d2e4f6a8b0c2d4e6f8a0b2'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'curl -subob:MotDePasse99 https://exemple.fr'" >/dev/null 2>&1
"$WRAPPER" "Write-Output \"<add key='ApiKey' value='add55secret'/>\"" >/dev/null 2>&1
"$WRAPPER" "Write-Output '<add value=\"add44secret\" key=\"ApiKey\"/>'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'user:pass88secret@192.168.1.10'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'ghr_abc123def456'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'curl -u bob:p@ss99secret https://exemple.fr'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'curl -ubob:Mot@Passe99 https://exemple.fr'" >/dev/null 2>&1
check "secrets absents du statut (lot D)" "len(ssh)==20 and all(s not in (a.get('command') or '') and s not in (a.get('task') or '') for a in ssh for s in ['cc99secret','cb99secret','su99secret','env88secret','env77secret','pass99secret','tok66secret','mt55secret','adm44secret','cb88secret','cb55secret','cb77secret','9f2c7a1b8e4d6f0a3c5b7d9e1f2a4b6c8d0e2f4a6b8c0d2e4f6a8b0c2d4e6f8a0b2','MotDePasse99','add55secret','add44secret','pass88secret','ghr_abc123def456','ss99secret','Passe99'])"
seed
"$WRAPPER" "Write-Output 'user:p@ss77secret@exemple.fr'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'https://exemple.fr/verification/7a1b8e4d6f0a3c5b7d9e1f2a4b6c8d0e2f4a6b8c0d2e4f6a8b0c2d4e6f8a0b2c4d6'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'https://exemple.fr/activate/act99secret'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'cargo test -p Secret99'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'https://exemple.fr/invitation/inv99secret'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'https://exemple.fr/authentication/5f4dcc3b5aa765d61d8327deb882cf99'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'https://exemple.fr/magiclink/ml99secret'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'https://exemple.fr/sessions/sess99secret'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'https://exemple.fr/invitation-inv77secret'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'https://exemple.fr/codes/code99secret'" >/dev/null 2>&1
"$WRAPPER" "Write-Output '100.64.10.20'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'C:\Users\alice\Documents\notes.txt'" >/dev/null 2>&1
"$WRAPPER" "Write-Output '/home/alice/projet/notes.txt'" >/dev/null 2>&1
check "secrets absents du statut (lot E)" "len(ssh)==13 and all(s not in (a.get('command') or '') and s not in (a.get('task') or '') for a in ssh for s in ['ss77secret','7a1b8e4d6f0a3c5b7d9e1f2a4b6c8d0e2f4a6b8c0d2e4f6a8b0c2d4e6f8a0b2c4d6','act99secret','Secret99','inv99secret','5f4dcc3b5aa765d61d8327deb882cf99','ml99secret','sess99secret','inv77secret','code99secret','100.64.10.20','alice'])"

# 5c. Fidélité : les commandes ordinaires restent intactes à l'affichage
# (seed : la rétention de 20 terminées purgerait sinon les premières
# sessions de fidélité, noyées sous les ~80 sessions de la section 5)
seed
"$WRAPPER" "ping -n 2 127.0.0.1" >/dev/null 2>&1
"$WRAPPER" "Get-ChildItem -Path 'C:\Users\Public' | Select-Object -First 1" >/dev/null 2>&1
"$WRAPPER" "Get-Process | Select-Object -First 1" >/dev/null 2>&1
"$WRAPPER" "Test-Path 'C:\Users\Public'" >/dev/null 2>&1
"$WRAPPER" "git -C 'C:\Users\alice\Documents\DEV\ProjetExemple' status --short" >/dev/null 2>&1
"$WRAPPER" "Get-Content C:/Users/Public/eve/server.log -Tail 5" >/dev/null 2>&1
"$WRAPPER" "cargo test -p app-exemple --offline" >/dev/null 2>&1
"$WRAPPER" "docker run -p 8080:80 --rm hello-world" >/dev/null 2>&1
"$WRAPPER" "ssh -p 2222 -o BatchMode=yes hote-inconnu hostname" >/dev/null 2>&1
"$WRAPPER" "git log --author=utilisateur-exemple -3 --oneline" >/dev/null 2>&1
"$WRAPPER" "code --version" >/dev/null 2>&1
"$WRAPPER" "git push -u origin2 main --dry-run" >/dev/null 2>&1
"$WRAPPER" "python -u -c 'print(2)'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'monkey=banana'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'session started'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'curl -b cookies.txt https://exemple.fr'" >/dev/null 2>&1
check "commandes ordinaires intactes (1/2)" "all(any((a.get('command') or '')==c for a in ssh) for c in [\"ping -n 2 127.0.0.1\",\"Get-ChildItem -Path 'C:\\\\Users\\\\Public' | Select-Object -First 1\",\"Get-Process | Select-Object -First 1\",\"Test-Path 'C:\\\\Users\\\\Public'\",\"git -C 'C:\\\\Users\\\\•••\\\\Documents\\\\DEV\\\\ProjetExemple' status --short\",\"Get-Content C:/Users/Public/eve/server.log -Tail 5\",\"cargo test -p app-exemple --offline\",\"docker run -p 8080:80 --rm hello-world\",\"ssh -p 2222 -o BatchMode=yes hote-inconnu hostname\",\"git log --author=utilisateur-exemple -3 --oneline\",\"code --version\",\"git push -u origin2 main --dry-run\",\"python -u -c 'print(2)'\",\"Write-Output 'monkey=banana'\",\"Write-Output 'session started'\",\"Write-Output 'curl -b cookies.txt https://exemple.fr'\"])"
seed
"$WRAPPER" "Get-Content 'C:/Users/alice/Documents/DEV/projet/docs/spec-exemple.md' -TotalCount 3" >/dev/null 2>&1
"$WRAPPER" "code C:/Users/Public/eve/server.log" >/dev/null 2>&1
"$WRAPPER" "cargo test -p projet2 --offline" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'code review'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'mysql -p -e select'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'docker run -p 127.0.0.1:8080:80 img'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'git clone ssh://git@github.com/utilisateur-exemple/ProjetExemple.git'" >/dev/null 2>&1
"$WRAPPER" "Write-Output '<keyboard>azerty</keyboard>'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'docker run -p 8080:80'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'docker run -p 8080:80/tcp img'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'ssh -p2222 hote'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'code C:/Users/Public/verification/notes.md'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'docker run -p8080:80 img'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'nmap -p80-443 hote'" >/dev/null 2>&1
"$WRAPPER" "Write-Output 'nmap -p 80-443,8080 hote'" >/dev/null 2>&1
check "commandes ordinaires intactes (2/2)" "all(any((a.get('command') or '')==c for a in ssh) for c in [\"Get-Content 'C:/Users/•••/Documents/DEV/projet/docs/spec-exemple.md' -TotalCount 3\",\"code C:/Users/Public/eve/server.log\",\"cargo test -p projet2 --offline\",\"Write-Output 'code review'\",\"Write-Output 'mysql -p -e select'\",\"Write-Output 'docker run -p 127.0.0.1:8080:80 img'\",\"Write-Output 'git clone ssh://git@github.com/utilisateur-exemple/ProjetExemple.git'\",\"Write-Output '<keyboard>azerty</keyboard>'\",\"Write-Output 'docker run -p 8080:80'\",\"Write-Output 'docker run -p 8080:80/tcp img'\",\"Write-Output 'ssh -p2222 hote'\",\"Write-Output 'code C:/Users/Public/verification/notes.md'\",\"Write-Output 'docker run -p8080:80 img'\",\"Write-Output 'nmap -p80-443 hote'\",\"Write-Output 'nmap -p 80-443,8080 hote'\"])"

# 5b. Commande longue : complète sous le plafond, marquée au-delà
long=$(printf 'mot %.0s' $(seq 1 150))
"$WRAPPER" "Write-Output '$long'" >/dev/null 2>&1
check "commande longue complète et égale" "any((a.get('command') or '')==\"Write-Output '$long'\" for a in ssh)"
treslong=$(printf 'mot %.0s' $(seq 1 1100))
"$WRAPPER" "Write-Output '$treslong'" >/dev/null 2>&1
check "troncature marquée au-delà de 4000" "any((a.get('command') or '').endswith('[tronquée]') for a in ssh)"

# 6. Cinq parallèles : running visibles pendant, JSON valide après
seed
for _ in 1 2 3 4 5; do "$WRAPPER" "ping -n 8 127.0.0.1" >/dev/null 2>&1 & done
sleep 3
check "running visibles pendant" "sum(1 for a in ssh if a['status']=='running')>=1"
wait
check "5 done sans corruption" "len(ssh)==5 and all(a['status']=='done' and a['exit_code']==0 for a in ssh)"

# 7. Rétention : 25 terminées (instants distincts, offsets mixtes) + 1 = 20
python3 - "$EVE_STATUS_SOURCE" <<'PYEOF'
import json, sys
data = json.load(open(sys.argv[1], encoding="utf-8"))
for i in range(25):
    # i=0 le plus ancien ; offsets alternés pour éprouver le tri par instant
    off = "+01:00" if i % 2 == 0 else "+00:00"
    heure = 23 - (i % 2)  # même instant local décalé : +00:00 23h = +01:00 00h+1j
    data["agents"].append({"name": f"SSH old {i}", "task": "x", "status": "done",
                           "started_at": f"2026-12-19T{heure:02d}:{i:02d}:00{off}",
                           "progress": "", "kind": "ssh", "ssh_id": f"old-{i}",
                           "exit_code": 0, "duration_s": 1})
json.dump(data, open(sys.argv[1], "w", encoding="utf-8"), ensure_ascii=False)
PYEOF
"$WRAPPER" "hostname" >/dev/null 2>&1
check "rétention 20 terminées" "sum(1 for a in ssh if a['status'] in ('done','failed'))==20"
check "rétention garde les plus récentes" "all(any(a.get('ssh_id')==f'old-{i}' for a in ssh) for i in range(20,25)) and not any(a.get('ssh_id')=='old-0' for a in ssh)"

# 8. JSON illisible : refus explicite, fichier intact, session non lancée
cp "$EVE_STATUS_SOURCE" "$TMP/avant.json"
echo "{cassé" > "$EVE_STATUS_SOURCE"
"$WRAPPER" "hostname" >/dev/null 2>&1
rc=$?
if [[ $rc -eq 1 ]]; then echo "OK   JSON illisible refusé (exit 1)"; else echo "FAIL JSON illisible"; fails=$((fails+1)); fi
if [[ "$(cat "$EVE_STATUS_SOURCE")" == "{cassé" ]]; then echo "OK   fichier illisible non écrasé"; else echo "FAIL écrasement"; fails=$((fails+1)); fi
cp "$TMP/avant.json" "$EVE_STATUS_SOURCE"

# 9. Interruption : le trap clôt la session en failed 130.
# TERM plutôt qu'INT : un job lancé en arrière-plan sans job control hérite
# SIGINT ignoré (limite POSIX du harnais, pas du wrapper — en premier plan,
# l'usage normal d'Eve, INT est trappé de la même façon).
"$WRAPPER" "ping -n 30 127.0.0.1" >/dev/null 2>&1 &
wpid=$!
sleep 4
kill -TERM "$wpid"
wait "$wpid" 2>/dev/null
check "interruption clôturée 130" "any(a['status']=='failed' and a['exit_code']==130 for a in ssh)"

echo "---"
if [[ $fails -eq 0 ]]; then echo "TOUS LES TESTS PASSENT"; else echo "$fails ÉCHEC(S)"; exit 1; fi
