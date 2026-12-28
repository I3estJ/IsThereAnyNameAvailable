# login: HOYOLAB_LTUID | hoyolab.com | ltuid_v2
# login: HOYOLAB_LTOKEN | hoyolab.com | ltoken_v2
$GameName = 'Honkai: Star Rail'
$GameColor = '#b48cfa'
. "$PSScriptRoot\_tools.ps1"
trap { Send-Failure }
. "$PSScriptRoot\_hoyolab.ps1"

$notes = Get-HoyolabNotes 6 'https://bbs-api-os.hoyolab.com/game_record/hkrpg/api/note'
Send-Game @(
    (New-Row 'Trailblaze Power' $notes.current_stamina $notes.max_stamina -Energy -FullAt (Get-FullAt $notes.stamina_recover_time)),
    (New-Row 'Daily training' $notes.current_train_score $notes.max_train_score)
)
