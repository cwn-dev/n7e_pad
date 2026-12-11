<#
Forgejo API helper for the start-work skill. Keep this file ASCII (CLAUDE.md section 3).

  forgejo.ps1 issue   -Number 42                    issue + comments, as JSON
  forgejo.ps1 pull    -Number 42                    PR + branches, comments, reviews and their line comments, as JSON
  forgejo.ps1 comment -Number 42 -BodyFile c.md     post a comment, prints its URL
                      [-Attach a.png,b.png]         ... with these images uploaded to it, shown at its end
  forgejo.ps1 prs     -Head issue-42-foo            open PRs from that branch, as JSON
  forgejo.ps1 pr      -Head issue-42-foo -Base main -Title "..." -BodyFile b.md
                                                    open a PR, prints its URL

The token comes from $env:FORGEJO_TOKEN (the user's environment) and is never printed.
The server comes from $env:FORGEJO_URL, else from the origin remote's host (see below).
Body files are read as UTF-8 and sent as UTF-8 bytes, because PowerShell 5.1 would
otherwise mangle non-ASCII text in a string body.
#>
param(
    [Parameter(Mandatory = $true, Position = 0)]
    [ValidateSet('issue', 'pull', 'comment', 'prs', 'pr')]
    [string]$Action,
    [int]$Number,
    [string]$BodyFile,
    [string]$Head,
    [string]$Base = 'main',
    [string]$Title,
    [string[]]$Attach
)

$ErrorActionPreference = 'Stop'

# The server's address is never written in the repo. FORGEJO_URL (e.g. https://forgejo.example)
# wins; otherwise the host comes from the origin remote, which must be ssh://git@<host>/<owner>/<repo>.git,
# git@<host>:<owner>/<repo>.git or https://<host>/<owner>/<repo>.git. Owner and repo always come from origin.
$origin = (& git -C $PSScriptRoot remote get-url origin 2>$null)
if (-not $origin -or $origin -notmatch '^(?:ssh://)?(?:[^@/]+@)?(?:https?://)?([^/:]+)(?::\d+)?[:/]([^/]+)/([^/]+?)(?:\.git)?/?$') {
    Write-Error 'Could not read owner/repo from the origin remote (git remote get-url origin).'
    exit 2
}
$hostName = $Matches[1]; $owner = $Matches[2]; $repo = $Matches[3]
# Not $base: PowerShell names ignore case, so it would overwrite -Base.
$server = [Environment]::GetEnvironmentVariable('FORGEJO_URL', 'Process')
if (-not $server) { $server = [Environment]::GetEnvironmentVariable('FORGEJO_URL', 'User') }
if (-not $server) { $server = "https://$hostName" }
$api = "$($server.TrimEnd('/'))/api/v1/repos/$owner/$repo"

$token = [Environment]::GetEnvironmentVariable('FORGEJO_TOKEN', 'Process')
if (-not $token) { $token = [Environment]::GetEnvironmentVariable('FORGEJO_TOKEN', 'User') }
if (-not $token) {
    Write-Error 'FORGEJO_TOKEN is not set. The user sets it as a User environment variable (a token of the Forgejo user claude, scopes issue and repository read/write).'
    exit 2
}
$headers = @{ Authorization = "token $token"; Accept = 'application/json' }

function Invoke-Forgejo([string]$Method, [string]$Path, $Body) {
    $req = @{ Method = $Method; Uri = "$api$Path"; Headers = $headers; UseBasicParsing = $true }
    if ($null -ne $Body) {
        $json = $Body | ConvertTo-Json -Depth 5 -Compress
        $req.Body = [Text.Encoding]::UTF8.GetBytes($json)
        $req.ContentType = 'application/json; charset=utf-8'
    }
    try {
        $r = Invoke-WebRequest @req
    } catch {
        $msg = $_.Exception.Message
        if ($_.Exception.Response) {
            $code = [int]$_.Exception.Response.StatusCode
            $msg = "HTTP $code from $Method $Path"
        }
        Write-Error $msg
        exit 1
    }
    # Decode as UTF-8 ourselves: 5.1 may guess another charset.
    $text = [Text.Encoding]::UTF8.GetString($r.RawContentStream.ToArray())
    # 5.1's ConvertFrom-Json emits a JSON array as one object; returning it from a variable unrolls it,
    # so a list comes back as its items (and an empty one as nothing, not one $null).
    if ($text) { $o = $text | ConvertFrom-Json; return $o }
}

# Uploads a file to a comment (multipart, which Invoke-WebRequest can't send in 5.1); returns its URL.
function Add-Attachment([long]$CommentId, [string]$File) {
    Add-Type -AssemblyName System.Net.Http
    $path = (Resolve-Path $File).Path
    $client = New-Object Net.Http.HttpClient
    $client.DefaultRequestHeaders.Add('Authorization', "token $token")
    $form = New-Object Net.Http.MultipartFormDataContent
    $form.Add((New-Object Net.Http.ByteArrayContent (, [IO.File]::ReadAllBytes($path))), 'attachment', [IO.Path]::GetFileName($path))
    try {
        $r = $client.PostAsync("$api/issues/comments/$CommentId/assets", $form).Result
        if (-not $r.IsSuccessStatusCode) { Write-Error "HTTP $([int]$r.StatusCode) uploading $([IO.Path]::GetFileName($path))"; exit 1 }
        return ($r.Content.ReadAsStringAsync().Result | ConvertFrom-Json).browser_download_url
    } finally { $client.Dispose() }
}

function Read-Body {
    if (-not $BodyFile) { Write-Error '-BodyFile is required'; exit 2 }
    return [IO.File]::ReadAllText((Resolve-Path $BodyFile), (New-Object Text.UTF8Encoding $false))
}

function Write-Utf8([string]$s) {
    $out = [Console]::OutputEncoding
    [Console]::OutputEncoding = New-Object Text.UTF8Encoding $false
    [Console]::Out.Write($s + "`n")
    [Console]::OutputEncoding = $out
}

switch ($Action) {
    'issue' {
        $i = Invoke-Forgejo GET "/issues/$Number"
        $c = @(Invoke-Forgejo GET "/issues/$Number/comments")
        $result = [ordered]@{
            number   = $i.number
            title    = $i.title
            state    = $i.state
            is_pr    = [bool]$i.pull_request
            author   = $i.user.login
            labels   = @($i.labels | Where-Object { $_ } | ForEach-Object { $_.name })
            assignees = @($i.assignees | Where-Object { $_ } | ForEach-Object { $_.login })
            milestone = $i.milestone.title
            url      = $i.html_url
            body     = $i.body
            comments = @($c | ForEach-Object { [ordered]@{ author = $_.user.login; created = $_.created_at; body = $_.body } })
        }
        Write-Utf8 ($result | ConvertTo-Json -Depth 5)
    }
    'pull' {
        $p = Invoke-Forgejo GET "/pulls/$Number"
        $c = @(Invoke-Forgejo GET "/issues/$Number/comments")
        $reviews = @(Invoke-Forgejo GET "/pulls/$Number/reviews" | ForEach-Object {
            $inline = @()
            if ($_.comments_count) {
                $inline = @(Invoke-Forgejo GET "/pulls/$Number/reviews/$($_.id)/comments" | ForEach-Object {
                    [ordered]@{ path = $_.path; line = $_.position; created = $_.created_at; body = $_.body; diff_hunk = $_.diff_hunk } })
            }
            [ordered]@{ author = $_.user.login; state = $_.state; submitted = $_.submitted_at; body = $_.body; comments = $inline }
        })
        $result = [ordered]@{
            number    = $p.number
            title     = $p.title
            state     = $p.state
            merged    = [bool]$p.merged
            author    = $p.user.login
            head      = $p.head.ref
            head_repo = $p.head.repo.full_name
            base      = $p.base.ref
            base_repo = $p.base.repo.full_name
            url       = $p.html_url
            body      = $p.body
            comments  = @($c | ForEach-Object { [ordered]@{ author = $_.user.login; created = $_.created_at; body = $_.body } })
            reviews   = $reviews
        }
        Write-Utf8 ($result | ConvertTo-Json -Depth 6)
    }
    'comment' {
        $body = Read-Body
        $r = Invoke-Forgejo POST "/issues/$Number/comments" @{ body = $body }
        if ($Attach) {
            # Files attach to a comment that exists, so post first, then add the images to its text.
            $imgs = @($Attach | ForEach-Object { "![$([IO.Path]::GetFileNameWithoutExtension($_))]($(Add-Attachment $r.id $_))" })
            [void](Invoke-Forgejo PATCH "/issues/comments/$($r.id)" @{ body = "$body`n`n$($imgs -join "`n`n")" })
        }
        Write-Utf8 $r.html_url
    }
    'prs' {
        $all = @(Invoke-Forgejo GET '/pulls?state=open&limit=50')
        $mine = @($all | Where-Object { $_.head.ref -eq $Head } | ForEach-Object { [ordered]@{ number = $_.number; title = $_.title; url = $_.html_url; base = $_.base.ref } })
        Write-Utf8 (ConvertTo-Json -InputObject $mine -Depth 3)
    }
    'pr' {
        if (-not $Head -or -not $Title) { Write-Error '-Head and -Title are required'; exit 2 }
        $r = Invoke-Forgejo POST '/pulls' @{ head = $Head; base = $Base; title = $Title; body = (Read-Body) }
        Write-Utf8 $r.html_url
    }
}
