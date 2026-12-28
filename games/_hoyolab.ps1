# Shared by the HoYoverse games. Reads the Real-Time Notes that hoyolab.com shows.
# This is not an official interface, so it can change without notice.

function Get-Hoyolab([string]$Url) {
    $time = Get-UnixTime
    $random = -join (1..6 | ForEach-Object { [char](Get-Random -Minimum 97 -Maximum 123) })
    $sign = Get-Md5 "salt=6s25p5ox5y14umn1p61aqyyvbvvl3lrt&t=$time&r=$random"
    $answer = Get-Web $Url @{
        'DS'                = "$time,$random,$sign"
        'Cookie'            = "ltuid_v2=$(Get-Login 'HOYOLAB_LTUID'); ltoken_v2=$(Get-Login 'HOYOLAB_LTOKEN');"
        'x-rpc-client_type' = '5'
        'x-rpc-app_version' = '2.34.1'
        'x-rpc-language'    = 'en-us'
        'x-rpc-lang'        = 'en-us'
    }
    if ($answer.Status -ne 200 -or $null -eq $answer.Json) { throw "HoYoLAB answered $($answer.Status)" }
    switch ($answer.Json.retcode) {
        0 { return $answer.Json.data }
        { $_ -in -100, 10001 } { Send-SignIn }
        10102 { Send-Problem 'Turn on Real-Time Notes in HoYoLAB' }
        { $_ -in 1034, 5003, 10035, 10041 } { Send-Problem 'HoYoLAB wants a check, open its app' }
        default { throw "HoYoLAB error $($answer.Json.retcode)" }
    }
}

# The notes of this account's character in one game. The character is looked up once.
function Get-HoyolabNotes([int]$GameId, [string]$NotesUrl) {
    $saved = "cache_hoyolab_$GameId"
    $role = Read-Secret $saved
    if (-not $role) {
        $uid = Get-Login 'HOYOLAB_LTUID'
        $card = Get-Hoyolab "https://bbs-api-os.hoyolab.com/game_record/card/wapi/getGameRecordCard?uid=$uid"
        $found = $card.list | Where-Object { $_.game_id -eq $GameId } | Sort-Object { [int]$_.level } -Descending | Select-Object -First 1
        if (-not $found) { Send-Problem 'No character on this account' }
        $role = "role_id=$($found.game_role_id)&server=$($found.region)"
        Save-Secret $saved $role
    }
    Get-Hoyolab "${NotesUrl}?$role"
}

# HoYoLAB tells how many seconds are left until the energy is full.
function Get-FullAt($Seconds) {
    if ([long]$Seconds -gt 0) { (Get-UnixTime) + [long]$Seconds } else { 0 }
}
