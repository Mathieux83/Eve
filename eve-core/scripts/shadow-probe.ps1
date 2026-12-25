# Preuve live etape 1 shadow : demarre Core sur 2027, verifie health/snapshot/WS,
# refus auth, compteurs v5/Core, latence push, puis rollback (arret Core seul).
# Aucun token affiche. Production v5 jamais ecrite ni fermee.
$ErrorActionPreference = "Continue"
$wt = Split-Path (Split-Path $PSScriptRoot)
$data = Join-Path $env:USERPROFILE "Documents\DEV\eve\work\eve-core-shadow-data"
$exe = "$wt\eve-core\target\debug\eve-core.exe"
$probe = "$wt\eve-core\target\debug\examples\probe.exe"
$tailnetIp = $env:EVE_CORE_TAILNET_IP
if (-not $tailnetIp) { throw "EVE_CORE_TAILNET_IP requis (IP tailnet reelle du PC, jamais en dur)" }
if (-not $env:EVE_CORE_ALLOW) { $env:EVE_CORE_ALLOW = $tailnetIp }
$env:EVE_CORE_BIND = "127.0.0.1,${tailnetIp}"
$env:EVE_CORE_PORT = "2027"
$env:EVE_CORE_DATA_DIR = $data
$env:EVE_CORE_HEARTBEAT_MS = "200"
$env:EVE_CORE_POLL_MS = "500"

function ProdPids {
    $m = @{}
    Get-NetTCPConnection -State Listen | Where-Object { $_.LocalPort -in 8765,8766,8767,8768 } |
        ForEach-Object { $m["$($_.LocalAddress):$($_.LocalPort)"] = $_.OwningProcess }
    return $m
}
function HttpCode($url, $token, $origin) {
    $args = @("-s","-o","$env:TEMP\eve-core-http.json","-w","%{http_code}")
    if ($token) { $args += @("-H", "Authorization: Bearer $token") }
    if ($origin) { $args += @("-H", "Origin: $origin") }
    $args += $url
    return (& curl.exe @args)
}

$before = ProdPids
Write-Output ("PROD_BEFORE " + (($before.GetEnumerator() | Sort-Object Name | ForEach-Object { "$($_.Name)=$($_.Value)" }) -join " "))

& $exe init-client dashboard-pc dashboard-pc "agents:read" | Out-Null
& $exe init-client iphone iphone "agents:read,plans:read" | Out-Null
& $exe init-client sans-scope dashboard-pc "" | Out-Null
$tokDash = (Get-Content "$data\dashboard-pc.token" -Raw).Trim()
$tokVide = (Get-Content "$data\sans-scope.token" -Raw).Trim()

$proc = Start-Process -FilePath $exe -WindowStyle Minimized -PassThru `
    -RedirectStandardError "$data\core.log" -RedirectStandardOutput "$data\core.out.log"
Write-Output "CORE_PID $($proc.Id)"
try {
    $ok = $false
    for ($i = 0; $i -lt 40; $i++) {
        Start-Sleep -Milliseconds 250
        if ((HttpCode "http://127.0.0.1:2027/api/v1/health" $tokDash $null) -eq "200") { $ok = $true; break }
    }
    Write-Output "HEALTH_OK $ok"
    Write-Output ("HEALTH " + (Get-Content "$env:TEMP\eve-core-http.json" -Raw))
    Write-Output "LISTEN_2027 $((Get-NetTCPConnection -State Listen -LocalPort 2027 | ForEach-Object { "$($_.LocalAddress)=$($_.OwningProcess)" }) -join ' ')"
    Write-Output "REFUS_SANS_TOKEN $(HttpCode 'http://127.0.0.1:2027/api/v1/health' $null $null)"
    Write-Output "REFUS_MAUVAIS_TOKEN $(HttpCode 'http://127.0.0.1:2027/api/v1/health' 'mauvais-jeton' $null)"
    Write-Output "REFUS_SCOPE $(HttpCode 'http://127.0.0.1:2027/api/v1/shadow/overview' $tokVide $null)"
    Write-Output "REFUS_ORIGINE $(HttpCode 'http://127.0.0.1:2027/api/v1/health' $tokDash 'https://evil.example')"
    Write-Output "HEALTH_TAILNET $(HttpCode "http://${tailnetIp}:2027/api/v1/health" $tokDash $null)"

    # Compteurs directs v5 vs Core (lecture seule des deux cotes)
    $j = Get-Content "C:\ProgramData\Eve\data\status.json" -Raw | ConvertFrom-Json
    $direct = @{
        agents_total = @($j.agents).Count
        running = @($j.agents | Where-Object status -eq "running").Count
        done = @($j.agents | Where-Object status -eq "done").Count
        failed = @($j.agents | Where-Object status -eq "failed").Count
        blocked = @($j.agents | Where-Object status -eq "blocked").Count
        ssh_sessions = @($j.agents | Where-Object kind -eq "ssh").Count
        chat_messages = (Get-Content "C:\ProgramData\Eve\data\chat.jsonl" | Measure-Object -Line).Lines
        commands_total = (Get-Content "$env:USERPROFILE\eve-chat\commands.jsonl" | Measure-Object -Line).Lines
    }
    $null = HttpCode "http://127.0.0.1:2027/api/v1/shadow/overview" $tokDash $null
    $overview = Get-Content "$env:TEMP\eve-core-http.json" -Raw | ConvertFrom-Json
    Write-Output ("OVERVIEW source=$($overview.source) generated_at=$($overview.generated_at) seq_head=$($overview.seq_head)")
    foreach ($k in $direct.Keys) {
        Write-Output "COUNTER $k v5=$($direct[$k]) core=$($overview.counters.$k) match=$($direct[$k] -eq $overview.counters.$k)"
    }
    $null = HttpCode "http://127.0.0.1:2027/api/v1/shadow/snapshot" $tokDash $null
    $snap = Get-Content "$env:TEMP\eve-core-http.json" -Raw | ConvertFrom-Json
    Write-Output "SNAPSHOT agents=$(@($snap.agents).Count) source=$($snap.source)"

    Write-Output "PROBE_LOOPBACK $(& $probe 'ws://127.0.0.1:2027/ws' "$data\dashboard-pc.token" dashboard-pc 3)"
    Write-Output "PROBE_TAILNET $(& $probe "ws://${tailnetIp}:2027/ws" "$data\iphone.token" iphone 2)"
    Write-Output "IPHONE_PEER $(tailscale status | Select-String iphone)"
} finally {
    # Rollback : arret Core seul, rien d'autre.
    Stop-Process -Id $proc.Id -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 500
    $left = Get-NetTCPConnection -State Listen -LocalPort 2027 -ErrorAction SilentlyContinue
    Write-Output "ROLLBACK_PORT_2027_LIBRE $($null -eq $left)"
    $after = ProdPids
    Write-Output ("PROD_AFTER " + (($after.GetEnumerator() | Sort-Object Name | ForEach-Object { "$($_.Name)=$($_.Value)" }) -join " "))
    $same = $true
    foreach ($k in $before.Keys) { if ($after[$k] -ne $before[$k]) { $same = $false } }
    Write-Output "PROD_PIDS_INCHANGES $same"
    Write-Output "CORE_LOG_TAIL:"
    Get-Content "$data\core.log" -Tail 12
}
