# Lanceur UAC etape 9.2 - A NE LANCER QUE SUR GO DE MATHIEUX.
# Ouvre UNE invite UAC (clic Oui de Mathieux), execute la coexistence
# service EveCore en config alternative isolee (loopback, port
# alternatif, data alternatif), arret propre + restauration exacte de
# la config d'origine dans la meme session elevee. Shadow 2027 et prod
# v5 jamais touches. Validation -Check avant l'invite : un preflight
# impossible refuse sans invite.
param(
  [int]$AltPort = 2028,
  [int]$ObserveSeconds = 20
)
$ErrorActionPreference = 'Stop'
$script = Join-Path $PSScriptRoot 'etape9-coexistence-service.ps1'
if (-not (Test-Path -LiteralPath $script)) {
  "REFUS preflight : script coexistence absent ($script), aucune invite UAC ouverte."
  exit 4
}
$checkOut = & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $script `
  -Check -AltPort $AltPort | Out-String
$checkOut
if ($LASTEXITCODE -ne 0) {
  'REFUS validation avant UAC : aucune invite ouverte, aucun geste fait.'
  exit 2
}
"Coexistence EveCore etape 9.2 : service loopback:$AltPort + data alternatif, observation ${ObserveSeconds}s, puis arret + restauration config."
'Shadow 2027 et prod v5 intacts. Une seule invite UAC suit.'
$args = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$script`"",
  '-Run', '-ConfirmGoMathieux', '-AltPort', "$AltPort",
  '-ObserveSeconds', "$ObserveSeconds")
try {
  $p = Start-Process powershell.exe -Verb RunAs -ArgumentList $args -Wait -PassThru
  "Code sortie coexistence elevee : $($p.ExitCode)"
  if ($p.ExitCode -eq 0) { 'OK : relire avec etape9-coexistence-service.ps1 -Check (lecture seule).' }
  else { 'ECHEC : voir fenetre elevee, rollback arret+restauration tente par le script.' }
  exit $p.ExitCode
} catch {
  "Invite UAC refusee ou annulee : $($_.Exception.Message) - aucun geste fait."
  exit 3
}
