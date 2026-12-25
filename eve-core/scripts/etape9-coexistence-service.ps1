# Eve Core etape 9.2 - coexistence observee service EveCore vs shadow.
# Service installe (9.1) configure port 2027 + data prod : demarrage tel
# quel = conflit shadow 2027 + ecriture prod, INTERDIT. Ici : config
# ALTERNATIVE isolee (loopback seul, port alternatif defaut 2028, data
# alternatif ProgramData, aucun pare-feu, aucun secret), observation,
# arret propre, RESTAURATION EXACTE config NSSM d'origine (registre relu
# compare au snapshot), service rearrete, shadow/v5 inchanges verifies.
#   -Plan (defaut) texte seul | -Check lecture seule + verdict
#   -Run exige -ConfirmGoMathieux ET elevation UAC Mathieux (sinon exit 3,
#   aucun geste ; prouve 25/12 : SDDL sans RP/WP pour IU, registre HKLM
#   Parameters non inscriptible en non-admin).
# Codes : 0 ok | 2 refus go/validation | 3 UAC | 4 preflight | 5 echec+rollback.
param(
  [switch]$Plan, [switch]$Check, [switch]$Run, [switch]$ConfirmGoMathieux,
  [int]$AltPort = 2028,
  [string]$AltDataDir = 'C:\ProgramData\Eve\core-9.2-coexistence',
  [int]$ObserveSeconds = 20,
  [string]$NssmPath = 'C:\Program Files\Eve\nssm.exe'
)
$ErrorActionPreference = 'Stop'
$ServiceName = 'EveCore'; $Account = 'NT SERVICE\EveCore'
$RegKey = 'HKLM:\SYSTEM\CurrentControlSet\Services\EveCore\Parameters'
$AltLogDir = Join-Path $AltDataDir 'logs'
function Test-IsAdmin {
  $id = [Security.Principal.WindowsIdentity]::GetCurrent()
  return (New-Object Security.Principal.WindowsPrincipal($id)).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator)
}
function Invoke-Step([string]$Label, [scriptblock]$Cmd) {
  ">> $Label"; $global:LASTEXITCODE = 0; & $Cmd
  if ($LASTEXITCODE -ne 0) { throw "etape en echec ($LASTEXITCODE) : $Label" }
}
function Get-ListenerPid([int]$Port) {
  $l = Get-NetTCPConnection -State Listen -LocalPort $Port -ErrorAction SilentlyContinue |
    Select-Object -First 1
  if ($l) { return [int]$l.OwningProcess } else { return 0 }
}
function Get-ServiceState {
  $s = Get-CimInstance Win32_Service -Filter "Name='$ServiceName'" -ErrorAction SilentlyContinue
  if (-not $s) { return $null }
  return @{ State=$s.State; StartMode=$s.StartMode; StartName=$s.StartName; Pid=[int]$s.ProcessId }
}
function Get-NssmConfig {
  if (-not (Test-Path $RegKey)) { return $null }
  $p = Get-ItemProperty $RegKey
  return @{ Application=[string]$p.Application; AppDirectory=[string]$p.AppDirectory
    AppStdout=[string]$p.AppStdout; AppStderr=[string]$p.AppStderr
    Env=@($p.AppEnvironmentExtra | ForEach-Object { [string]$_ } | Where-Object { $_ -ne '' }) }
}
function Show-Config($Cfg) {
  if (-not $Cfg) { 'config NSSM : ABSENTE'; return }
  "Application=$($Cfg.Application)"; "AppDirectory=$($Cfg.AppDirectory)"
  "AppStdout=$($Cfg.AppStdout)"; "AppStderr=$($Cfg.AppStderr)"
  foreach ($line in $Cfg.Env) {
    if ($line -match '(?i)(token|secret|password|key|auth)=') { $line -replace '=.*','= <REDACTED>' }
    else { "env: $line" }
  }
}
function Test-ConfigEqual($A,$B) {
  if (-not $A -or -not $B) { return $false }
  return ($A.Application -eq $B.Application -and $A.AppDirectory -eq $B.AppDirectory -and
    $A.AppStdout -eq $B.AppStdout -and $A.AppStderr -eq $B.AppStderr -and
    (($A.Env -join "`n") -eq ($B.Env -join "`n")))
}
$modes = @($Plan,$Check,$Run | Where-Object { $_ }).Count
if ($modes -gt 1) { 'REFUS : un seul mode (-Plan/-Check/-Run).'; exit 2 }
if ($AltPort -lt 1 -or $AltPort -gt 65535 -or $AltPort -eq 2027 -or $AltPort -in 8765,8766,8767,8768) {
  "REFUS : -AltPort $AltPort invalide (2027 shadow, 8765-8768 v5 interdits)."; exit 2 }
if ($ObserveSeconds -lt 0 -or $ObserveSeconds -gt 600) { "REFUS : -ObserveSeconds hors [0,600]."; exit 2 }
if ($AltDataDir -match '(?i)^C:\\ProgramData\\Eve\\core\\?$') {
  'REFUS : -AltDataDir = data prod, isolation impossible.'; exit 2 }

if ($Check) {
  '== Etape 9.2 coexistence : lecture seule =='
  "session elevee : $(Test-IsAdmin)"
  $svc = Get-ServiceState
  if ($svc) { "service EveCore : State=$($svc.State) StartMode=$($svc.StartMode) StartName=$($svc.StartName) Pid=$($svc.Pid)" }
  else { 'service EveCore : ABSENT' }
  Show-Config (Get-NssmConfig)
  'SDDL (RP=start WP=stop ; IU/SU sans RP/WP = UAC requis) :'; sc.exe sdshow $ServiceName
  $v5 = Get-Process eve-console-app -ErrorAction SilentlyContinue | Select-Object -First 1
  "shadow 2027 pid=$(Get-ListenerPid 2027) ; alt $AltPort pid=$(Get-ListenerPid $AltPort) (0=libre) ; v5 pid=$(if($v5){$v5.Id}else{0})"
  foreach ($p in 2027,8765,8766,8767,8768) { "port $p pid=$(Get-ListenerPid $p)" }
  try { icacls 'C:\ProgramData\Eve\core' } catch { "ACL data prod illisible : $($_.Exception.Message)" }
  if (-not (Test-IsAdmin)) {
    'VERDICT : demarrage/reconfiguration IMPOSSIBLES sans UAC (SDDL + HKLM).'
    "Chemin : lancer-coexistence-evecore-uac.ps1 (un clic Oui), loopback:$AltPort + $AltDataDir, restauration exacte."
  } else { 'VERDICT : eleve, -Run -ConfirmGoMathieux possible si go Mathieux.' }
  exit 0
}
if (-not $Run) {
  '== Plan coexistence 9.2 (rien execute) =='
  'Config actuelle port 2027 + data prod : demarrage tel quel INTERDIT (conflit shadow).'
  "Alternative : EVE_CORE_BIND=127.0.0.1 EVE_CORE_PORT=$AltPort EVE_CORE_ALLOW=127.0.0.1 EVE_CORE_DATA_DIR=$AltDataDir"
  'Sequence -Run eleve+go : preflight (Stopped, alt libre, shadow+v5 pid) ; snapshot NSSM ;'
  "creation $AltDataDir+logs ACL heritage coupe ($Account M, SYSTEM/Admin F) ; nssm set alternatif ;"
  'sc start, Running + ecoute loopback session 0 ; health 200 ou 401 fail-closed ;'
  "observation ${ObserveSeconds}s shadow/v5 inchanges ; fichiers/logs service relus ; sc stop ;"
  'restauration config comparee au snapshot ; etat final = initial. Echec : finally arret+restauration, exit 5.'
  'Sans elevation : -Run refuse exit 3 (UAC Mathieux, aucun contournement).'
  exit 0
}
if (-not $ConfirmGoMathieux) { 'REFUS : -ConfirmGoMathieux absent, go explicite requis.'; exit 2 }
if (-not (Test-IsAdmin)) {
  'REFUS UAC : session non elevee, clic Oui Mathieux requis. Aucun geste fait.'; exit 3 }
if (-not (Test-Path -LiteralPath $NssmPath)) { "PREFLIGHT : NSSM absent, rien fait."; exit 4 }
$svc0 = Get-ServiceState
if (-not $svc0) { 'PREFLIGHT : service absent, rien fait.'; exit 4 }
if ($svc0.State -ne 'Stopped') { "PREFLIGHT : State=$($svc0.State), Stopped exige, rien fait."; exit 4 }
if ((Get-ListenerPid $AltPort) -ne 0) { "PREFLIGHT : port $AltPort occupe, rien fait."; exit 4 }
$shadowPid0 = Get-ListenerPid 2027
$v5proc0 = Get-Process eve-console-app -ErrorAction SilentlyContinue | Select-Object -First 1
if ($shadowPid0 -eq 0 -or -not $v5proc0) { 'PREFLIGHT : shadow/v5 absent, rien fait.'; exit 4 }
$snapshot = Get-NssmConfig
if (-not $snapshot) { 'PREFLIGHT : config NSSM illisible, rien fait.'; exit 4 }
"Preflight OK : Stopped/$($svc0.StartMode)/$($svc0.StartName), shadow pid=$shadowPid0, v5 pid=$($v5proc0.Id), $AltPort libre."
Show-Config $snapshot

$configChanged = $false; $restored = $false; $failure = $null
try {
  New-Item -ItemType Directory -Force -Path $AltLogDir -ErrorAction Stop | Out-Null
  Invoke-Step 'ACL data alternatif' {
    icacls $AltDataDir /inheritance:r /grant:r "$Account`:(OI)(CI)M" 'SYSTEM:(OI)(CI)F' 'BUILTIN\Administrators:(OI)(CI)F' /remove:g Users Everyone 'Authenticated Users' }
  Invoke-Step 'nssm AppDirectory alt' { & $NssmPath set $ServiceName AppDirectory $AltDataDir }
  $configChanged = $true
  Invoke-Step 'nssm AppStdout alt' { & $NssmPath set $ServiceName AppStdout "$AltLogDir\evecore-out.log" }
  Invoke-Step 'nssm AppStderr alt' { & $NssmPath set $ServiceName AppStderr "$AltLogDir\evecore-err.log" }
  $altEnv = @('EVE_CORE_BIND=127.0.0.1', "EVE_CORE_PORT=$AltPort",
    'EVE_CORE_ALLOW=127.0.0.1', "EVE_CORE_DATA_DIR=$AltDataDir")
  Invoke-Step 'nssm env alt' { & $NssmPath set $ServiceName AppEnvironmentExtra @altEnv }
  Invoke-Step 'sc start EveCore' { sc.exe start $ServiceName }
  $deadline = (Get-Date).AddSeconds(60); $svcRun = $null; $altPid = 0
  while ((Get-Date) -lt $deadline) {
    $svcRun = Get-ServiceState; $altPid = Get-ListenerPid $AltPort
    if ($svcRun.State -eq 'Running' -and $altPid -ne 0) { break }
    Start-Sleep -Milliseconds 500 }
  if ($svcRun.State -ne 'Running' -or $altPid -eq 0) {
    throw "non Running/ecoute absente 60s (State=$($svcRun.State) pid=$altPid)" }
  $proc = Get-CimInstance Win32_Process -Filter "ProcessId=$altPid"
  "Running : NSSM pid=$($svcRun.Pid), ecoute $AltPort pid=$altPid $($proc.Name) session=$($proc.SessionId) $($proc.ExecutablePath)"
  if ($proc.SessionId -ne 0) { throw "ecoute hors session 0 (session=$($proc.SessionId))" }
  $code = & curl.exe -s -o NUL -w '%{http_code}' -m 10 "http://127.0.0.1:$AltPort/api/v1/health"
  "Health loopback sans jeton : HTTP $code (200 ou 401/403 fail-closed attendus)"
  if ($code -notin '200','401','403') { throw "health HTTP inattendu : $code" }
  if ($ObserveSeconds -gt 0) { Start-Sleep -Seconds $ObserveSeconds }
  $shadowPid1 = Get-ListenerPid 2027
  $v5proc1 = Get-Process eve-console-app -ErrorAction SilentlyContinue | Select-Object -First 1
  "Coexistence ${ObserveSeconds}s : shadow $shadowPid0->$shadowPid1, v5 $($v5proc0.Id)->$(if($v5proc1){$v5proc1.Id}else{0}), service pid=$altPid"
  if ($shadowPid1 -ne $shadowPid0 -or -not $v5proc1 -or $v5proc1.Id -ne $v5proc0.Id) {
    throw 'shadow ou v5 modifie pendant coexistence' }
  'Fichiers crees par le service (proprietaire relu) :'
  Get-ChildItem -LiteralPath $AltDataDir -Recurse -File -ErrorAction SilentlyContinue |
    ForEach-Object { "  $($_.FullName) bytes=$($_.Length) owner=$((Get-Acl -LiteralPath $_.FullName).Owner)" }
  foreach ($log in @("$AltLogDir\evecore-out.log","$AltLogDir\evecore-err.log")) {
    if (Test-Path -LiteralPath $log) {
      "Log $log :"
      Get-Content -LiteralPath $log -Tail 15 -ErrorAction SilentlyContinue |
        Where-Object { $_ -notmatch '(?i)token|secret|password|authorization' } |
        ForEach-Object { "  $_" }
    } else { "Log absent : $log" } }
} catch { $failure = $_.Exception.Message; "ECHEC coexistence : $failure" }
finally {
  try {
    $svcNow = Get-ServiceState
    if ($svcNow -and $svcNow.State -ne 'Stopped') {
      Invoke-Step 'sc stop EveCore' { sc.exe stop $ServiceName }
      $deadline = (Get-Date).AddSeconds(30)
      while ((Get-ServiceState).State -ne 'Stopped' -and (Get-Date) -lt $deadline) {
        Start-Sleep -Milliseconds 500 } }
    if ((Get-ServiceState).State -ne 'Stopped') { throw 'service non Stopped apres 30s' }
    if ($configChanged) {
      Invoke-Step 'restauration AppDirectory' { & $NssmPath set $ServiceName AppDirectory $snapshot.AppDirectory }
      Invoke-Step 'restauration AppStdout' { & $NssmPath set $ServiceName AppStdout $snapshot.AppStdout }
      Invoke-Step 'restauration AppStderr' { & $NssmPath set $ServiceName AppStderr $snapshot.AppStderr }
      $origEnv = @($snapshot.Env)
      Invoke-Step 'restauration env' { & $NssmPath set $ServiceName AppEnvironmentExtra @origEnv } }
    $restored = Test-ConfigEqual $snapshot (Get-NssmConfig)
    "Restauration config : $(if($restored){'EXACTE (registre=snapshot)'}else{'NON EXACTE'})"
    if (-not $restored) { Show-Config (Get-NssmConfig) }
  } catch {
    "ROLLBACK INCOMPLET : $($_.Exception.Message)"
    if (-not $failure) { $failure = "rollback incomplet : $($_.Exception.Message)" } }
}
$svcEnd = Get-ServiceState; $shadowEnd = Get-ListenerPid 2027
$v5End = Get-Process eve-console-app -ErrorAction SilentlyContinue | Select-Object -First 1
"Final : service $($svcEnd.State)/$($svcEnd.StartMode) pid=$($svcEnd.Pid), alt pid=$(Get-ListenerPid $AltPort), shadow pid=$shadowEnd, v5 pid=$(if($v5End){$v5End.Id}else{0})"
if ($failure) { "RESULTAT ECHEC : $failure (restaure=$restored)"; exit 5 }
if ($svcEnd.State -ne 'Stopped' -or $shadowEnd -ne $shadowPid0 -or -not $v5End -or
    $v5End.Id -ne $v5proc0.Id -or -not $restored) { 'RESULTAT : etat final non conforme.'; exit 5 }
"RESULTAT OK : coexistence service loopback:$AltPort session0 + shadow 2027 + v5, arret propre, config restauree, data alt conserve $AltDataDir."
exit 0
