# Tests service-evecore.ps1 (etape 9, Otto ID10) - aucun geste systeme :
# plan/check lecture seule, install/uninstall refuses sans go ou sans
# elevation (UAC Mathieux), validation allow /32 avant tout geste.
$ErrorActionPreference = 'Continue'
$script = Join-Path $PSScriptRoot 'service-evecore.ps1'
$fail = 0
function Check($label, $cond) {
  if ($cond) { "OK   $label" } else { "FAIL $label"; $script:fail++ }
}
function Run-Svc([string[]]$SvcArgs) {
  $out = & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $script @SvcArgs 2>&1 | Out-String
  return @{ Code = $LASTEXITCODE; Out = $out }
}
$id = [Security.Principal.WindowsIdentity]::GetCurrent()
$isAdmin = (New-Object Security.Principal.WindowsPrincipal($id)).IsInRole(
  [Security.Principal.WindowsBuiltInRole]::Administrator)

$plan = Run-Svc @('-Plan','-TailnetIp','100.108.3.3','-Allow','100.108.3.3,100.81.2.2')
Check 'plan exit 0' ($plan.Code -eq 0)
Check 'plan NSSM (binaire sans dispatcher SCM)' ($plan.Out -match 'nssm')
Check 'plan compte virtuel' ($plan.Out -match 'NT SERVICE\\EveCore')
Check 'plan jamais LocalSystem en obj' ($plan.Out -notmatch 'obj=\s*"?LocalSystem')
Check 'plan delayed-auto + recovery' (($plan.Out -match 'delayed-auto') -and ($plan.Out -match 'restart/5000'))
Check 'plan logs rotation' ($plan.Out -match 'AppRotateBytes')
Check 'plan pare-feu programme exact + remoteip /32' (($plan.Out -match 'program=') -and ($plan.Out -match 'remoteip=100\.108\.3\.3,100\.81\.2\.2'))
Check 'plan ACL owner + service' ($plan.Out -match 'icacls')
Check 'plan aucun secret affiche' ($plan.Out -notmatch 'Bearer|token_sha256|\.token\s*=')

$noGo = Run-Svc @('-Install')
Check 'install sans go refuse exit 2' ($noGo.Code -eq 2)
$noGoU = Run-Svc @('-Uninstall')
Check 'uninstall sans go refuse exit 2' ($noGoU.Code -eq 2)

$badAllow = Run-Svc @('-Install','-ConfirmGoMathieux','-TailnetIp','100.108.3.3','-Allow','100.64.0.0/10')
Check 'allow /10 refuse exit 2 avant geste' ($badAllow.Code -eq 2)
$lan = Run-Svc @('-Install','-ConfirmGoMathieux','-TailnetIp','192.168.1.10','-Allow','192.168.1.10')
Check 'bind LAN refuse exit 2' ($lan.Code -eq 2)

if (-not $isAdmin) {
  $uac = Run-Svc @('-Install','-ConfirmGoMathieux','-TailnetIp','100.108.3.3','-Allow','100.108.3.3')
  Check 'install non-eleve refuse exit 3 UAC' (($uac.Code -eq 3) -and ($uac.Out -match 'UAC'))
  $uacU = Run-Svc @('-Uninstall','-ConfirmGoMathieux')
  Check 'uninstall non-eleve refuse exit 3 UAC' (($uacU.Code -eq 3) -and ($uacU.Out -match 'UAC'))
  $svc = Get-Service EveCore -ErrorAction SilentlyContinue
  Check 'aucun service cree par les refus' ($null -eq $svc)
} else {
  'SKIP refus UAC (session deja elevee)'
}

$chk = Run-Svc @('-Check')
Check 'check exit 0 lecture seule' ($chk.Code -eq 0)
Check 'check nomme EveCore' ($chk.Out -match 'EveCore')

if ($fail -gt 0) { "RESULTAT FAIL $fail"; exit 1 }
'RESULTAT OK'
exit 0
