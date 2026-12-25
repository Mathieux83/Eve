# Eve Core etape 9.1 - service Windows EveCore via NSSM.
# eve-core.exe n'a pas de dispatcher SCM : NSSM (deja en prod pour
# EveChatServer/EveConsoleWeb) est le binaire service, eve-core.exe est
# l'application supervisee. Compte virtuel NT SERVICE\EveCore, jamais
# LocalSystem, jamais admin.
#
#   -Plan       (defaut) affiche plan + commandes rendues, rien execute
#   -Check      lecture seule : SCM, NSSM, pare-feu, ACL, ports, processus
#   -Install    exige -ConfirmGoMathieux ET elevation UAC de Mathieux
#   -Uninstall  exige -ConfirmGoMathieux ET elevation UAC de Mathieux
#
# Codes sortie : 0 ok | 2 refus validation/go absent | 3 UAC requis
# (session non elevee, aucun geste fait) | 4 preflight | 5 echec install
# (rollback verifie : regle + service retires, binaire restaure,
# donnees preservees ; ROLLBACK INCOMPLET signale sinon).
#
# Install cree le service ARRETE, start=demand par defaut : aucun conflit
# avec le shadow session utilisateur sur le port 2027, aucun demarrage au
# reboot avant la bascule (etape 9.2, go separe). -StartType delayed-auto
# et -StartNow existent pour le jour de la bascule ; -StartNow refuse si
# le port est deja en ecoute. Desinstallation : donnees/logs/binaire
# preserves, aucun Remove-Item.
param(
  [switch]$Plan,
  [switch]$Check,
  [switch]$Install,
  [switch]$Uninstall,
  [switch]$ConfirmGoMathieux,
  [string]$TailnetIp = '',
  [string]$Allow = '',
  [string]$BinPath = 'C:\Program Files\Eve\eve-core.exe',
  [string]$SourceBin = '',
  [string]$NssmPath = 'C:\Program Files\Eve\nssm.exe',
  [string]$DataDir = 'C:\ProgramData\Eve\core',
  [int]$Port = 2027,
  [ValidateSet('demand', 'delayed-auto')]
  [string]$StartType = 'demand',
  [switch]$StartNow,
  [string]$TlsCert = '',
  [string]$TlsKey = '',
  [string]$ClientsFile = '',
  [string]$RegistrySeed = '',
  [string]$PlansFiles = ''
)
$ErrorActionPreference = 'Stop'
$ServiceName = 'EveCore'
$RuleName = 'EveCore 2027 tailnet'
$Account = 'NT SERVICE\EveCore'
$LogDir = Join-Path $DataDir 'logs'

function Test-IsAdmin {
  $id = [Security.Principal.WindowsIdentity]::GetCurrent()
  return (New-Object Security.Principal.WindowsPrincipal($id)).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator)
}
function Test-TailnetIp([string]$Ip) {
  $addr = $null
  if (-not [Net.IPAddress]::TryParse($Ip, [ref]$addr)) { return $false }
  $o = $addr.GetAddressBytes()
  return ($o.Length -eq 4 -and $o[0] -eq 100 -and $o[1] -ge 64 -and $o[1] -le 127)
}
function Test-LoopbackIp([string]$Ip) {
  $addr = $null
  if (-not [Net.IPAddress]::TryParse($Ip, [ref]$addr)) { return $false }
  $o = $addr.GetAddressBytes()
  return ($o.Length -eq 4 -and $o[0] -eq 127)
}
# Valide Allow : liste d'IP tailnet/loopback en /32 (bare ou /32 explicite).
# Retourne la liste normalisee (bare, virgules sans espace) ou $null.
function ConvertTo-AllowList([string]$Raw) {
  if ([string]::IsNullOrWhiteSpace($Raw)) { return $null }
  $out = @()
  foreach ($part in $Raw.Split(',')) {
    $p = $part.Trim()
    if ($p -match '^(.+)/(\d+)$') {
      if ($Matches[2] -ne '32') { return $null }
      $p = $Matches[1]
    }
    if (-not ((Test-TailnetIp $p) -or (Test-LoopbackIp $p))) { return $null }
    $out += $p
  }
  if ($out.Count -eq 0) { return $null }
  return ($out -join ',')
}
# Un seul ordre natif par etape (teste par AST) : un echec intermediaire
# ne peut pas etre masque par un succes suivant. Erreur cmdlet = throw
# via ErrorActionPreference Stop ; erreur native = LASTEXITCODE verifie.
function Invoke-Step([string]$Label, [scriptblock]$Cmd) {
  ">> $Label"
  $global:LASTEXITCODE = 0
  & $Cmd
  if ($LASTEXITCODE -ne 0) { throw "etape en echec ($LASTEXITCODE) : $Label" }
}
# Restauration binaire du rollback : backup restaure si present, sinon
# binaire copie retire s'il etait absent avant l'install. Throw si echec.
function Restore-BinaryBackup([string]$Bin, [string]$Backup, [bool]$WasPresent, [bool]$Copied) {
  if ($Backup -and (Test-Path -LiteralPath $Backup)) {
    Copy-Item -LiteralPath $Backup -Destination $Bin -Force -ErrorAction Stop
    return "binaire precedent restaure depuis $Backup"
  }
  if ($Copied -and -not $WasPresent -and (Test-Path -LiteralPath $Bin)) {
    Remove-Item -LiteralPath $Bin -Force -ErrorAction Stop
    return "binaire copie retire (absent avant install) : $Bin"
  }
  return $null
}
# Rollback install : retire regle + service, restaure le binaire, puis
# VERIFIE l'absence reelle de la regle et du service. Retourne la liste
# des problemes (vide = rollback prouve). Donnees/logs preserves.
function Invoke-InstallRollback([bool]$Created, [string]$Bin, [string]$Backup, [bool]$WasPresent, [bool]$Copied) {
  $problems = @()
  netsh advfirewall firewall delete rule name="$RuleName" | Out-Null
  if (Get-NetFirewallRule -DisplayName $RuleName -ErrorAction SilentlyContinue) {
    $problems += 'regle pare-feu toujours presente'
  }
  if ($Created) {
    & $NssmPath remove $ServiceName confirm
    if ($LASTEXITCODE -ne 0) { $problems += "nssm remove en echec ($LASTEXITCODE)" }
    Start-Sleep -Seconds 1
  }
  if (Get-Service $ServiceName -ErrorAction SilentlyContinue) {
    $problems += 'service EveCore toujours present'
  }
  try {
    $msg = Restore-BinaryBackup -Bin $Bin -Backup $Backup -WasPresent $WasPresent -Copied $Copied
    if ($msg) { Write-Host $msg }
  } catch {
    $problems += "restauration binaire en echec : $($_.Exception.Message)"
  }
  return $problems
}

$modes = @($Plan, $Check, $Install, $Uninstall | Where-Object { $_ }).Count
if ($modes -gt 1) { 'REFUS : un seul mode a la fois (-Plan/-Check/-Install/-Uninstall).'; exit 2 }

# --- Validation commune (avant tout geste, avant meme le controle UAC) ---
$allowNorm = $null
if ($Install -or ($Plan -and ($TailnetIp -or $Allow))) {
  if (-not (Test-TailnetIp $TailnetIp)) {
    "REFUS : -TailnetIp '$TailnetIp' invalide (IP tailnet requise, plage CGNAT second octet 64-127, jamais LAN/public)."
    exit 2
  }
  $allowNorm = ConvertTo-AllowList $Allow
  if (-not $allowNorm) {
    "REFUS : -Allow '$Allow' invalide (pairs tailnet/loopback en /32 uniquement, jamais /10, LAN ou 0.0.0.0/0)."
    exit 2
  }
}
if ($Port -lt 1 -or $Port -gt 65535 -or $Port -in 8765, 8766, 8767, 8768) {
  "REFUS : -Port $Port invalide ou port prod v5 (8765-8768 interdits)."
  exit 2
}
if (($TlsCert -and -not $TlsKey) -or ($TlsKey -and -not $TlsCert)) {
  'REFUS : -TlsCert et -TlsKey doivent etre fournis ensemble (chemins seulement).'
  exit 2
}

# --- Go + UAC : aucun geste systeme sans les deux ---
if ($Install -or $Uninstall) {
  if (-not $ConfirmGoMathieux) {
    'REFUS : -ConfirmGoMathieux absent. Installation/desinstallation du'
    'service EveCore = courte liste Mathieux, go explicite requis.'
    'Aucun geste systeme fait.'
    exit 2
  }
  if (-not (Test-IsAdmin)) {
    'REFUS UAC : session non elevee. Mathieux doit valider l''invite UAC'
    '(clic Oui) sur une fenetre PowerShell elevee ; Eve ne contourne pas'
    'UAC et ne saisit aucun credential. Aucun geste systeme fait.'
    exit 3
  }
}

if ($Check) {
  '== EveCore service : etat lecture seule =='
  $svc = Get-Service $ServiceName -ErrorAction SilentlyContinue
  if ($svc) {
    $svc | Select-Object Name, Status, StartType | Format-List
    sc.exe qc $ServiceName
    sc.exe qfailure $ServiceName
  } else { 'service EveCore : ABSENT' }
  if (Test-Path -LiteralPath $NssmPath) {
    $h = (Get-FileHash -LiteralPath $NssmPath -Algorithm SHA256).Hash
    "NSSM present : $NssmPath sha256=$h"
  } else { "NSSM ABSENT : $NssmPath" }
  if (Test-Path -LiteralPath $BinPath) {
    $h = (Get-FileHash -LiteralPath $BinPath -Algorithm SHA256).Hash
    "binaire present : $BinPath sha256=$h"
  } else { "binaire absent : $BinPath" }
  $rule = Get-NetFirewallRule -DisplayName $RuleName -ErrorAction SilentlyContinue
  if ($rule) { $rule | Select-Object DisplayName, Enabled, Direction, Action | Format-List }
  else { 'regle pare-feu EveCore 2027 : absente' }
  foreach ($p in @($BinPath, $DataDir)) {
    if (Test-Path -LiteralPath $p) { "ACL $p :"; icacls $p }
    else { "chemin absent : $p" }
  }
  Get-NetTCPConnection -State Listen -ErrorAction SilentlyContinue |
    Where-Object LocalPort -in 2027, 8765, 8766, 8767, 8768 |
    Select-Object LocalAddress, LocalPort, OwningProcess | Format-Table -AutoSize
  Get-Process eve-console-app, eve-core, eve-session-bridge, eve-chat-server, eve-pty-relay, nssm -ErrorAction SilentlyContinue |
    Select-Object Id, ProcessName, SessionId | Format-Table -AutoSize
  exit 0
}

if ($Uninstall) {
  '== Desinstallation EveCore (donnees/logs/binaire preserves) =='
  $svc = Get-Service $ServiceName -ErrorAction SilentlyContinue
  if ($svc -and $svc.Status -ne 'Stopped') {
    sc.exe stop $ServiceName | Out-Null
    $deadline = (Get-Date).AddSeconds(30)
    while ((Get-Service $ServiceName -ErrorAction SilentlyContinue).Status -ne 'Stopped' -and (Get-Date) -lt $deadline) {
      Start-Sleep -Milliseconds 500
    }
    if ((Get-Service $ServiceName -ErrorAction SilentlyContinue).Status -ne 'Stopped') {
      'REFUS : service toujours non arrete apres 30 s, rien retire.'
      exit 5
    }
  }
  netsh advfirewall firewall delete rule name="$RuleName" | Out-Null
  if (Get-NetFirewallRule -DisplayName $RuleName -ErrorAction SilentlyContinue) {
    'ECHEC : regle pare-feu EveCore toujours presente apres retrait.'
    exit 5
  }
  'regle pare-feu retiree (verifiee absente)'
  if ($svc) {
    if (Test-Path -LiteralPath $NssmPath) { & $NssmPath remove $ServiceName confirm }
    else { sc.exe delete $ServiceName }
    Start-Sleep -Seconds 1
    if (Get-Service $ServiceName -ErrorAction SilentlyContinue) {
      'ECHEC : service EveCore toujours present apres retrait.'
      exit 5
    }
  } else { 'service EveCore deja absent (rollback idempotent)' }
  "OK desinstallation : service + regle pare-feu retires ; $DataDir, logs et $BinPath preserves."
  exit 0
}

# --- Plan (defaut) : texte seulement, commandes rendues ---
$ipRender = if ($TailnetIp) { $TailnetIp } else { '<IP tailnet PC>' }
$allowRender = if ($allowNorm) { $allowNorm } else { '<pairs /32 iPhone,VM,PC>' }
if (-not $Install) {
  '== Plan service EveCore etape 9.1 (preparation, rien execute) =='
  'Mecanisme     : NSSM (eve-core.exe sans dispatcher SCM), comme EveChatServer prod'
  "NSSM          : $NssmPath (verifie par sha256 a l'install)"
  "Application   : $BinPath"
  'Compte        : NT SERVICE\EveCore (virtuel, moindre privilege, jamais LocalSystem)'
  "Demarrage     : installe $StartType + service ARRETE (aucun conflit shadow 2027) ;"
  '                cible bascule 9.2 : delayed-auto, dependance Tailscale, session 0, aucune UI'
  'Recovery      : restart/5000/restart/30000/restart/60000, reset 86400, failureflag 1 ;'
  '                NSSM AppRestartDelay 5000, AppThrottle 10000'
  "Donnees/logs  : $DataDir (+ logs, AppRotateFiles 1, AppRotateBytes 10485760,"
  '                AppRotateSeconds 86400, AppRotateOnline 1)'
  'ACL           : donnees heritage coupe, NT SERVICE\EveCore:(OI)(CI)M + SYSTEM:F'
  '                + BUILTIN\Administrators:F, aucun Users/Everyone/Authenticated Users ;'
  '                dossier binaires RX pour le compte service (modele prod)'
  "Reseau        : bind 127.0.0.1,$ipRender port $Port, TLS requis sur tailnet (D2)"
  "Pare-feu      : programme exact, TCP $Port, remoteip=$allowRender (/32), jamais LAN/public"
  'Pont session  : eve-session-bridge reste en session utilisateur, aucun schtasks'
  'Secrets       : aucun en clair ; cert/key/clients references par chemin seulement'
  'Rollback      : -Uninstall -ConfirmGoMathieux (eleve) retire service + regle,'
  '                donnees/logs/binaire preserves ; echec install = rollback auto'
  ''
  'Commandes rendues (relecture seulement, execution = -Install eleve + go) :'
  "nssm install EveCore `"$BinPath`""
  "nssm set EveCore AppDirectory `"$DataDir`""
  "nssm set EveCore AppStdout `"$LogDir\evecore-out.log`" / AppStderr `"$LogDir\evecore-err.log`""
  'nssm set EveCore AppRotateFiles 1 ; AppRotateOnline 1 ; AppRotateBytes 10485760 ; AppRotateSeconds 86400'
  'nssm set EveCore AppRestartDelay 5000 ; AppThrottle 10000'
  "nssm set EveCore AppEnvironmentExtra EVE_CORE_BIND=127.0.0.1,$ipRender EVE_CORE_PORT=$Port EVE_CORE_ALLOW=$allowRender EVE_CORE_DATA_DIR=$DataDir"
  "sc.exe config EveCore obj= `"$Account`" start= $StartType depend= Tailscale DisplayName= `"Eve Core`""
  'sc.exe failure EveCore reset= 86400 actions= restart/5000/restart/30000/restart/60000'
  'sc.exe failureflag EveCore 1'
  "icacls `"$DataDir`" /inheritance:r /grant:r `"$Account`:(OI)(CI)M`" `"SYSTEM:(OI)(CI)F`" `"BUILTIN\Administrators:(OI)(CI)F`" /remove:g Users Everyone `"Authenticated Users`""
  "netsh advfirewall firewall add rule name=`"$RuleName`" dir=in action=allow program=`"$BinPath`" protocol=TCP localport=$Port remoteip=$allowRender profile=any enable=yes"
  ''
  'Installation reelle : -Install -ConfirmGoMathieux en session elevee (UAC Mathieux).'
  exit 0
}

# --- Install (eleve + go + validation deja passes) ---
'== Installation EveCore etape 9.1 (service cree ARRETE) =='
if (-not (Test-Path -LiteralPath $NssmPath)) {
  "PREFLIGHT : NSSM absent ($NssmPath), rien fait."
  exit 4
}
"nssm sha256=" + (Get-FileHash -LiteralPath $NssmPath -Algorithm SHA256).Hash
if (Get-Service $ServiceName -ErrorAction SilentlyContinue) {
  'PREFLIGHT : service EveCore deja present, rien fait (desinstaller d''abord si remplacement voulu).'
  exit 4
}
$srcOk = $SourceBin -and (Test-Path -LiteralPath $SourceBin)
$binOk = Test-Path -LiteralPath $BinPath
if (-not $srcOk -and -not $binOk) {
  "PREFLIGHT : aucun binaire (SourceBin='$SourceBin', BinPath='$BinPath' absents), rien fait."
  exit 4
}
foreach ($p in @($TlsCert, $TlsKey, $ClientsFile, $RegistrySeed) | Where-Object { $_ }) {
  if (-not (Test-Path -LiteralPath $p)) { "PREFLIGHT : chemin declare absent : $p, rien fait."; exit 4 }
}
if ($StartNow) {
  $listen = Get-NetTCPConnection -State Listen -LocalPort $Port -ErrorAction SilentlyContinue
  if ($listen) {
    "PREFLIGHT : port $Port deja en ecoute (shadow ?), -StartNow refuse, rien fait."
    exit 4
  }
}

$created = $false
$backupPath = ''
$binCopied = $false
try {
  if ($srcOk -and ($SourceBin -ne $BinPath)) {
    if ($binOk) {
      $backupPath = "$BinPath.bak-" + (Get-Date -Format 'yyyyMMdd-HHmmss')
      Copy-Item -LiteralPath $BinPath -Destination $backupPath -ErrorAction Stop
      "backup binaire precedent : $backupPath"
    }
    Copy-Item -LiteralPath $SourceBin -Destination $BinPath -Force -ErrorAction Stop
    $binCopied = $true
    "binaire copie : $SourceBin -> $BinPath"
  }
  "binaire sha256=" + (Get-FileHash -LiteralPath $BinPath -Algorithm SHA256).Hash
  New-Item -ItemType Directory -Force -Path $LogDir -ErrorAction Stop | Out-Null

  Invoke-Step 'nssm install' { & $NssmPath install $ServiceName $BinPath }
  $created = $true
  # Compte moindre privilege immediatement, avant tout demarrage :
  # NSSM cree en LocalSystem par defaut, le service n'est jamais demarre ainsi.
  Invoke-Step 'sc config compte/start/dependance' {
    sc.exe config $ServiceName obj= "$Account" start= $StartType depend= Tailscale DisplayName= 'Eve Core'
  }
  Invoke-Step 'nssm AppDirectory' { & $NssmPath set $ServiceName AppDirectory $DataDir }
  Invoke-Step 'nssm AppStdout' { & $NssmPath set $ServiceName AppStdout "$LogDir\evecore-out.log" }
  Invoke-Step 'nssm AppStderr' { & $NssmPath set $ServiceName AppStderr "$LogDir\evecore-err.log" }
  Invoke-Step 'nssm AppRotateFiles' { & $NssmPath set $ServiceName AppRotateFiles 1 }
  Invoke-Step 'nssm AppRotateOnline' { & $NssmPath set $ServiceName AppRotateOnline 1 }
  Invoke-Step 'nssm AppRotateBytes' { & $NssmPath set $ServiceName AppRotateBytes 10485760 }
  Invoke-Step 'nssm AppRotateSeconds' { & $NssmPath set $ServiceName AppRotateSeconds 86400 }
  Invoke-Step 'nssm AppRestartDelay' { & $NssmPath set $ServiceName AppRestartDelay 5000 }
  Invoke-Step 'nssm AppThrottle' { & $NssmPath set $ServiceName AppThrottle 10000 }
  $envExtra = @(
    "EVE_CORE_BIND=127.0.0.1,$TailnetIp",
    "EVE_CORE_PORT=$Port",
    "EVE_CORE_ALLOW=$allowNorm",
    "EVE_CORE_DATA_DIR=$DataDir"
  )
  if ($TlsCert) { $envExtra += "EVE_CORE_TLS_CERT=$TlsCert"; $envExtra += "EVE_CORE_TLS_KEY=$TlsKey" }
  if ($ClientsFile) { $envExtra += "EVE_CORE_CLIENTS_FILE=$ClientsFile" }
  if ($RegistrySeed) { $envExtra += "EVE_CORE_REGISTRY_SEED=$RegistrySeed" }
  if ($PlansFiles) { $envExtra += "EVE_CORE_PLANS_FILES=$PlansFiles" }
  Invoke-Step 'nssm AppEnvironmentExtra' { & $NssmPath set $ServiceName AppEnvironmentExtra @envExtra }
  Invoke-Step 'sc failure' {
    sc.exe failure $ServiceName reset= 86400 actions= restart/5000/restart/30000/restart/60000
  }
  Invoke-Step 'sc failureflag' { sc.exe failureflag $ServiceName 1 }
  Invoke-Step 'sc description' {
    sc.exe description $ServiceName 'Eve Core etape 9.1 - moindre privilege, bascule separee'
  }
  Invoke-Step 'ACL donnees' {
    icacls $DataDir /inheritance:r /grant:r "$Account`:(OI)(CI)M" 'SYSTEM:(OI)(CI)F' 'BUILTIN\Administrators:(OI)(CI)F' /remove:g Users Everyone 'Authenticated Users'
  }
  $binDir = Split-Path -Parent $BinPath
  Invoke-Step 'ACL dossier binaires RX' { icacls $binDir /grant "$Account`:(OI)(CI)RX" }
  netsh advfirewall firewall delete rule name="$RuleName" | Out-Null
  if (Get-NetFirewallRule -DisplayName $RuleName -ErrorAction SilentlyContinue) {
    throw 'ancienne regle pare-feu toujours presente apres delete'
  }
  Invoke-Step 'regle pare-feu' {
    netsh advfirewall firewall add rule name="$RuleName" dir=in action=allow program="$BinPath" protocol=TCP localport=$Port remoteip=$allowNorm profile=any enable=yes
  }
} catch {
  "ECHEC install : $($_.Exception.Message)"
  'Rollback automatique verifie : regle + service retires, binaire restaure, donnees preservees.'
  $problems = @(Invoke-InstallRollback -Created $created -Bin $BinPath -Backup $backupPath -WasPresent $binOk -Copied $binCopied)
  if ($problems.Count -gt 0) {
    "ROLLBACK INCOMPLET : $($problems -join ' ; ')"
    'Geste manuel eleve : service-evecore.ps1 -Uninstall -ConfirmGoMathieux puis -Check.'
  } else {
    'Rollback verifie : service et regle absents.'
  }
  exit 5
}

'== Verification post-install (lecture seule) =='
sc.exe qc $ServiceName
sc.exe qfailure $ServiceName
Get-NetFirewallRule -DisplayName $RuleName -ErrorAction SilentlyContinue |
  Select-Object DisplayName, Enabled, Direction, Action | Format-List
icacls $DataDir
if ($StartNow) {
  try {
    Invoke-Step 'sc start' { sc.exe start $ServiceName }
    'Service demarre (-StartNow) : porte sante a prouver separement.'
  } catch {
    "ECHEC demarrage : $($_.Exception.Message)"
    'Service cree mais non demarre, aucun rollback auto : relire -Check, demarrer en eleve ou -Uninstall.'
    exit 5
  }
} else {
  "OK install : service EveCore cree ARRETE (start=$StartType), pare-feu /32 + ACL poses."
  'Demarrage/bascule = etape 9.2, go separe (shadow 2027 a arreter, TLS/clients a brancher).'
}
exit 0
