# Lanceur UAC etape 9.1 - A NE LANCER QUE SUR GO DE MATHIEUX.
# Ouvre UNE invite UAC (clic Oui de Mathieux), execute l'installation
# elevee, affiche le code sortie. Service cree ARRETE (start=demand),
# aucun demarrage, shadow/prod intacts. Duree typique : 30 a 60 s.
# Allow par defaut : PC + VM en /32. Ajouter l'IP tailnet iPhone a
# -Allow avant lancement si elle doit etre autorisee des l'install.
param(
  [string]$TailnetIp = '100.108.146.3',
  [string]$Allow = '100.108.146.3,100.81.239.8',
  [string]$SourceBin = 'C:\Users\Le M.IWINDOWS\Documents\DEV\eve\worktrees\etape9-service-otto\eve-core\target\release\eve-core.exe'
)
$ErrorActionPreference = 'Continue'
$script = Join-Path $PSScriptRoot 'service-evecore.ps1'
'Installation EveCore etape 9.1 : service NSSM compte virtuel, pare-feu /32, ACL.'
'Service cree ARRETE, aucun demarrage, prod v5 et shadow intacts.'
"TailnetIp=$TailnetIp Allow=$Allow"
"SourceBin=$SourceBin"
$args = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$script`"",
  '-Install', '-ConfirmGoMathieux',
  '-TailnetIp', $TailnetIp, '-Allow', $Allow, '-SourceBin', "`"$SourceBin`"")
try {
  $p = Start-Process powershell.exe -Verb RunAs -ArgumentList $args -Wait -PassThru
  "Code sortie installation elevee : $($p.ExitCode)"
  if ($p.ExitCode -eq 0) { 'OK : relire avec service-evecore.ps1 -Check (lecture seule).' }
  else { 'ECHEC : voir fenetre elevee, rollback auto si install partielle.' }
  exit $p.ExitCode
} catch {
  "Invite UAC refusee ou annulee : $($_.Exception.Message) - aucun geste fait."
  exit 3
}
