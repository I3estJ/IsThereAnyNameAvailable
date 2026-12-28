# A countdown for anything you want to wait for. Start it on the Games page, and ITANA tells
# you when it is over. Edit changes the minutes. Copy it and change the name, color and label.
param([switch]$Press, [switch]$Edit)
$GameName = 'Countdown'
$GameColor = '#ff8fb8'
. "$PSScriptRoot\_tools.ps1"
trap { Send-Failure }
. "$PSScriptRoot\_timer.ps1"

Start-Countdown 'Run' -Minutes 50 -Press:$Press -Edit:$Edit
