# Uma Musume can't be read from a website, so this is a timer: click Edit to type your numbers.
# To make one for another game, copy this file and change the name, the color and the numbers.
param([switch]$Edit)
$GameName = 'Uma Musume'
$GameColor = '#ff8fb8'
. "$PSScriptRoot\_tools.ps1"
trap { Send-Failure }
. "$PSScriptRoot\_timer.ps1"

$timers = @(
    @{ Label = 'TP'; Max = 100; Minutes = 10 },
    @{ Label = 'RP'; Max = 5; Minutes = 120 }
)
# The day of the global version starts at 15:00 UTC.
Start-Timer $timers -DailyLabel 'Daily missions' -ResetUtc '15:00' -Edit:$Edit
