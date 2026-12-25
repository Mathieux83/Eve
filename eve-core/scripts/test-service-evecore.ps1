# Tests service-evecore.ps1 + lanceur UAC (etape 9, Otto ID10) - aucun
# geste systeme : plan/check lecture seule, install/uninstall refuses
# sans go ou sans elevation (UAC Mathieux), validation allow /32 avant
# tout geste, lanceur parametres obligatoires (refus avant UAC),
# propagation d'erreurs stricte (Invoke-Step un seul ordre, EAP Stop),
# rollback install verifie (restauration binaire testee en dossier temp).
$ErrorActionPreference = 'Continue'
$script = Join-Path $PSScriptRoot 'service-evecore.ps1'
$launcher = Join-Path $PSScriptRoot 'lancer-install-evecore-uac.ps1'
$docs = Join-Path (Split-Path $PSScriptRoot -Parent) 'docs\etape9-service-bascule.md'
# Fixtures fictives (allowlist CI assainissement epinglee fichier:ligne) :
$ipPc = '100.108.3.3'
$ipVm = '100.81.2.2'
$ipNet = '100.64.0.0/10'
$fail = 0
$count = 0
function Check($label, $cond) {
  $script:count++
  if ($cond) { "OK   $label" } else { "FAIL $label"; $script:fail++ }
}
function Run-Svc([string[]]$SvcArgs) {
  $out = & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $script @SvcArgs 2>&1 | Out-String
  return @{ Code = $LASTEXITCODE; Out = $out }
}
function Run-Launcher([string[]]$LArgs) {
  $out = & powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $launcher @LArgs 2>&1 | Out-String
  return @{ Code = $LASTEXITCODE; Out = $out }
}
$id = [Security.Principal.WindowsIdentity]::GetCurrent()
$isAdmin = (New-Object Security.Principal.WindowsPrincipal($id)).IsInRole(
  [Security.Principal.WindowsBuiltInRole]::Administrator)

$plan = Run-Svc @('-Plan','-TailnetIp',$ipPc,'-Allow',"$ipPc,$ipVm")
Check 'plan exit 0' ($plan.Code -eq 0)
Check 'plan NSSM (binaire sans dispatcher SCM)' ($plan.Out -match 'nssm')
Check 'plan compte virtuel' ($plan.Out -match 'NT SERVICE\\EveCore')
Check 'plan jamais LocalSystem en obj' ($plan.Out -notmatch 'obj=\s*"?LocalSystem')
Check 'plan delayed-auto + recovery' (($plan.Out -match 'delayed-auto') -and ($plan.Out -match 'restart/5000'))
Check 'plan logs rotation' ($plan.Out -match 'AppRotateBytes')
Check 'plan pare-feu programme exact + remoteip /32' (($plan.Out -match 'program=') -and ($plan.Out -match ('remoteip=' + [regex]::Escape("$ipPc,$ipVm"))))
Check 'plan ACL owner + service' ($plan.Out -match 'icacls')
Check 'plan aucun secret affiche' ($plan.Out -notmatch 'Bearer|token_sha256|\.token\s*=')
$noGo = Run-Svc @('-Install')
Check 'install sans go refuse exit 2' ($noGo.Code -eq 2)
$noGoU = Run-Svc @('-Uninstall')
Check 'uninstall sans go refuse exit 2' ($noGoU.Code -eq 2)

$badAllow = Run-Svc @('-Install','-ConfirmGoMathieux','-TailnetIp',$ipPc,'-Allow',$ipNet)
Check 'allow /10 refuse exit 2 avant geste' ($badAllow.Code -eq 2)
$lan = Run-Svc @('-Install','-ConfirmGoMathieux','-TailnetIp','192.168.1.10','-Allow','192.168.1.10')
Check 'bind LAN refuse exit 2' ($lan.Code -eq 2)

$svcBefore = Get-CimInstance Win32_Service -Filter "Name='EveCore'" -ErrorAction SilentlyContinue
if (-not $isAdmin) {
  $uac = Run-Svc @('-Install','-ConfirmGoMathieux','-TailnetIp',$ipPc,'-Allow',$ipPc)
  Check 'install non-eleve refuse exit 3 UAC' (($uac.Code -eq 3) -and ($uac.Out -match 'UAC'))
  $uacU = Run-Svc @('-Uninstall','-ConfirmGoMathieux')
  Check 'uninstall non-eleve refuse exit 3 UAC' (($uacU.Code -eq 3) -and ($uacU.Out -match 'UAC'))
  $svcAfter = Get-CimInstance Win32_Service -Filter "Name='EveCore'" -ErrorAction SilentlyContinue
  $sameSvc = (($null -eq $svcBefore) -eq ($null -eq $svcAfter)) -and (-not $svcBefore -or ($svcBefore.State -eq $svcAfter.State -and $svcBefore.StartMode -eq $svcAfter.StartMode))
  Check 'etat service inchange par les refus (absent pre-UAC, Stopped/Manual apres)' $sameSvc
} else {
  'SKIP refus UAC (session deja elevee)'
}

$chk = Run-Svc @('-Check')
Check 'check exit 0 lecture seule' ($chk.Code -eq 0)
Check 'check nomme EveCore' ($chk.Out -match 'EveCore')

# --- Must Standards Vera 1 : aucune valeur reelle en dur ---
$svcText = Get-Content -LiteralPath $script -Raw
$launcherText = Get-Content -LiteralPath $launcher -Raw
$docsText = Get-Content -LiteralPath $docs -Raw
$tailnetRe = '100\.(6[4-9]|[7-9][0-9]|1[01][0-9]|12[0-7])\.\d+\.\d+'
$userPathRe = ':\\Users\\(?!Public\\)[^\\\s]+\\'
Check 'aucune IP tailnet en dur lanceur/service/docs' (-not (($launcherText -match $tailnetRe) -or ($svcText -match $tailnetRe) -or ($docsText -match $tailnetRe)))
Check 'aucun chemin utilisateur en dur lanceur/service/docs' (-not (($launcherText -match $userPathRe) -or ($svcText -match $userPathRe) -or ($docsText -match $userPathRe)))
$mandatoryOk = ($launcherText -match '\[Parameter\(Mandatory=\$true\)\]\s*\[string\]\$TailnetIp') -and ($launcherText -match '\[Parameter\(Mandatory=\$true\)\]\s*\[string\]\$Allow')
Check 'lanceur TailnetIp/Allow obligatoires sans defaut' $mandatoryOk
Check 'lanceur SourceBin relatif/optionnel' (($launcherText -match '\$PSScriptRoot') -and ($launcherText -notmatch "\[string\]\`$SourceBin\s*=\s*'[A-Za-z]:"))
Check 'docs geste UAC placeholders parametres' (($docsText -match '<IP tailnet PC>') -and ($docsText -match '-TailnetIp') -and ($docsText -match '-Allow'))
if ($mandatoryOk) {
  $noParam = Run-Launcher @()
  Check 'lanceur sans parametre refuse sans UAC' ($noParam.Code -ne 0)
  $badIp = Run-Launcher @('-TailnetIp','192.168.1.10','-Allow','192.168.1.10')
  Check 'lanceur IP LAN refuse exit 2 avant UAC' ($badIp.Code -eq 2)
  $noBin = Run-Launcher @('-TailnetIp',$ipPc,'-Allow',$ipPc,'-SourceBin','Z:\absent\eve-core.exe')
  Check 'lanceur SourceBin absent refuse exit 4 avant UAC' ($noBin.Code -eq 4)
} else {
  # Ancien lanceur a defauts reels : ne pas executer (invite UAC).
  Check 'lanceur sans parametre refuse sans UAC' $false
  Check 'lanceur IP LAN refuse exit 2 avant UAC' $false
  Check 'lanceur SourceBin absent refuse exit 4 avant UAC' $false
}
# --- Must Standards Vera 2 : propagation stricte + rollback ---
Check 'ErrorActionPreference Stop service+lanceur' (($svcText -match "\`$ErrorActionPreference = 'Stop'") -and ($launcherText -match "\`$ErrorActionPreference = 'Stop'") -and ($svcText -notmatch "ErrorActionPreference = 'Continue'"))
$tokens = $null
$parseErrors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile($script, [ref]$tokens, [ref]$parseErrors)
Check 'service parse sans erreur' ($parseErrors.Count -eq 0)
$invokeSteps = $ast.FindAll({ param($n) $n -is [System.Management.Automation.Language.CommandAst] -and $n.GetCommandName() -eq 'Invoke-Step' }, $true)
$singleOk = $invokeSteps.Count -ge 10
foreach ($cmd in $invokeSteps) {
  $block = $cmd.CommandElements[2]
  if ($block -isnot [System.Management.Automation.Language.ScriptBlockExpressionAst]) { $singleOk = $false; continue }
  if ($block.ScriptBlock.EndBlock.Statements.Count -ne 1) { $singleOk = $false }
}
Check 'Invoke-Step un seul ordre par etape (pas de masquage)' $singleOk
function Import-SvcFunction([string]$Name) {
  $fn = $ast.FindAll({ param($n) $n -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq $Name }, $true) | Select-Object -First 1
  if (-not $fn) { return $false }
  Invoke-Expression ($fn.Extent.Text -replace "^function\s+$Name", "function script:$Name")
  return $true
}
$hasInvoke = Import-SvcFunction 'Invoke-Step'
$nativeThrows = $false
if ($hasInvoke) { try { Invoke-Step 'test natif' { cmd.exe /c exit 7 } | Out-Null } catch { $nativeThrows = $true } }
Check 'Invoke-Step propage echec natif' $nativeThrows
$cmdletThrows = $false
if ($hasInvoke) {
  $ErrorActionPreference = 'Stop'
  try { Invoke-Step 'test cmdlet' { Get-Item -LiteralPath 'Z:\absent-etape9' } | Out-Null } catch { $cmdletThrows = $true }
  $ErrorActionPreference = 'Continue'
}
Check 'Invoke-Step propage erreur cmdlet sous EAP Stop' $cmdletThrows
$hasRestore = Import-SvcFunction 'Restore-BinaryBackup'
$restoreOk = $false
$removeOk = $false
if ($hasRestore) {
  $tmp = Join-Path ([IO.Path]::GetTempPath()) ('etape9-rollback-' + [guid]::NewGuid().ToString('N'))
  New-Item -ItemType Directory -Path $tmp | Out-Null
  try {
    $bin = Join-Path $tmp 'eve-core.exe'
    $bak = "$bin.bak-test"
    Set-Content -LiteralPath $bin -Value 'nouveau' -NoNewline
    Set-Content -LiteralPath $bak -Value 'ancien' -NoNewline
    Restore-BinaryBackup -Bin $bin -Backup $bak -WasPresent $true -Copied $true | Out-Null
    $restoreOk = ((Get-Content -LiteralPath $bin -Raw) -eq 'ancien')
    Restore-BinaryBackup -Bin $bin -Backup '' -WasPresent $false -Copied $true | Out-Null
    $removeOk = (-not (Test-Path -LiteralPath $bin))
  } finally {
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
  }
}
Check 'rollback restaure binaire precedent' $restoreOk
Check 'rollback retire binaire copie si absent avant' $removeOk
Check 'rollback verifie service+regle et signale incomplet' (($svcText -match 'Invoke-InstallRollback') -and ($svcText -match 'ROLLBACK INCOMPLET') -and ($svcText -match 'Get-NetFirewallRule') -and ($svcText -match 'exit 5'))
Check 'Copy/New-Item install en -ErrorAction Stop' (([regex]::Matches($svcText, '(Copy-Item|New-Item)[^\r\n]*-ErrorAction Stop')).Count -ge 3)

if ($fail -gt 0) { "RESULTAT FAIL $fail/$count"; exit 1 }
"RESULTAT OK $count/$count"
exit 0
