# Asks for the logins of one game and saves them encrypted. ITANA opens this from the Games
# page. By hand:  powershell -ExecutionPolicy Bypass -File games\_login.ps1 genshin
param([Parameter(Mandatory)][ValidatePattern('^[\w-]+$')][string]$Game)

$module = Join-Path $PSScriptRoot "$Game.ps1"
$needs = Select-String -LiteralPath $module -Pattern '^# login:\s*(\w+)\s*\|\s*(\S+)\s*\|\s*(\S+)' | ForEach-Object {
    [pscustomobject]@{ Key = $_.Matches[0].Groups[1].Value; Site = $_.Matches[0].Groups[2].Value; Cookie = $_.Matches[0].Groups[3].Value }
}
. "$PSScriptRoot\_tools.ps1"
trap { Write-Host "`nSomething went wrong: $_" -ForegroundColor Red; Read-Host 'Press Enter to close'; exit 1 }

$Host.UI.RawUI.WindowTitle = "ITANA: sign in for $Game"
Write-Host "`nSign in for $Game" -ForegroundColor Cyan
if (-not $needs) { Read-Host "`nThis game needs no login. Press Enter to close"; exit }
Write-Host @"

Before you start:
 - This is not an official way to read the game. It may be against the rules of the
   game or its website, and nobody can promise that your account won't be affected.
 - The login works like a password. It is saved only on this PC, encrypted by Windows
   for your user, and sent only to the game's own website.

How to find it:
 1. Open https://$($needs[0].Site) in your browser and sign in.
 2. Press F12, open the Application tab (Storage in Firefox), then Cookies.
 3. Copy the value of each cookie named below and paste it here with a right-click.
    It stays hidden while you paste. Press Enter without a value to stop.

"@
foreach ($need in $needs) {
    $secure = Read-Host "$($need.Cookie) from $($need.Site)" -AsSecureString
    $value = (New-Object Net.NetworkCredential('', $secure)).Password.Trim()
    if (-not $value) { Read-Host "`nStopped. Press Enter to close"; exit }
    Save-Secret $need.Key $value
}
# What was looked up with an older login.
Get-ChildItem -LiteralPath (Join-Path $PSScriptRoot 'logins') -Filter 'cache_*.txt' | Remove-Item
Write-Host "`nSaved. Open the Games page in ITANA again to see your numbers." -ForegroundColor Green
Read-Host 'Press Enter to close'
