# Tests etape 9.2 coexistence service (Otto ID10) - aucun geste systeme :
# plan/check lecture seule, refus port shadow/v5/data prod, refus go et
# refus UAC non-eleve. Le -Run eleve n'est jamais lance ici.
$ErrorActionPreference = 'Continue'
$script = Join-Path $PSScriptRoot 'etape9-coexistence-service.ps1'
$launcher = Join-Path $PSScriptRoot 'lancer-coexistence-evecore-uac.ps1'
$fail = 0; $count = 0
function Check($label, $cond) {
  $script:count++
  if ($cond) { "OK   $label" } else { "FAIL $label"; $script:fail++ }
}
function Run-Coex([string[]]$CoexArgs) {
  $out = & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $script @CoexArgs 2>&1 | Out-String
  return @{ Code = $LASTEXITCODE; Out = $out }
}
$id = [Security.Principal.WindowsIdentity]::GetCurrent()
$isAdmin = (New-Object Security.Principal.WindowsPrincipal($id)).IsInRole(
  [Security.Principal.WindowsBuiltInRole]::Administrator)
$svcBefore = Get-CimInstance Win32_Service -Filter "Name='EveCore'" -ErrorAction SilentlyContinue
$plan = Run-Coex @('-Plan')
Check 'plan exit 0' ($plan.Code -eq 0)
Check 'plan interdit demarrage tel quel 2027' ($plan.Out -match 'INTERDIT')
Check 'plan config alternative loopback' ($plan.Out -match 'EVE_CORE_BIND=127\.0\.0\.1')
Check 'plan restauration exacte' ($plan.Out -match 'restauration')
Check 'plan aucun secret' ($plan.Out -notmatch '(?i)bearer|token=')
$check = Run-Coex @('-Check')
Check 'check exit 0 lecture seule' ($check.Code -eq 0)
Check 'check nomme EveCore + SDDL' (($check.Out -match 'EveCore') -and ($check.Out -match 'SDDL'))
Check 'check verdict UAC ou eleve' ($check.Out -match 'VERDICT')
$r2027 = Run-Coex @('-Plan','-AltPort','2027')
Check 'alt port 2027 refuse exit 2' ($r2027.Code -eq 2)
$rV5 = Run-Coex @('-Plan','-AltPort','8765')
Check 'alt port v5 refuse exit 2' ($rV5.Code -eq 2)
$rData = Run-Coex @('-Plan','-AltDataDir','C:\ProgramData\Eve\core')
Check 'data prod refuse exit 2' ($rData.Code -eq 2)
$rGo = Run-Coex @('-Run')
Check 'run sans go refuse exit 2' ($rGo.Code -eq 2)
if (-not $isAdmin) {
  $rUac = Run-Coex @('-Run','-ConfirmGoMathieux')
  Check 'run non-eleve refuse exit 3 UAC' (($rUac.Code -eq 3) -and ($rUac.Out -match 'UAC'))
} else { 'SKIP refus UAC (session deja elevee)' }
$svcAfter = Get-CimInstance Win32_Service -Filter "Name='EveCore'" -ErrorAction SilentlyContinue
$same = (($null -eq $svcBefore) -eq ($null -eq $svcAfter)) -and
  (-not $svcBefore -or ($svcBefore.State -eq $svcAfter.State -and
   $svcBefore.StartMode -eq $svcAfter.StartMode))
Check 'etat service inchange par les refus' $same
foreach ($f in @($script, $launcher)) {
  $tokens = $null; $errors = $null
  [void][Management.Automation.Language.Parser]::ParseFile($f, [ref]$tokens, [ref]$errors)
  Check "parse sans erreur $(Split-Path $f -Leaf)" ($errors.Count -eq 0)
  $raw = Get-Content -LiteralPath $f -Raw -Encoding UTF8
  Check "aucune IP tailnet reelle $(Split-Path $f -Leaf)" ($raw -notmatch '100\.(6[4-9]|[7-9][0-9]|1[0-1][0-9]|12[0-7])\.\d+\.\d+')
}
$rawScript = Get-Content -LiteralPath $script -Raw -Encoding UTF8
Check 'rollback finally arret+restauration' (($rawScript -match 'finally') -and ($rawScript -match 'restauration env'))
Check 'jamais schtasks' ($rawScript -notmatch 'schtasks')
if ($fail -gt 0) { "RESULTAT FAIL $fail/$count"; exit 1 }
"RESULTAT OK $count/$count"
exit 0
