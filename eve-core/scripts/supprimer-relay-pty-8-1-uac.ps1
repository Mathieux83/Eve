# supprimer-relay-pty-8-1-uac.ps1 - Point 8.1, retrait du relay PTY
# historique apres PTY Core prod prouve (VM + PC) et rollback relay sur
# ports alternatifs prouve, relay 8767/8768 arrete.
#
# Perimetre confirme (Bob) : exactement 2 regles pare-feu entrantes et
# le token relay du PC. Rien d'autre n'est touche (ni service, ni
# tache, ni dossier, ni Core, ni les ports 8765/8766/2027).
#   - 'Eve Console iPhone proxy 8767 (Tailscale)'  TCP 8767
#   - 'EvePtyRelay 8768 (Tailscale)'               TCP 8768
#   - C:\Users\Public\eve-chat\pty-token.txt (contenu jamais lu,
#     affiche ni journalise)
#
# Modes :
#   -Plan  lecture seule, aucun geste, aucune invite UAC (defaut).
#          Relit regles, ports, processus relay, Core et token, puis
#          affiche les actions -Apply et le verdict des gardes.
#   -Apply exige les gardes : ports 8767/8768 fermes, aucun processus
#          relay, Core vivant (service EveCore Running + port 2027 en
#          ecoute). Gardes verifiees AVANT l'invite UAC, puis
#          re-verifiees dans la session elevee. Une seule invite UAC
#          (clic Oui de Mathieux = go), journal des commandes de
#          recreation exactes relues en direct AVANT suppression,
#          suppression des 2 regles + du token, relecture preuve
#          journalisee. Idempotent : deja absent = rien a faire,
#          exit 0, aucune invite UAC.
# Rollback : les commandes New-NetFirewallRule du journal recreent les
# regles a l'identique. Le token, lui, n'est jamais journalise : un
# rollback relay regenere un nouveau token et le redistribue au relay
# et a ses clients (ancienne valeur non restaurable telle quelle).
# Codes sortie : 0 ok / rien a faire, 2 refus (parametres ou gardes),
# 3 invite UAC refusee ou annulee, 5 relecture preuve en echec.
param(
  [switch]$Plan,
  [switch]$Apply,
  [switch]$Elevated,
  [string]$JournalPath = ''
)
$ErrorActionPreference = 'Stop'

$RuleSpecs = @(
  @{ DisplayName = 'Eve Console iPhone proxy 8767 (Tailscale)'; Port = 8767 },
  @{ DisplayName = 'EvePtyRelay 8768 (Tailscale)'; Port = 8768 }
)
$TokenPath = 'C:\Users\Public\eve-chat\pty-token.txt'
$JournalDir = 'C:\Users\Public\eve-chat'
$CorePort = 2027
$ServiceName = 'EveCore'

function Test-Elevated {
  $id = [Security.Principal.WindowsIdentity]::GetCurrent()
  $principal = New-Object Security.Principal.WindowsPrincipal($id)
  return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Get-Listeners([int]$Port) {
  return @(Get-NetTCPConnection -State Listen -LocalPort $Port -ErrorAction SilentlyContinue)
}

function Get-RelayProcesses {
  return @(Get-Process -ErrorAction SilentlyContinue |
    Where-Object { $_.ProcessName -match 'pty-relay|pty_relay' })
}

function Get-State {
  $rules = @()
  foreach ($spec in $RuleSpecs) {
    $found = @(Get-NetFirewallRule -DisplayName $spec.DisplayName -ErrorAction SilentlyContinue)
    $rules += @{ Spec = $spec; Found = $found }
  }
  $service = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
  return @{
    Rules = $rules
    Listeners8767 = Get-Listeners 8767
    Listeners8768 = Get-Listeners 8768
    RelayProcesses = Get-RelayProcesses
    ServiceStatus = $(if ($service) { "$($service.Status)" } else { 'absent' })
    ListenersCore = Get-Listeners $CorePort
    TokenPresent = (Test-Path -LiteralPath $TokenPath)
  }
}

function Get-GuardFailures($State) {
  $failures = @()
  if ($State.Listeners8767.Count -gt 0) {
    $failures += "port 8767 encore en ecoute (pid $($State.Listeners8767[0].OwningProcess))"
  }
  if ($State.Listeners8768.Count -gt 0) {
    $failures += "port 8768 encore en ecoute (pid $($State.Listeners8768[0].OwningProcess))"
  }
  if ($State.RelayProcesses.Count -gt 0) {
    $failures += "processus relay encore vivant (pid $($State.RelayProcesses[0].Id))"
  }
  if ($State.ServiceStatus -ne 'Running' -or $State.ListenersCore.Count -eq 0) {
    $failures += "Core non prouve vivant (service $ServiceName=$($State.ServiceStatus), listeners $CorePort=$($State.ListenersCore.Count))"
  }
  return $failures
}

function Test-NothingToDo($State) {
  foreach ($entry in $State.Rules) {
    if ($entry.Found.Count -gt 0) { return $false }
  }
  return (-not $State.TokenPresent)
}

function Format-Quoted([string]$Value) {
  return "'" + ($Value -replace "'", "''") + "'"
}

function Format-RecreationCommand($Rule, [bool]$MaskRemote) {
  $portFilter = $Rule | Get-NetFirewallPortFilter -ErrorAction SilentlyContinue
  $addrFilter = $Rule | Get-NetFirewallAddressFilter -ErrorAction SilentlyContinue
  $remote = @($addrFilter.RemoteAddress) -join ','
  if ($MaskRemote) { $remote = '<RemoteAddress relu en direct, exact au journal -Apply>' }
  $parts = @(
    'New-NetFirewallRule'
    "-DisplayName $(Format-Quoted $Rule.DisplayName)"
    "-Direction $($Rule.Direction)"
    "-Action $($Rule.Action)"
    "-Enabled $($Rule.Enabled)"
    "-Profile $($Rule.Profile)"
    "-Protocol $($portFilter.Protocol)"
    "-LocalPort $($portFilter.LocalPort)"
    "-RemoteAddress $(Format-Quoted $remote)"
  )
  return ($parts -join ' ')
}

function Write-Journal([string]$Path, [string]$Line) {
  $stamp = Get-Date -Format 'yyyy-MM-ddTHH:mm:ssK'
  $text = "[$stamp] $Line`r`n"
  [IO.File]::AppendAllText($Path, $text, (New-Object Text.UTF8Encoding($false)))
}

function Show-State($State) {
  'Regles visees (perimetre Bob, relay historique 8767 inclus) :'
  foreach ($entry in $State.Rules) {
    if ($entry.Found.Count -eq 0) {
      " - [absente] $($entry.Spec.DisplayName) (TCP $($entry.Spec.Port))"
    }
    foreach ($rule in $entry.Found) {
      $portFilter = $rule | Get-NetFirewallPortFilter -ErrorAction SilentlyContinue
      " - [presente, Enabled=$($rule.Enabled)] $($rule.DisplayName) : $($rule.Direction)/$($rule.Action) $($portFilter.Protocol) $($portFilter.LocalPort), RemoteAddress relu en direct (masque ici, exact au journal -Apply)"
    }
  }
  if ($State.TokenPresent) {
    "Token : present, $TokenPath (contenu jamais lu ni affiche)"
  } else {
    "Token : absent, $TokenPath"
  }
  'Gardes -Apply :'
  " - ports 8767/8768 fermes : $(if ($State.Listeners8767.Count + $State.Listeners8768.Count -eq 0) { 'OK' } else { 'ECHEC' })"
  " - aucun processus relay : $(if ($State.RelayProcesses.Count -eq 0) { 'OK' } else { 'ECHEC' })"
  " - Core vivant (service $ServiceName Running + $CorePort en ecoute) : $(if ($State.ServiceStatus -eq 'Running' -and $State.ListenersCore.Count -gt 0) { 'OK' } else { 'ECHEC' }) (service=$($State.ServiceStatus), listeners $CorePort=$($State.ListenersCore.Count))"
}

if ($Plan -and $Apply) {
  'REFUS : -Plan et -Apply sont exclusifs, aucun geste fait.'
  exit 2
}
if ($Elevated -and -not $Apply) {
  'REFUS : -Elevated est interne a -Apply, aucun geste fait.'
  exit 2
}

$state = Get-State
$failures = @(Get-GuardFailures $state)
$nothingToDo = Test-NothingToDo $state

if (-not $Apply) {
  'supprimer-relay-pty-8-1-uac.ps1 - Point 8.1 - mode Plan (lecture seule, aucun geste, aucune invite UAC)'
  Show-State $state
  'Actions -Apply (apres invite UAC de Mathieux, gardes re-verifiees en eleve) :'
  " 1. journal $JournalDir\suppression-relay-pty-8-1-<horodatage>.log : commandes de recreation exactes relues en direct, avant toute suppression"
  ' 2. Remove-NetFirewallRule des 2 regles ci-dessus, par Name exact relu en direct'
  " 3. Remove-Item du token $TokenPath"
  ' 4. relecture preuve journalisee : regles absentes, token absent, ports 8767/8768 fermes, Core vivant'
  'Idempotent : deja absent = rien a faire, exit 0, aucune invite UAC.'
  if ($nothingToDo) {
    'Verdict Plan : deja supprime, rien a faire.'
    exit 0
  }
  if ($failures.Count -gt 0) {
    "Verdict Plan : REFUS -Apply tant que : $($failures -join ' ; ')"
    exit 2
  }
  'Verdict Plan : gardes OK, -Apply possible sur go de Mathieux (invite UAC).'
  exit 0
}

# -Apply : gardes d'abord, invite UAC ensuite seulement si necessaire.
if ($failures.Count -gt 0) {
  'REFUS -Apply, gardes en echec, aucun geste fait :'
  $failures | ForEach-Object { " - $_" }
  exit 2
}
if ($nothingToDo) {
  'Rien a faire : regles et token deja absents, aucune invite UAC ouverte.'
  exit 0
}
if (-not (Test-Elevated)) {
  if (-not $JournalPath) {
    $stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
    $JournalPath = Join-Path $JournalDir "suppression-relay-pty-8-1-$stamp.log"
  }
  'Gardes OK. Ouverture de UNE invite UAC (clic Oui de Mathieux = go) :'
  'suppression des 2 regles relay 8767/8768 + token, journal de recreation avant suppression.'
  "Journal : $JournalPath"
  $argList = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$PSCommandPath`"",
    '-Apply', '-Elevated', '-JournalPath', "`"$JournalPath`"")
  try {
    $process = Start-Process powershell.exe -Verb RunAs -ArgumentList $argList -Wait -PassThru
    "Code sortie session elevee : $($process.ExitCode)"
    if ($process.ExitCode -eq 0) { "OK : preuve relue et journalisee dans $JournalPath" }
    exit $process.ExitCode
  } catch {
    "Invite UAC refusee ou annulee : $($_.Exception.Message) - aucun geste fait."
    exit 3
  }
}

# Session elevee : re-verification complete avant tout geste.
if (-not $JournalPath) {
  $stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
  $JournalPath = Join-Path $JournalDir "suppression-relay-pty-8-1-$stamp.log"
}
Write-Journal $JournalPath 'Point 8.1 - suppression relay PTY 8767/8768, session elevee, gardes re-verifiees.'
$state = Get-State
$failures = @(Get-GuardFailures $state)
if ($failures.Count -gt 0) {
  Write-Journal $JournalPath "REFUS gardes en eleve, aucun geste : $($failures -join ' ; ')"
  'REFUS en session elevee, gardes en echec, aucun geste fait :'
  $failures | ForEach-Object { " - $_" }
  exit 2
}
Write-Journal $JournalPath 'Gardes OK : ports 8767/8768 fermes, aucun processus relay, Core vivant.'
Write-Journal $JournalPath 'Commandes de recreation exactes (rollback regles), relues en direct avant suppression :'
foreach ($entry in $state.Rules) {
  if ($entry.Found.Count -eq 0) {
    Write-Journal $JournalPath "# deja absente, rien a recreer depuis l'etat relu : $($entry.Spec.DisplayName) (TCP $($entry.Spec.Port))"
  }
  foreach ($rule in $entry.Found) {
    Write-Journal $JournalPath (Format-RecreationCommand $rule $false)
  }
}
Write-Journal $JournalPath "Token $TokenPath : valeur jamais journalisee ; rollback = regenerer un nouveau token et le redistribuer au relay et a ses clients."

foreach ($entry in $state.Rules) {
  foreach ($rule in $entry.Found) {
    Remove-NetFirewallRule -Name $rule.Name -ErrorAction Stop
    Write-Journal $JournalPath "Regle supprimee : $($rule.DisplayName)"
    "Regle supprimee : $($rule.DisplayName)"
  }
}
if ($state.TokenPresent) {
  Remove-Item -LiteralPath $TokenPath -Force -ErrorAction Stop
  Write-Journal $JournalPath "Token supprime : $TokenPath"
  "Token supprime : $TokenPath"
}

$after = Get-State
$proofFailures = @()
foreach ($entry in $after.Rules) {
  if ($entry.Found.Count -gt 0) { $proofFailures += "regle encore presente : $($entry.Spec.DisplayName)" }
}
if ($after.TokenPresent) { $proofFailures += 'token encore present' }
$proofFailures += @(Get-GuardFailures $after)
if ($proofFailures.Count -gt 0) {
  Write-Journal $JournalPath "RELECTURE PREUVE EN ECHEC : $($proofFailures -join ' ; ')"
  'RELECTURE PREUVE EN ECHEC :'
  $proofFailures | ForEach-Object { " - $_" }
  "Journal : $JournalPath"
  exit 5
}
Write-Journal $JournalPath 'Relecture preuve OK : 2 regles absentes, token absent, ports 8767/8768 fermes, aucun relay, Core vivant.'
'Relecture preuve OK : 2 regles absentes, token absent, ports 8767/8768 fermes, aucun relay, Core vivant.'
"Journal : $JournalPath"
exit 0
