# Helpers for the game modules. A module starts with:  . "$PSScriptRoot\_tools.ps1"
# Written for the Windows PowerShell 5.1 that every Windows has.

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
Add-Type -AssemblyName System.Net.Http

$script:Logins = Join-Path $PSScriptRoot 'logins'
$script:Browser = 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36'

# ---- The answer. Each of these prints it and ends the module.

# A row for the box. Energy refills by itself; a row without -Energy is a task to finish.
function New-Row([string]$Label, [double]$Now, [double]$Max, [switch]$Energy, [long]$FullAt = 0) {
    $row = [ordered]@{ label = $Label; now = $Now; max = $Max; energy = [bool]$Energy }
    if ($FullAt -gt 0) { $row.full_at = $FullAt }
    $row
}

function Send-Answer($Answer) {
    $json = ConvertTo-Json $Answer -Depth 5 -Compress
    # Plain ASCII, so no console setting can damage it.
    [regex]::Replace($json, '[^\x20-\x7e]', { param($m) '\u{0:x4}' -f [int][char]$m.Value })
    exit
}

function Send-Game([array]$Rows) { Send-Answer ([ordered]@{ name = $GameName; color = $GameColor; rows = $Rows }) }

function Send-Problem([string]$Text) { Send-Answer ([ordered]@{ name = $GameName; color = $GameColor; problem = $Text }) }

# Shows "Click to sign in" in the box.
function Send-SignIn { Send-Answer ([ordered]@{ name = $GameName; color = $GameColor; problem = 'Not signed in'; login = $true }) }

# For anything that goes wrong and isn't handled. Every module has a trap line for it.
function Send-Failure { Send-Problem "Can't read, trying again later" }

# ---- Logins. Windows encrypts them for this user on this PC.

function Save-Secret([string]$Name, [string]$Value) {
    $null = New-Item -ItemType Directory -Force $script:Logins
    ConvertTo-SecureString $Value -AsPlainText -Force | ConvertFrom-SecureString | Set-Content (Join-Path $script:Logins "$Name.txt") -Encoding ASCII
}

# Empty if it was never saved, or was saved by another user or PC.
function Read-Secret([string]$Name) {
    $file = Join-Path $script:Logins "$Name.txt"
    if (-not (Test-Path -LiteralPath $file)) { return '' }
    try {
        $secure = ConvertTo-SecureString (Get-Content -LiteralPath $file -Raw).Trim()
        (New-Object Net.NetworkCredential('', $secure)).Password
    } catch { '' }
}

# A login the module can't work without.
function Get-Login([string]$Name) {
    $value = Read-Secret $Name
    if (-not $value) { Send-SignIn }
    $value
}

# ---- Web requests and signatures.

# Returns Status and Json. Redirects are not followed, so a login never reaches another site.
function Get-Web([string]$Url, [hashtable]$Headers = @{}) {
    if (-not $Url.StartsWith('https://')) { throw 'Only https addresses are allowed' }
    $handler = New-Object Net.Http.HttpClientHandler
    $handler.UseCookies = $false
    $handler.AllowAutoRedirect = $false
    $client = New-Object Net.Http.HttpClient($handler)
    $client.Timeout = [TimeSpan]::FromSeconds(12)
    $request = New-Object Net.Http.HttpRequestMessage([Net.Http.HttpMethod]::Get, $Url)
    if (-not $Headers.ContainsKey('User-Agent')) { $null = $request.Headers.TryAddWithoutValidation('User-Agent', $script:Browser) }
    foreach ($name in $Headers.Keys) { $null = $request.Headers.TryAddWithoutValidation($name, [string]$Headers[$name]) }
    try {
        $response = $client.SendAsync($request).GetAwaiter().GetResult()
        $text = [Text.Encoding]::UTF8.GetString($response.Content.ReadAsByteArrayAsync().GetAwaiter().GetResult())
        $json = $null
        try { $json = $text | ConvertFrom-Json } catch { }
        [pscustomobject]@{ Status = [int]$response.StatusCode; Json = $json }
    } finally { $client.Dispose() }
}

function Get-UnixTime { [DateTimeOffset]::UtcNow.ToUnixTimeSeconds() }

function ConvertTo-Hex([byte[]]$Bytes) { -join ($Bytes | ForEach-Object { $_.ToString('x2') }) }

function Get-Md5([string]$Text) {
    ConvertTo-Hex ([Security.Cryptography.MD5]::Create().ComputeHash([Text.Encoding]::UTF8.GetBytes($Text)))
}

function Get-HmacSha256([string]$Text, [string]$Key) {
    $hmac = New-Object Security.Cryptography.HMACSHA256(, [Text.Encoding]::UTF8.GetBytes($Key))
    ConvertTo-Hex ($hmac.ComputeHash([Text.Encoding]::UTF8.GetBytes($Text)))
}
