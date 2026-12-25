# Eve Run shadow etape 7 - lanceur pont session utilisateur.
# Demarre eve-session-bridge en arriere-plan (Hidden, aucune fenetre visible) dans la session interactive si
# absent (heartbeat frais = deja actif, adoption sans interruption).
# PAS un service Windows (etape 9), aucun schtasks, prod v5 intacte :
# le pont ne lit que la file shadow <data>\run-shadow, jamais
# C:\Users\Public\eve-chat. Arret propre : fichier
# run-shadow\bridge.stop. Rollback : arreter le pont + Eve Core
# shadow, v5 intacte.
param(
  [string]$DataDir = "$env:USERPROFILE\Documents\DEV\eve\work\eve-core-shadow-data",
  [string]$BridgeExe = (Join-Path (Split-Path (Split-Path $PSScriptRoot)) "eve-core\target\release\eve-session-bridge.exe")
)
$ErrorActionPreference = 'Continue'
$dir = Join-Path $DataDir 'run-shadow'
New-Item -ItemType Directory -Force -Path $dir | Out-Null
$alive = Join-Path $dir 'bridge.alive'
if (Test-Path -LiteralPath $alive) {
  $age = (Get-Date) - (Get-Item -LiteralPath $alive).LastWriteTime
  $bridgePid = (Get-Content -LiteralPath $alive -ErrorAction SilentlyContinue | Select-Object -First 1)
  if ($age.TotalSeconds -lt 3 -and $bridgePid -and (Get-Process -Id $bridgePid -ErrorAction SilentlyContinue)) {
    "pont session deja actif pid=$bridgePid (adoption, aucune interruption)"
    exit 0
  }
}
if (-not (Test-Path -LiteralPath $BridgeExe)) {
  "pont introuvable : $BridgeExe (build release requis)"
  exit 1
}
Remove-Item -LiteralPath (Join-Path $dir 'bridge.stop') -Force -ErrorAction SilentlyContinue
$log = Join-Path $dir 'bridge.log'
# Start-Process direct : herite la session interactive de l'appelant
# (Eve Run), arriere-plan sans fenetre visible, aucun focus vole. JAMAIS CIM Create
# (session 0, pont invisible et hors session utilisateur).
$proc = Start-Process -FilePath $BridgeExe -ArgumentList @('--dir', "`"$dir`"") `
  -WindowStyle Hidden -PassThru `
  -RedirectStandardOutput $log -RedirectStandardError "$log.err"
"pont lance pid=$($proc.Id) session=$($proc.SessionId), log=$log"
Start-Sleep -Seconds 2
if (Test-Path -LiteralPath $alive) {
  $bridgePid = (Get-Content -LiteralPath $alive | Select-Object -First 1)
  "heartbeat pont pid=$bridgePid file=$dir"
} else {
  "heartbeat pont absent apres 2 s, voir $log"
  exit 1
}
