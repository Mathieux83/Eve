# Eve Core etape 9 - service Windows EveCore : PREPARATION seulement.
# Aucune installation ici. Courte liste Mathieux : installation service
# admin, bascule production, retrait v5, merge/push main, tag, rotation
# secrets = go explicite separe, chantier dedie.
#   -Plan       (defaut) affiche le plan + commandes rendues, rien execute
#   -Check      lecture seule : SCM, pare-feu, ACL, ports, processus
#   -Install    REFUSE toujours (exit 2)
#   -Uninstall  REFUSE toujours (exit 2)
param(
  [switch]$Plan,
  [switch]$Check,
  [switch]$Install,
  [switch]$Uninstall,
  [string]$BinPath = 'C:\Program Files\Eve\eve-core.exe',
  [string]$DataDir = 'C:\ProgramData\Eve\core'
)
$ErrorActionPreference = 'Continue'

if ($Install -or $Uninstall) {
  'REFUS : installation/desinstallation du service EveCore non appliquee.'
  'Go explicite separe de Mathieux requis (courte liste : service admin,'
  'bascule production, retrait v5, rotation secrets). Shadow inchange,'
  'v5 prod intacte, aucun geste systeme fait par ce script.'
  exit 2
}

if ($Check) {
  '== EveCore service : etat lecture seule =='
  $svc = Get-Service EveCore -ErrorAction SilentlyContinue
  if ($svc) { $svc | Select-Object Name, Status, StartType | Format-List }
  else { 'service EveCore : ABSENT (attendu en shadow, etape 9 preparation)' }
  $rule = Get-NetFirewallRule -DisplayName 'EveCore 2027 tailnet' -ErrorAction SilentlyContinue
  if ($rule) { $rule | Select-Object DisplayName, Enabled, Direction, Action | Format-List }
  else { 'regle pare-feu EveCore 2027 : absente (attendue en shadow)' }
  foreach ($p in @($BinPath, $DataDir)) {
    if (Test-Path -LiteralPath $p) { "ACL $p :"; icacls $p }
    else { "chemin absent (shadow) : $p" }
  }
  Get-NetTCPConnection -State Listen -ErrorAction SilentlyContinue |
    Where-Object LocalPort -in 2027, 8765, 8766, 8767, 8768 |
    Select-Object LocalAddress, LocalPort, OwningProcess | Format-Table -AutoSize
  Get-Process eve-console-app, eve-core, eve-session-bridge, eve-chat-server, eve-pty-relay -ErrorAction SilentlyContinue |
    Select-Object Id, ProcessName, SessionId | Format-Table -AutoSize
  exit 0
}

# Defaut / -Plan : texte seulement, miroir de service::ServicePlan::eve_core()
'== Plan service EveCore (preparation, rien execute) =='
'Compte        : NT SERVICE\EveCore (virtuel, moindre privilege, jamais LocalSystem)'
'Demarrage     : delayed-auto, dependance Tailscale, session 0, aucune UI'
'Recovery      : restart 5s / 30s / 60s, reset compteur 86400s, failureflag 1'
'Donnees/logs  : C:\ProgramData\Eve\core (+ logs, rotation 10 Mio / 14 fichiers / 30 j)'
'ACL           : NT SERVICE\EveCore:(OI)(CI)M + SYSTEM:F, heritage coupe,'
'                aucun Users/Everyone/Authenticated Users'
'Reseau        : bind 127.0.0.1 + IP tailnet PC, port 2027, TLS requis sur tailnet (D2)'
'Pare-feu      : programme exact, TCP 2027, remoteip = pairs /32 documentes'
'                (iPhone, VM, PC declares par EVE_CORE_ALLOW), jamais LAN/public'
'Pont session  : eve-session-bridge reste en session utilisateur (UI, coffre'
'                interactif gh, Eve Run visible), jamais dans le service,'
'                aucun schtasks de lancement'
'Secrets       : aucun en clair (clients.json = hash, jetons fichiers ACL,'
'                cert/key TLS references par chemin, rotation = courte liste)'
''
'Commandes rendues (relecture seulement, NE PAS executer sans go separe) :'
"sc.exe create EveCore binPath= `"$BinPath`" start= delayed-auto obj= `"NT SERVICE\EveCore`" depend= Tailscale DisplayName= `"Eve Core`""
'sc.exe failure EveCore reset= 86400 actions= restart/5000/restart/30000/restart/60000'
'sc.exe failureflag EveCore 1'
"icacls `"$DataDir`" /inheritance:r /grant:r `"NT SERVICE\EveCore:(OI)(CI)M`" `"SYSTEM:(OI)(CI)F`" /remove:g Users Everyone `"Authenticated Users`""
"netsh advfirewall firewall add rule name=`"EveCore 2027 tailnet`" dir=in action=allow program=`"$BinPath`" protocol=TCP localport=2027 remoteip=<pairs /32> profile=any"
'reg add HKLM\SYSTEM\CurrentControlSet\Services\EveCore\Environment (EVE_CORE_BIND, EVE_CORE_ALLOW, EVE_CORE_DATA_DIR, EVE_CORE_TLS_CERT/KEY par chemin)'
'sc.exe start EveCore   # seulement apres porte sante shadow + go Mathieux'
''
'Desinstallation preparee : sc stop, delete regle pare-feu, sc delete,'
'donnees/logs/clients.json PRESERVES (aucun Remove-Item).'
'Installation reelle : REFUSEE ici (-Install exit 2), go separe requis.'
