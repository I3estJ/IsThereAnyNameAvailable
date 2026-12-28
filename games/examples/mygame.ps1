# The simplest module. It needs no login and makes up its numbers.
# Copy it into the games folder, one folder up, and change it there.
$GameName = 'My Game'
$GameColor = '#5cd6a0'
. "$PSScriptRoot\_tools.ps1"
trap { Send-Failure }

# Get the real numbers here. For a login, add a line like this at the top of the file:
#   # login: MYGAME_TOKEN | mygame.com | name_of_the_cookie
# then use:
#   $answer = Get-Web 'https://mygame.com/api/notes' @{ 'Cookie' = "token=$(Get-Login 'MYGAME_TOKEN')" }
#   if ($answer.Status -eq 401) { Send-SignIn }
#   $energy = $answer.Json.energy

$fullAt = (Get-UnixTime) + 3 * 3600
Send-Game @(
    (New-Row 'Energy' 120 160 -Energy -FullAt $fullAt),
    (New-Row 'Daily quests' 3 5)
)
