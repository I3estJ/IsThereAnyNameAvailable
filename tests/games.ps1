# Runs the example modules on made-up answers from the websites, without the internet:
#   powershell -ExecutionPolicy Bypass -File tests\games.ps1
$ErrorActionPreference = 'Stop'
$box = Join-Path ([IO.Path]::GetTempPath()) "itana-test-$PID"
Copy-Item (Join-Path $PSScriptRoot '..\games') $box -Recurse -Exclude logins
Remove-Item (Join-Path $box 'logins') -Recurse -Force -ErrorAction SilentlyContinue
Copy-Item (Join-Path $box 'examples\*.ps1') $box -Force
Add-Content (Join-Path $box '_tools.ps1') @'

function Get-Web([string]$Url, [hashtable]$Headers = @{}) {
    Add-Content "$PSScriptRoot\asked.txt" $Url
    foreach ($rule in (Get-Content "$PSScriptRoot\answers.json" -Raw | ConvertFrom-Json)) {
        if ($Url -like $rule.url) { return [pscustomobject]@{ Status = $rule.status; Json = $rule.json } }
    }
    throw "no answer for $Url"
}
'@
$failed = 0
function Check($What, $Got, $Want) {
    if ("$Got" -eq "$Want") { "ok    $What" } else { "FAIL  ${What}: got '$Got', want '$Want'"; $script:failed++ }
}
function Run($Module, $Answers) {
    ConvertTo-Json @($Answers) -Depth 9 | Set-Content "$box\answers.json"
    Set-Content "$box\asked.txt" ''
    powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$box\$Module.ps1" | Select-Object -Last 1 | ConvertFrom-Json
}
function Rule($Url, $Json, $Status = 200) { @{ url = $Url; status = $Status; json = $Json } }
function Asked { @(Get-Content "$box\asked.txt" | Where-Object { $_ }).Count }
try {
    foreach ($game in 'genshin', 'starrail', 'endfield') { Check "$game asks to sign in" (Run $game @()).login $true }
    . "$box\_tools.ps1"
    Check 'md5' (Get-Md5 'abc') '900150983cd24fb0d6963f7d28e17f72'
    Check 'hmac' (Get-HmacSha256 'what do ya want for nothing?' 'Jefe') '5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843'
    foreach ($key in 'HOYOLAB_LTUID', 'HOYOLAB_LTOKEN', 'SKPORT_CRED') { Save-Secret $key "secret-$key" }
    Check 'a login can be read back' (Read-Secret 'SKPORT_CRED') 'secret-SKPORT_CRED'
    Check 'a login is not saved as plain text' (Select-String "$box\logins\*.txt" -Pattern 'secret-' -Quiet) $false

    $card = Rule '*getGameRecordCard*' @{ retcode = 0; data = @{ list = @(
        @{ game_id = 2; game_role_id = '111'; region = 'os_asia'; level = 5 }, @{ game_id = 2; game_role_id = '222'; region = 'os_euro'; level = 60 },
        @{ game_id = 6; game_role_id = '333'; region = 'prod_official_asia'; level = 70 }) } }
    $notes = Rule '*dailyNote?role_id=222&server=os_euro' @{ retcode = 0; data = @{ current_resin = 120; max_resin = 200; resin_recovery_time = '38400'; finished_task_num = 4; total_task_num = 4 } }
    $got = Run genshin @($card, $notes)
    Check 'genshin resin' "$($got.rows[0].now)/$($got.rows[0].max) $($got.rows[0].energy)" '120/200 True'
    Check 'genshin full time' ([math]::Abs($got.rows[0].full_at - (Get-UnixTime) - 38400) -lt 20) $true
    Check 'genshin daily' "$($got.rows[1].now)/$($got.rows[1].max) $($got.rows[1].energy)" '4/4 False'
    $null = Run genshin @($card, $notes)
    Check 'the character is looked up once' (Asked) 1
    Check 'an old login asks again' (Run genshin @(Rule '*' @{ retcode = 10001 })).login $true
    Check 'a bot check is explained' (Run genshin @(Rule '*' @{ retcode = 1034 })).problem 'HoYoLAB wants a check, open its app'
    $got = Run genshin @(Rule '*' $null 500)
    Check 'a server error keeps the login' "$($got.login) $($got.problem)" " Can't read, trying again later"

    $got = Run starrail @($card, (Rule '*hkrpg/api/note?role_id=333&server=prod_official_asia' @{ retcode = 0; data = @{ current_stamina = 300; max_stamina = 300; stamina_recover_time = 0; current_train_score = 300; max_train_score = 500 } }))
    Check 'star rail, full' "$($got.rows[0].now) $($got.rows[0].full_at)|$($got.rows[1].now)/$($got.rows[1].max)" '300 |300/500'

    $refresh = Rule '*auth/refresh*' @{ code = 0; data = @{ token = 'key' } }
    $binding = Rule '*player/binding' @{ code = 0; data = @{ list = @(@{ appCode = 'endfield'; bindingList = @(@{ defaultRole = @{ roleId = '9'; serverId = '2' } }) }) } }
    $detail = Rule '*card/detail?roleId=9&serverId=2' @{ code = 0; data = @{ detail = @{ dungeon = @{ curStamina = '80'; maxStamina = '240'; maxTs = '1900000000' }; dailyMission = @{ dailyActivation = 60; maxDailyActivation = 100 } } } }
    $got = Run endfield @($refresh, $binding, $detail)
    Check 'endfield' "$($got.rows[0].now)/$($got.rows[0].max) $($got.rows[0].full_at) $($got.rows[1].now)/$($got.rows[1].max)" '80/240 1900000000 60/100'
    $null = Run endfield @($refresh, $binding, $detail)
    Check 'endfield asks once when the key still works' (Asked) 1
    $got = Run endfield @(Rule '*' @{ code = 10000 } 401)
    Check 'endfield, login ended' "$($got.login) $(Asked)" 'True 2'
    Check 'endfield, unknown login' (Run endfield @($refresh, (Rule '*' @{ code = 10001 }))).login $true
    Check 'the timer asks for numbers' "$((Run energytimer @()).edit) $((Run energytimer @()).rows.Count)" 'True 0'
    . "$box\_timer.ps1"
    $tp = @{ Label = 'TP'; Max = 100; Minutes = 10 }
    $at = { param($typed, $later) $s = Get-Refilled $tp $typed 1000 (1000 + $later); "$($s.Amount) $($s.FullAt)" }
    Check 'timer, just typed' (& $at 40 0) '40 37000'
    Check 'timer, almost one more' (& $at 40 599) '40 37000'
    Check 'timer, one more' (& $at 40 600) '41 37000'
    Check 'timer, full' (& $at 40 99999) '100 0'
    Check 'timer, above the maximum' (& $at 130 99999) '130 0'
    # 1798470000 is 15:00 UTC.
    Check 'the day starts at the reset' "$(Get-DayStart '15:00' 1798470000) $(Get-DayStart '15:00' 1798469999)" '1798470000 1798383600'
    $now = Get-UnixTime
    $day = Get-DayStart '15:00' $now
    foreach ($case in @(($day + 0), 1), @(($day - 1), 0)) {
        Save-Secret 'timer_EnergyTimer' (ConvertTo-Json @{ timers = @(@{ label = 'Energy'; typed = 40; at = $now - 1200 }, @{ label = 'Tickets'; typed = 5; at = $now }); done = $case[0] } -Compress -Depth 4)
        $got = Run energytimer @()
        Check "timer module, daily $($case[1])" "$($got.rows[0].now) $($got.rows[1].now) $($got.rows[2].now) $($got.edit)" "42 5 $($case[1]) True"
    }
    # Typed answers: 55, keep, y.
    "55`n`ny" | powershell -NoProfile -ExecutionPolicy Bypass -File "$box\energytimer.ps1" -Edit | Out-Null
    $got = Run energytimer @()
    Check 'numbers can be typed' "$($got.rows[0].now) $($got.rows[1].now) $($got.rows[2].now)" '55 5 1'
    function Press { powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$box\countdown.ps1" -Press | ConvertFrom-Json }
    $row = (Run countdown @()).rows[0]
    Check 'countdown, not started' "$($row.countdown) $($row.max) $($row.full_at)" 'True 3000 '
    Check 'countdown, started' ([math]::Abs((Press).rows[0].full_at - (Get-UnixTime) - 3000) -lt 10) $true
    Check 'countdown, keeps running' ((Run countdown @()).rows[0].full_at -gt 0) $true
    Check 'countdown, stopped' "$((Press).rows[0].full_at)" ''
    function Set-Minutes($More) { powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$box\countdown.ps1" -Set @More | ConvertFrom-Json }
    $row = (Set-Minutes 25).rows[0]
    Check 'countdown, other minutes' "$($row.max) $($row.full_at)" '1500 '
    $row = (Set-Minutes 40, -Press).rows[0]
    Check 'countdown, other minutes and start' "$($row.max) $([math]::Abs($row.full_at - (Get-UnixTime) - 2400) -lt 10)" '2400 True'
    $row = (Set-Minutes 5).rows[0]
    Check 'countdown, less time left while running' "$($row.max) $([math]::Abs($row.full_at - (Get-UnixTime) - 300) -lt 10)" '2400 True'
    Check 'the example works' (Run mygame @()).rows.Count 2
} finally { Remove-Item $box -Recurse -Force }
if ($failed) { "$failed failed"; exit 1 } else { 'all passed' }
