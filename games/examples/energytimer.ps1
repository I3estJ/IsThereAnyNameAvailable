# An energy timer for a game that can't be read from a website: click Edit to type your
# numbers and ITANA counts them up. Copy it and change the name, the color and the numbers.
param([switch]$Edit)
$GameName = 'Energy Timer'
$GameColor = '#8fd0ff'
. "$PSScriptRoot\_tools.ps1"
trap { Send-Failure }
. "$PSScriptRoot\_timer.ps1"

# Minutes is how long it takes to get one more.
$timers = @(
    @{ Label = 'Energy'; Max = 100; Minutes = 10 },
    @{ Label = 'Tickets'; Max = 5; Minutes = 120 }
)
Start-Timer $timers -DailyLabel 'Daily missions' -ResetUtc '15:00' -Edit:$Edit
