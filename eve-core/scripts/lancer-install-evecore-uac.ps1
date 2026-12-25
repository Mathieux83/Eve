# Lanceur UAC etape 9.1 - A NE LANCER QUE SUR GO DE MATHIEUX.
# Ouvre UNE invite UAC (clic Oui de Mathieux), execute l'installation
# elevee, affiche le code sortie. Service cree ARRETE (start=demand),
# aucun demarrage, shadow/prod intacts. Duree typique : 30 a 60 s.
# Parametres obligatoires, aucune valeur reelle en dur dans le depot
# (assainissement) : -TailnetIp <IP tailnet PC> et
# -Allow <IP PC>,<IP VM>[,<IP iPhone>] en /32, fournis au lancement
# depuis la config locale. -SourceBin optionnel : defaut relatif au
# script (..\target\release\eve-core.exe).
# Validation complete AVANT l'invite UAC (plan lecture seule) : un
# parametre invalide ou un binaire absent refuse sans aucune invite.
param(
  [Parameter(Mandatory=$true)][string]$TailnetIp,
  [Parameter(Mandatory=$true)][string]$Allow,
  [string]$SourceBin = ''
)
$ErrorActionPreference = 'Stop'
$script = Join-Path $PSScriptRoot 'service-evecore.ps1'
if (-not (Test-Path -LiteralPath $script)) {
  "REFUS preflight : script service absent ($script), aucune invite UAC ouverte."
  exit 4
}
if (-not $SourceBin) {
  $SourceBin = Join-Path (Split-Path $PSScriptRoot -Parent) 'target\release\eve-core.exe'
}
$planOut = & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $script `
  -Plan -TailnetIp $TailnetIp -Allow $Allow | Out-String
if ($LASTEXITCODE -ne 0) {
  $planOut
  'REFUS validation avant UAC : aucune invite ouverte, aucun geste fait.'
  exit 2
}
if (-not (Test-Path -LiteralPath $SourceBin)) {
  "REFUS preflight : SourceBin absent ($SourceBin), aucune invite UAC ouverte."
  exit 4
}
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
  else { 'ECHEC : voir fenetre elevee, rollback auto verifie si install partielle.' }
  exit $p.ExitCode
} catch {
  "Invite UAC refusee ou annulee : $($_.Exception.Message) - aucun geste fait."
  exit 3
}
