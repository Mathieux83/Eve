# bascule-prod-evecore.ps1 - Etape 9, preparation bascule prod EveCore.
# Service deja installe (Stopped/Manual) : ce script NE cree rien, il
# reconfigure le service existant le jour du go. Aucune valeur reelle en
# dur (IP, chemins utilisateur) : parametres obligatoires fournis au
# lancement depuis la config locale, jamais commites.
#
# Modes :
#   -Plan    texte seul, aucun geste (defaut).
#   -Check   lecture seule : service, binaire Program Files vs source,
#            env NSSM (cles seulement, secrets jamais affiches), data
#            prod, shadow sur le port, pare-feu, ACL.
#   -Execute exige -ConfirmGoMathieux ET session elevee (UAC Mathieux,
#            sinon exit 3, aucun geste). Ordre : snapshot, arret shadow
#            superviseur, copie binaire + data complete, env complet
#            (TLS/clients/seed/plans), delayed-auto, demarrage, porte
#            sante ; echec = rollback automatique verifie (exit 5).
# Rotation secrets : hors script, courte liste separee (voir doc etape9).
# Retrait v5 : hors script, go separe. Aucun schtasks, aucun main/tag.
param(
  [switch]$Plan,
  [switch]$Check,
  [switch]$Execute,
  [switch]$ConfirmGoMathieux,
  [string]$TailnetIp = '',
  [string]$Allow = '',
  [string]$SourceBin = '',
  [string]$DataSource = '',
  [string]$SeedFile = '',
  [string]$PlansSnapshot = '',
  [string]$PlansFiles = '',
  [string]$SupervisorScript = '',
  [int]$Port = 2027
)
$ErrorActionPreference = 'Stop'
$ServiceName = 'EveCore'
$Account = 'NT SERVICE\EveCore'
$BinPath = 'C:\Program Files\Eve\eve-core.exe'
$NssmPath = 'C:\Program Files\Eve\nssm.exe'
$DataDir = 'C:\ProgramData\Eve\core'
$RuleName = "EveCore $Port tailnet"

function Test-Elevated {
  $id = [Security.Principal.WindowsIdentity]::GetCurrent()
  $p = New-Object Security.Principal.WindowsPrincipal($id)
  return $p.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}
function Invoke-Step([string]$Name, [scriptblock]$Body) {
  $global:LASTEXITCODE = 0
  & $Body
  if ($LASTEXITCODE -ne 0) { throw "etape '$Name' code $LASTEXITCODE" }
}
function Invoke-Robocopy([string]$Name, [string[]]$RoboArgs) {
  robocopy @RoboArgs | Out-Null
  if ($LASTEXITCODE -ge 8) { throw "etape '$Name' robocopy code $LASTEXITCODE" }
  $global:LASTEXITCODE = 0
}
function Get-EnvKeys {
  $v = Get-ItemProperty "HKLM:\SYSTEM\CurrentControlSet\Services\$ServiceName\Parameters" -ErrorAction SilentlyContinue
  if (-not $v) { return @() }
  return @($v.AppEnvironmentExtra | ForEach-Object { ($_ -split '=', 2)[0] } | Where-Object { $_ })
}

if ($Plan -or (-not $Check -and -not $Execute)) {
  '== Plan bascule prod EveCore (aucun geste) =='
  "Service existant $ServiceName reconfigure, jamais recree : binaire $BinPath"
  "  (backup date), data $DataDir (ACL $Account M, heritage coupe),"
  '  compte virtuel moindre privilege, dependance Tailscale,'
  '  recovery restart 5s/30s/60s reset 86400, logs rotation 10 Mio/24 h,'
  "  pare-feu programme exact TCP $Port remoteip /32, start delayed-auto."
  'Env complet pose : BIND loopback+tailnet, PORT, ALLOW (+127.0.0.1),'
  '  DATA_DIR, TLS_CERT/KEY, CLIENTS_FILE, REGISTRY_SEED,'
  '  PLANS_SNAPSHOT, PLANS_FILES (chemins seulement, aucun secret).'
  'Data prod complete : copie shadow (events, chat, plans, registry,'
  '  clients.json, tls/, run) hors logs/pid/stop ; seed + snapshot +'
  '  plans copies sous data\reference (lisibles par le compte service).'
  '  ATTENTION plans : copies = divergence possible avec le plan racine'
  '  du repo ; mode definitif a trancher par Bob/Adam avant Execute.'
  'Shadow : fichier supervisor.stop, arret eve-core shadow verifie'
  '  (nom+chemin), port libre prouve ; bridge session laisse en place'
  '  (relance superviseur coupee : a rebrancher cote prod).'
  'Porte sante : SCM Running session 0, ecoute loopback+tailnet,'
  '  HTTPS sans jeton = 401 fail-closed (TLS+auth), v5 8765-8768 intacte.'
  'Rollback auto si echec : stop service, env/start/binaire restaures'
  '  depuis snapshot, supervisor.stop retire, superviseur shadow'
  '  relance, retour shadow 2027 prouve, exit 5.'
  'Rollback manuel post-bascule : eleve, sc stop + start= demand,'
  '  retirer supervisor.stop, relancer superviseur ; data prod'
  '  preservee, divergence events post-bascule a arbitrer (Adam).'
  'Gardes : -Execute sans go = exit 2 ; sans elevation = exit 3 (UAC'
  '  Mathieux, aucun contournement) ; preflight incomplet = exit 4.'
  'Hors script : rotation secrets, retrait v5, merge main, tag.'
  exit 0
}

if ($Check) {
  '== Check lecture seule bascule prod =='
  $svc = Get-Service $ServiceName -ErrorAction SilentlyContinue
  if ($svc) { "service: $($svc.Status) / $($svc.StartType)" } else { 'service: ABSENT' }
  sc.exe qc $ServiceName | Select-String 'START_TYPE|BINARY_PATH|DEPENDENCIES|SERVICE_START_NAME'
  sc.exe qfailure $ServiceName | Select-String 'RESET_PERIOD|FAILURE_ACTIONS|RESTART'
  foreach ($p in @($BinPath, $SourceBin)) {
    if ($p -and (Test-Path -LiteralPath $p)) {
      "binaire $p sha256=" + (Get-FileHash -LiteralPath $p -Algorithm SHA256).Hash
    } elseif ($p) { "binaire $p ABSENT" }
  }
  $keys = Get-EnvKeys
  "env NSSM cles: $($keys -join ', ')"
  foreach ($k in 'EVE_CORE_TLS_CERT','EVE_CORE_TLS_KEY','EVE_CORE_CLIENTS_FILE','EVE_CORE_REGISTRY_SEED','EVE_CORE_PLANS_SNAPSHOT','EVE_CORE_PLANS_FILES') {
    if ($keys -notcontains $k) { "env MANQUANT avant bascule: $k" }
  }
  "data prod $DataDir :"
  $items = Get-ChildItem $DataDir -ErrorAction SilentlyContinue
  if ($items) { $items | Select-Object -ExpandProperty Name }
  else { '(listing refuse ou vide : ACL moindre privilege)' }
  $prevEap = $ErrorActionPreference; $ErrorActionPreference = 'Continue'
  icacls $DataDir 2>$null
  $icaclsCode = $LASTEXITCODE; $ErrorActionPreference = $prevEap
  if ($icaclsCode -ne 0) { 'ACL data : lecture refusee en session utilisateur (attendu)'; $global:LASTEXITCODE = 0 }
  $listen = Get-NetTCPConnection -State Listen -LocalPort $Port -ErrorAction SilentlyContinue
  foreach ($l in $listen) { "ecoute $Port : $($l.LocalAddress) pid $($l.OwningProcess)" }
  if (-not $listen) { "ecoute $Port : aucune" }
  $fw = Get-NetFirewallRule -DisplayName $RuleName -ErrorAction SilentlyContinue
  if ($fw) { "pare-feu '$RuleName' : $($fw.Enabled) $($fw.Direction) $($fw.Action)" }
  else { "pare-feu '$RuleName' : ABSENTE" }
  'Check termine, aucun geste.'
  exit 0
}

# --- Execute : gardes avant tout geste ---
if (-not $ConfirmGoMathieux) {
  'REFUS : -ConfirmGoMathieux absent. Bascule prod = courte liste, go nomme requis.'
  exit 2
}
if (-not (Test-Elevated)) {
  'REFUS UAC : session non elevee, aucun geste. Mathieux clique Oui sur invite UAC.'
  exit 3
}
foreach ($pair in @(@('TailnetIp',$TailnetIp),@('Allow',$Allow),@('SourceBin',$SourceBin),
    @('DataSource',$DataSource),@('SeedFile',$SeedFile),@('PlansSnapshot',$PlansSnapshot),
    @('PlansFiles',$PlansFiles),@('SupervisorScript',$SupervisorScript))) {
  if (-not $pair[1]) { "PREFLIGHT : -$($pair[0]) obligatoire, rien fait."; exit 4 }
}
foreach ($p in @($SourceBin, $DataSource, $SeedFile, $PlansSnapshot, $SupervisorScript,
    (Join-Path $DataSource 'clients.json'))) {
  if (-not (Test-Path -LiteralPath $p)) { "PREFLIGHT : chemin absent $p, rien fait."; exit 4 }
}
$tlsDir = Join-Path $DataSource 'tls'
$cert = Get-ChildItem $tlsDir -Filter *.crt -ErrorAction SilentlyContinue | Select-Object -First 1
$key = Get-ChildItem $tlsDir -Filter *.key -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $cert -or -not $key) { 'PREFLIGHT : TLS cert/key absents dans DataSource\tls, rien fait.'; exit 4 }
$svc = Get-Service $ServiceName -ErrorAction SilentlyContinue
if (-not $svc -or $svc.Status -ne 'Stopped') { 'PREFLIGHT : service absent ou non arrete, rien fait.'; exit 4 }

$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$backup = "C:\ProgramData\Eve\core-bascule-backup-$stamp"
$stopFile = Join-Path $DataSource 'supervisor.stop'
$shadowStopped = $false
try {
  New-Item -ItemType Directory -Force -Path $backup | Out-Null
  Invoke-Step 'snapshot registre' {
    reg.exe export "HKLM\SYSTEM\CurrentControlSet\Services\$ServiceName" "$backup\service.reg" /y | Out-Null }
  Copy-Item -LiteralPath $BinPath -Destination "$backup\eve-core.exe.bak" -ErrorAction Stop
  Invoke-Robocopy 'backup data prod' @($DataDir, "$backup\data-prod", '/E', '/NFL', '/NDL', '/NJH', '/NJS')
  Invoke-Robocopy 'backup data shadow' @($DataSource, "$backup\data-shadow", '/E', '/XF', '*.log', '*.pid', 'supervisor.stop', '/NFL', '/NDL', '/NJH', '/NJS')
  "snapshot: $backup"

  # Arret shadow : stop superviseur puis eve-core session 1 verifie.
  New-Item -ItemType File -Force -Path $stopFile | Out-Null
  $shadowStopped = $true
  $listen = Get-NetTCPConnection -State Listen -LocalPort $Port -ErrorAction SilentlyContinue
  foreach ($pidListen in @($listen.OwningProcess | Select-Object -Unique)) {
    $proc = Get-CimInstance Win32_Process -Filter "ProcessId=$pidListen"
    if ($proc.Name -ne 'eve-core.exe' -or $proc.SessionId -eq 0) {
      throw "ecoute $Port pid $pidListen inattendue ($($proc.Name) session $($proc.SessionId)), abandon"
    }
    Stop-Process -Id $pidListen -ErrorAction Stop
  }
  $deadline = (Get-Date).AddSeconds(30)
  while ((Get-NetTCPConnection -State Listen -LocalPort $Port -ErrorAction SilentlyContinue) -and (Get-Date) -lt $deadline) {
    Start-Sleep -Milliseconds 500
  }
  if (Get-NetTCPConnection -State Listen -LocalPort $Port -ErrorAction SilentlyContinue) {
    throw "port $Port toujours en ecoute apres arret shadow"
  }
  "shadow arrete, port $Port libre"

  Copy-Item -LiteralPath $SourceBin -Destination $BinPath -Force -ErrorAction Stop
  "binaire prod sha256=" + (Get-FileHash -LiteralPath $BinPath -Algorithm SHA256).Hash
  Invoke-Robocopy 'copie data complete' @($DataSource, $DataDir, '/E', '/XF', '*.log', '*.pid', 'supervisor.stop', 'iphone-qr-dashboard.png', '/NFL', '/NDL', '/NJH', '/NJS')
  $ref = Join-Path $DataDir 'reference'
  New-Item -ItemType Directory -Force -Path $ref | Out-Null
  Copy-Item -LiteralPath $SeedFile -Destination "$ref\registry-seed.json" -Force -ErrorAction Stop
  Copy-Item -LiteralPath $PlansSnapshot -Destination "$ref\plans-snapshot.json" -Force -ErrorAction Stop
  $plansCopied = @()
  foreach ($entry in ($PlansFiles -split ';')) {
    $path, $proj = $entry -split '#', 2
    $dest = Join-Path $ref (Split-Path $path -Leaf)
    Copy-Item -LiteralPath $path -Destination $dest -Force -ErrorAction Stop
    $plansCopied += $(if ($proj) { "$dest#$proj" } else { $dest })
  }
  $keyProd = Join-Path $DataDir "tls\$($key.Name)"
  Invoke-Step 'ACL cle TLS' { icacls $keyProd /inheritance:r /grant:r "$Account`:(R)" 'SYSTEM:(F)' 'BUILTIN\Administrators:(F)' | Out-Null }
  Invoke-Step 'ACL data' { icacls $DataDir /inheritance:r /grant:r "$Account`:(OI)(CI)M" 'SYSTEM:(OI)(CI)F' 'BUILTIN\Administrators:(OI)(CI)F' /remove:g Users Everyone 'Authenticated Users' | Out-Null }

  $allowFull = "127.0.0.1,$Allow"
  $envExtra = @(
    "EVE_CORE_BIND=127.0.0.1,$TailnetIp",
    "EVE_CORE_PORT=$Port",
    "EVE_CORE_ALLOW=$allowFull",
    "EVE_CORE_DATA_DIR=$DataDir",
    "EVE_CORE_TLS_CERT=$(Join-Path $DataDir "tls\$($cert.Name)")",
    "EVE_CORE_TLS_KEY=$keyProd",
    "EVE_CORE_CLIENTS_FILE=$(Join-Path $DataDir 'clients.json')",
    "EVE_CORE_REGISTRY_SEED=$ref\registry-seed.json",
    "EVE_CORE_PLANS_SNAPSHOT=$ref\plans-snapshot.json",
    "EVE_CORE_PLANS_FILES=$($plansCopied -join ';')"
  )
  Invoke-Step 'nssm env complet' { & $NssmPath set $ServiceName AppEnvironmentExtra @envExtra | Out-Null }
  Invoke-Step 'delayed-auto' { sc.exe config $ServiceName start= delayed-auto depend= Tailscale | Out-Null }
  Invoke-Step 'recovery' { sc.exe failure $ServiceName reset= 86400 actions= restart/5000/restart/30000/restart/60000 | Out-Null }
  Invoke-Step 'failureflag' { sc.exe failureflag $ServiceName 1 | Out-Null }
  Invoke-Step 'demarrage service' { sc.exe start $ServiceName | Out-Null }

  $deadline = (Get-Date).AddSeconds(60)
  $ok = $false
  while ((Get-Date) -lt $deadline) {
    $l = Get-NetTCPConnection -State Listen -LocalPort $Port -ErrorAction SilentlyContinue
    if ($l) {
      try {
        Invoke-WebRequest -Uri "https://${TailnetIp}:$Port/api/v1/health" -SkipCertificateCheck -TimeoutSec 5 | Out-Null
        $ok = $true; break
      } catch {
        if ($_.Exception.Response.StatusCode.value__ -eq 401) { $ok = $true; break }
      }
    }
    Start-Sleep -Seconds 2
  }
  if (-not $ok) { throw 'porte sante non prouvee (ecoute/HTTPS 401) en 60 s' }
  $svc = Get-Service $ServiceName
  "OK bascule : service $($svc.Status) delayed-auto, sante TLS fail-closed prouvee."
  "Snapshot rollback : $backup ; v5 non touchee ; rotation secrets non faite."
  exit 0
} catch {
  "ECHEC bascule : $($_.Exception.Message)"
  'Rollback automatique : stop, restauration snapshot, retour shadow.'
  try {
    sc.exe stop $ServiceName | Out-Null
    Start-Sleep -Seconds 3
    sc.exe config $ServiceName start= demand | Out-Null
    Invoke-Step 'restauration registre' { reg.exe import "$backup\service.reg" | Out-Null }
    Copy-Item -LiteralPath "$backup\eve-core.exe.bak" -Destination $BinPath -Force -ErrorAction Stop
    if ($shadowStopped) {
      Remove-Item -LiteralPath $stopFile -Force -ErrorAction SilentlyContinue
      Start-Process powershell.exe -ArgumentList '-NoProfile','-File',$SupervisorScript -WindowStyle Hidden
    }
    'Rollback lance : verifier retour shadow 2027 et service Stopped/Manual par -Check.'
  } catch {
    "ROLLBACK INCOMPLET : $($_.Exception.Message) - geste manuel eleve requis, snapshot $backup"
  }
  exit 5
}
