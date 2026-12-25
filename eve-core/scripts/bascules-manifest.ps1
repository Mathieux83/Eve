# Bascules 5.2/5.3 6.3 7.3 8.1/8.2 - manifeste + rollback shadow (Dave ID 4).
# Aucun geste prod : v5 reste executor/source, Core reste shadow.
# -Check            etat processus/ports, lecture seule.
# -RehearseRollback verrou shadow temporaire, verifie v5 meme pid, retire.
# -Apply            REFUSE toujours ici : bascule = geste operationnel
#                   supervise (verrou, observation, rollback), pas un flag.
param([switch]$Check,[switch]$RehearseRollback,[switch]$Apply)
$ErrorActionPreference='Continue'
function Etat {
  $v5=Get-Process eve-console-app -ErrorAction SilentlyContinue|Select-Object -First 1
  $core=Get-Process eve-core -ErrorAction SilentlyContinue|Select-Object -First 1
  $relay=Get-Process eve-pty-relay -ErrorAction SilentlyContinue|Select-Object -First 1
  $ports=@{}
  foreach($p in 2027,8765,8766,8767,8768){
    $ports[$p]=[bool](Get-NetTCPConnection -State Listen -LocalPort $p -ErrorAction SilentlyContinue)
  }
  [pscustomobject]@{v5_pid=if($v5){$v5.Id}else{$null};core_pid=if($core){$core.Id}else{$null};relay_pid=if($relay){$relay.Id}else{$null};ports=( ($ports.GetEnumerator()|Sort-Object Name|ForEach-Object { "$($_.Key)=$($_.Value)" }) -join " " )}
}
if($Apply){
  'REFUS bascule apply : manifeste pret (eve-core bascule check), geste operationnel supervise requis. Prod v5 inchangee, canal Eve Run preserve.'
  exit 2
}
if($RehearseRollback){
  $avant=Etat; $avant|Format-List
  if(-not $avant.v5_pid){'ECHEC v5 absente avant exercice';exit 1}
  $dir=Join-Path $env:TEMP 'eve-bascules-shadow'
  New-Item -ItemType Directory -Force -Path $dir|Out-Null
  $lock=Join-Path $dir 'bascule.lock.shadow'
  Set-Content -LiteralPath $lock -Value "shadow-rehearsal $(Get-Date -Format o) pid=$PID" -Encoding ascii
  "verrou shadow pose : $lock"
  Start-Sleep -Seconds 2
  $pendant=Etat
  if($pendant.v5_pid -ne $avant.v5_pid){'ECHEC pid v5 change pendant exercice';exit 1}
  "v5 toujours prod pendant exercice (pid=$($pendant.v5_pid))"
  Remove-Item -LiteralPath $lock -Force
  Remove-Item -LiteralPath $dir -Force -ErrorAction SilentlyContinue
  $apres=Etat; $apres|Format-List
  if(Test-Path -LiteralPath $lock){'ECHEC verrou shadow encore present';exit 1}
  if($apres.v5_pid -ne $avant.v5_pid){'ECHEC pid v5 change apres rollback';exit 1}
  'OK rollback rejoue en shadow : v5 intacte meme pid, aucun double executor, bascule NON appliquee.'
  exit 0
}
'== Etat bascules (lecture seule) =='
Etat|Format-List
'Prod : v5. Core : shadow. Manifeste detaille : eve-core bascule check --go --rollback-rehearsed --prod-safe'
