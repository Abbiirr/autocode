$ErrorActionPreference = "Stop"
$repo = Split-Path $PSScriptRoot -Parent
$server = Join-Path $repo "tools\windows-mcp\server.ps1"
$policy = Join-Path $repo "tools\windows-mcp\policy.json"
$workspace = Join-Path ([IO.Path]::GetTempPath()) ("autocode-windows-mcp-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $workspace | Out-Null

try {
    $requests = @(
        '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"contract","version":"1"}}}',
        '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}',
        '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"computer_status","arguments":{}}}',
        '{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"computer_inspect","arguments":{"app":"powershell"}}}'
    )
    $raw = $requests | powershell.exe -NoProfile -File $server -Workspace $workspace -Policy $policy
    if ($LASTEXITCODE -ne 0) { throw "Windows MCP server exited $LASTEXITCODE" }
    $responses = @($raw | ForEach-Object { $_ | ConvertFrom-Json })
    if ($responses.Count -ne 4) { throw "expected four JSON-RPC responses, got $($responses.Count)" }
    if ($responses[0].result.serverInfo.name -ne "autocode-windows-computer") { throw "initialize contract mismatch" }

    $tools = @($responses[1].result.tools)
    $names = @($tools | ForEach-Object name)
    foreach ($required in @("computer_status", "computer_list_apps", "computer_inspect", "computer_screenshot")) {
        if ($names -notcontains $required) { throw "missing tool $required" }
    }
    foreach ($disabled in @("computer_prepare_action", "computer_execute_action")) {
        if ($names -contains $disabled) { throw "unsafe mutation tool must not be advertised: $disabled" }
    }
    if ($responses[2].result.isError) { throw "status unexpectedly failed" }
    if (-not $responses[3].result.isError) { throw "disallowed application was not blocked" }
    if ($responses[3].result.content[0].text -notmatch "allowlist") { throw "allowlist denial was not explicit" }

    $audit = Join-Path $workspace ".auto\computer-use\audit.jsonl"
    if (-not (Test-Path -LiteralPath $audit -PathType Leaf)) { throw "denied action was not audited" }
    "WINDOWS_MCP_CONTRACT_OK tools=$($tools.Count) mutations=disabled hard_deny=pass audit=pass"
}
finally {
    if ($workspace.StartsWith([IO.Path]::GetTempPath(), [StringComparison]::OrdinalIgnoreCase)) {
        Remove-Item -LiteralPath $workspace -Recurse -Force -ErrorAction SilentlyContinue
    }
}
