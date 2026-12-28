# For games that can't be read. Start-Countdown waits for one thing, see countdown.ps1.
# Start-Timer counts up energy that you typed, see energytimer.ps1.

# ITANA runs the module with -Press for its Start and Stop button, and with -Edit in a window.
function Start-Countdown([string]$Label, [int]$Minutes, [switch]$Press, [switch]$Edit) {
    $file = "countdown_$($GameName -replace '\W', '')"
    $ends = 0
    $saved = Read-Secret $file
    if ($saved) {
        $saved = $saved | ConvertFrom-Json
        $Minutes = $saved.minutes
        $ends = [long]$saved.ends
    }
    if ($Edit) {
        $Host.UI.RawUI.WindowTitle = "ITANA: $GameName"
        Write-Host "`n$GameName" -ForegroundColor Cyan
        do {
            $text = (Read-Host "Minutes for one $($Label.ToLower()), 1 to 1440 [$Minutes]").Trim()
            $good = $text -eq '' -or ($text -match '^\d{1,4}$' -and [int]$text -ge 1 -and [int]$text -le 1440)
            if (-not $good) { Write-Host 'Please type a number from 1 to 1440.' -ForegroundColor Yellow }
        } until ($good)
        if ($text) {
            # A new length counts from the next start.
            $Minutes = [int]$text
            $ends = 0
        }
    }
    if ($Press) { $ends = if ($ends -gt (Get-UnixTime)) { 0 } else { (Get-UnixTime) + $Minutes * 60 } }
    if ($Press -or $Edit) { Save-Secret $file (ConvertTo-Json @{ minutes = $Minutes; ends = $ends } -Compress) }
    if ($Edit) { return }
    $row = [ordered]@{ label = $Label; now = 0; max = $Minutes * 60; countdown = $true }
    if ($ends) { $row.full_at = $ends }
    Send-Answer ([ordered]@{ name = $GameName; color = $GameColor; rows = @($row); edit = $true })
}

# Counts one timer up from what was typed. Amounts above the maximum don't refill.
function Get-Refilled($Timer, [double]$Typed, [long]$At, [long]$Now) {
    $every = [long]($Timer.Minutes * 60)
    $amount = $Typed
    if ($Typed -lt $Timer.Max) { $amount = [math]::Min($Timer.Max, $Typed + [math]::Floor([math]::Max(0, $Now - $At) / $every)) }
    $full = if ($amount -lt $Timer.Max) { $At + [long](($Timer.Max - $Typed) * $every) } else { 0 }
    [pscustomobject]@{ Amount = $amount; FullAt = $full }
}

# When the current game day began, in Unix seconds.
function Get-DayStart([string]$ResetUtc, [long]$Now) {
    $reset = [long][TimeSpan]::Parse($ResetUtc).TotalSeconds
    $Now - (($Now - $reset) % 86400)
}

# With -Edit it asks for the numbers. Without, it answers ITANA.
function Start-Timer([array]$Timers, [string]$DailyLabel, [string]$ResetUtc, [switch]$Edit) {
    $file = "timer_$($GameName -replace '\W', '')"
    $now = Get-UnixTime
    $saved = Read-Secret $file
    if ($saved) { $saved = $saved | ConvertFrom-Json }
    $done = [bool]($saved -and $saved.done -ge (Get-DayStart $ResetUtc $now))

    if ($Edit) {
        $Host.UI.RawUI.WindowTitle = "ITANA: $GameName"
        Write-Host "`n$GameName" -ForegroundColor Cyan
        Write-Host "Type the numbers you see in the game. Press Enter to keep the one in [ ].`n"
        $typed = foreach ($timer in $Timers) {
            $old = @($saved.timers | Where-Object { $_ -and $_.label -eq $timer.Label })[0]
            $before = if ($old) { (Get-Refilled $timer $old.typed $old.at $now).Amount } else { 0 }
            do {
                $text = (Read-Host "$($timer.Label) now, of $($timer.Max) [$before]").Trim()
                $good = $text -match '^\d{0,4}$'
                if (-not $good) { Write-Host 'Please type a whole number.' -ForegroundColor Yellow }
            } until ($good)
            # Keeping a number also keeps how far it is towards the next one.
            if ($text -eq '' -and $old) { $old }
            else { [pscustomobject]@{ label = $timer.Label; typed = [int]"0$text"; at = Get-UnixTime } }
        }
        $answer = (Read-Host "$DailyLabel done today? y or n [$(if ($done) { 'y' } else { 'n' })]").Trim()
        if ($answer) { $done = $answer -match '^y' }
        $day = if ($done) { Get-UnixTime } else { 0 }
        Save-Secret $file (ConvertTo-Json @{ timers = @($typed); done = $day } -Compress -Depth 4)
        return
    }

    if (-not $saved) { Send-Answer ([ordered]@{ name = $GameName; color = $GameColor; problem = 'Click Edit to type your numbers'; edit = $true }) }
    $rows = foreach ($timer in $Timers) {
        $old = @($saved.timers | Where-Object { $_.label -eq $timer.Label })[0]
        if ($old) { $state = Get-Refilled $timer $old.typed $old.at $now } else { $state = [pscustomobject]@{ Amount = 0; FullAt = 0 } }
        New-Row $timer.Label $state.Amount $timer.Max -Energy -FullAt $state.FullAt
    }
    $rows = @($rows) + (New-Row $DailyLabel ([int]$done) 1)
    Send-Answer ([ordered]@{ name = $GameName; color = $GameColor; rows = $rows; edit = $true })
}
