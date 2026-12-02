function Invoke-BlazeCoreGit {
    param([string[]]$Arguments)

    & git @Arguments | Write-Host
    if ($LASTEXITCODE -ne 0) { throw "BlazeCore Git step failed: $($Arguments[0])." }
}

function Get-BlazeCoreSource {
    param([string]$Repository, [string]$Work, [Collections.IDictionary]$ReleasePin)

    $revision = if ($ReleasePin) { $ReleasePin['commit'] } else { '10512be664e2100bb4a0ad3bb95f6c70a184ee2d' }
    $source = Join-Path $Work 'blazecore-source'
    if (-not (Test-Path -LiteralPath $source)) {
        Invoke-BlazeCoreGit @('init', '--quiet', $source)
    }
    $top = & git -C $source rev-parse --show-toplevel
    if ($LASTEXITCODE -ne 0 -or [IO.Path]::GetFullPath($top) -ine $source) {
        throw 'BlazeCore source cache must be a separate Git checkout.'
    }
    $changes = & git --no-optional-locks -C $source status --porcelain --untracked-files=all
    if ($LASTEXITCODE -ne 0 -or $changes) { throw 'BlazeCore source cache must be clean.' }

    $head = & git -C $source rev-parse --verify --quiet HEAD
    if ($LASTEXITCODE -eq 0 -and $head -ceq $revision) { return $source }

    $available = & git -C $source rev-parse --verify --quiet "${revision}^{commit}"
    if ($LASTEXITCODE -ne 0 -or $available -cne $revision) {
        $sibling = Join-Path (Split-Path -Parent $Repository) 'BlazeCore'
        $localRevision = if (Test-Path -LiteralPath (Join-Path $sibling '.git')) {
            & git -C $sibling rev-parse --verify --quiet "${revision}^{commit}"
        }
        $remote = if ($localRevision -ceq $revision) { $sibling } else { 'https://github.com/ArthurKoba/BlazeCore.git' }
        Invoke-BlazeCoreGit @('-C', $source, 'fetch', '--depth=1', '--no-tags', $remote, $revision)
    }
    Invoke-BlazeCoreGit @('-C', $source, 'checkout', '--quiet', '--detach', $revision)
    $head = & git -C $source rev-parse HEAD
    if ($LASTEXITCODE -ne 0 -or $head -cne $revision) { throw 'BlazeCore checkout does not match the pinned source revision.' }
    $source
}
