# login: HOYOLAB_LTUID | hoyolab.com | ltuid_v2
# login: HOYOLAB_LTOKEN | hoyolab.com | ltoken_v2
$GameName = 'Genshin Impact'
$GameColor = '#5cb8f5'
. "$PSScriptRoot\_tools.ps1"
trap { Send-Failure }
. "$PSScriptRoot\_hoyolab.ps1"

$notes = Get-HoyolabNotes 2 'https://sg-public-api.hoyolab.com/event/game_record/genshin/api/dailyNote'
Send-Game @(
    (New-Row 'Resin' $notes.current_resin $notes.max_resin -Energy -FullAt (Get-FullAt $notes.resin_recovery_time)),
    (New-Row 'Daily quests' $notes.finished_task_num $notes.total_task_num)
)
