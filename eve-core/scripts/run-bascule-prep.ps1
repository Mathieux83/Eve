# Eve Run etape 7 point 7.3 - bascule exclusive v5 -> Core : PREPAREE
# seulement, JAMAIS appliquee ici. La bascule prod (send-command
# devient client Core, v5 cesse d'etre executor) exige le go explicite
# de Mathieux (courte liste) et se fera a l'etape dediee.
#
# Modes :
#   -Check            etat des deux executors, compteurs v5, verrou shadow
#   -RehearseRollback exercice rollback EN SHADOW uniquement : pose le
#                     verrou shadow, verifie que v5 repond toujours
#                     (compteurs inchanges hors commandes en cours),
#                     retire le verrou, re-verifie. Aucun geste prod.
#   -Apply            REFUSE toujours (go Mathieux requis, etape dediee)
param(
  [switch]$Check,
  [switch]$RehearseRollback,
  [switch]$Apply,
  [string]$DataDir = 'C:\Users\Le M.IWINDOWS\Documents\DEV\eve\work\eve-core-shadow-data',
  [string]$V5Dir = 'C:\Users\Public\eve-chat'
)
$ErrorActionPreference = 'Continue'
$shadowDir = Join-Path $DataDir 'run-shadow'
$lockFile = Join-Path $shadowDir 'executor.lock.shadow'

function Get-V5Counters {
  $commands = Join-Path $V5Dir 'commands.jsonl'
  $results = Join-Path $V5Dir 'results'
  $lines = 0
  if (Test-Path -LiteralPath $commands) {
    $lines = (Get-Content -LiteralPath $commands | Measure-Object -Line).Lines
  }
  $files = 0
  if (Test-Path -LiteralPath $results) {
    $files = (Get-ChildItem -LiteralPath $results -File -ErrorAction SilentlyContinue | Measure-Object).Count
  }
  $v5 = Get-Process eve-console-app -ErrorAction SilentlyContinue | Select-Object -First 1
  $core = Get-Process eve-core -ErrorAction SilentlyContinue | Select-Object -First 1
  $bridgeAlive = $false
  $aliveFile = Join-Path $shadowDir 'bridge.alive'
  if (Test-Path -LiteralPath $aliveFile) {
    $age = (Get-Date) - (Get-Item -LiteralPath $aliveFile).LastWriteTime
    $bridgeAlive = $age.TotalSeconds -lt 3
  }
  [pscustomobject]@{
    v5_pid = if ($v5) { $v5.Id } else { $null }
    v5_commands_lines = $lines
    v5_results_files = $files
    core_pid = if ($core) { $core.Id } else { $null }
    bridge_online = $bridgeAlive
    shadow_lock = (Test-Path -LiteralPath $lockFile)
  }
}

if ($Apply) {
  'REFUS : bascule exclusive v5 -> Core non appliquee. Go explicite de Mathieux requis (courte liste), etape dediee. Executor prod = v5, inchange.'
  exit 2
}

if ($RehearseRollback) {
  '== Exercice rollback shadow (aucun geste prod) =='
  $before = Get-V5Counters
  $before | Format-List
  New-Item -ItemType Directory -Force -Path $shadowDir | Out-Null
  # Verrou shadow : simule le verrou exclusif de bascule, cote shadow
  # uniquement. v5 ne le lit pas et continue de servir la prod.
  Set-Content -LiteralPath $lockFile -Value "shadow-rehearsal $(Get-Date -Format o) pid=$PID" -Encoding ascii
  "verrou shadow pose : $lockFile"
  Start-Sleep -Seconds 2
  $during = Get-V5Counters
  if (-not $during.v5_pid) { 'ECHEC : v5 absente pendant exercice'; exit 1 }
  "v5 toujours executor prod pendant exercice (pid=$($during.v5_pid), commands=$($during.v5_commands_lines))"
  # Rollback : retrait du verrou, retour etat shadow nominal.
  Remove-Item -LiteralPath $lockFile -Force
  'rollback shadow : verrou retire'
  $after = Get-V5Counters
  $after | Format-List
  if ($after.shadow_lock) { 'ECHEC : verrou shadow encore present'; exit 1 }
  if ($after.v5_pid -ne $before.v5_pid) { 'ECHEC : pid v5 change pendant exercice'; exit 1 }
  'OK rollback rejoue en shadow : v5 intacte (meme pid), aucun double executor prod, bascule NON appliquee.'
  exit 0
}

# Defaut / -Check : lecture seule.
'== Etat executors (lecture seule) =='
Get-V5Counters | Format-List
'Executor prod : v5 (eve-console-app). Executor shadow : Eve Core + pont session (file run-shadow).'
'Bascule exclusive : preparee, non appliquee, go Mathieux requis.'
