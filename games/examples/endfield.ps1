# login: SKPORT_CRED | skport.com | SK_OAUTH_CRED_KEY
$GameName = 'Arknights: Endfield'
$GameColor = '#f5d547'
. "$PSScriptRoot\_tools.ps1"
trap { Send-Failure }

# Reads what skport.com shows about a character. This is not an official interface, so it
# can change without notice. Every request is signed with a key that skport.com hands out.
function Get-Skport([string]$Path, [string]$Query, [string]$Key, [string]$Role) {
    $time = Get-UnixTime
    $fixed = '{"platform":"3","timestamp":"' + $time + '","dId":"","vName":"1.0.0"}'
    $headers = @{
        'cred'        = Get-Login 'SKPORT_CRED'
        'platform'    = '3'
        'timestamp'   = $time
        'vname'       = '1.0.0'
        'sign'        = Get-Md5 (Get-HmacSha256 "$Path$Query$time$fixed" $Key)
        'sk-language' = 'en_US'
        'Origin'      = 'https://game.skport.com'
        'Referer'     = 'https://game.skport.com/'
    }
    if ($Role) { $headers['sk-game-role'] = $Role }
    $address = "https://zonai.skport.com$Path"
    if ($Query) { $address += "?$Query" }
    $answer = Get-Web $address $headers
    # The key or the login is too old.
    if ($answer.Status -eq 401 -or $answer.Json.code -in 10000, 10001) { return $null }
    if ($answer.Status -ne 200 -or $answer.Json.code -ne 0) { throw "SKPORT answered $($answer.Status), $($answer.Json.code)" }
    $answer.Json.data
}

function Get-Details {
    $key = Read-Secret 'cache_skport_key'
    $role = Read-Secret 'cache_skport_role'
    if (-not $key) { return $null }
    if (-not $role) {
        $binding = Get-Skport '/api/v1/game/player/binding' '' $key ''
        if (-not $binding) { return $null }
        $game = $binding.list | Where-Object { $_.appCode -eq 'endfield' } | Select-Object -First 1
        $found = $game.bindingList | Select-Object -First 1 | ForEach-Object { $_.defaultRole }
        if (-not $found.roleId) { Send-Problem 'No character on this account' }
        $role = "$($found.roleId)_$($found.serverId)"
        Save-Secret 'cache_skport_role' $role
    }
    $id, $server = $role -split '_', 2
    Get-Skport '/api/v1/game/endfield/card/detail' "roleId=$id&serverId=$server" $key "3_$role"
}

$data = Get-Details
if (-not $data) {
    # Ask for a new key once. If that doesn't help either, the login has ended.
    $new = Get-Skport '/web/v1/auth/refresh' 'platform=3' (Read-Secret 'cache_skport_key') ''
    if (-not $new.token) { Send-SignIn }
    Save-Secret 'cache_skport_key' $new.token
    $data = Get-Details
    if (-not $data) { Send-SignIn }
}
$sanity = $data.detail.dungeon
$daily = $data.detail.dailyMission
Send-Game @(
    (New-Row 'Sanity' $sanity.curStamina $sanity.maxStamina -Energy -FullAt ([long]$sanity.maxTs)),
    (New-Row 'Daily missions' $daily.dailyActivation $daily.maxDailyActivation)
)
