param(
    [Parameter(Mandatory = $false)][string]$Workspace = ".",
    [Parameter(Mandatory = $false)][string]$Policy = "policy.json"
)

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
$Workspace = [IO.Path]::GetFullPath($Workspace)
if (-not [IO.Path]::IsPathRooted($Policy)) { $Policy = Join-Path $PSScriptRoot $Policy }
$Policy = [IO.Path]::GetFullPath($Policy)
$StateRoot = Join-Path $Workspace ".auto\computer-use"
$PendingRoot = Join-Path $StateRoot "pending"
$ShotRoot = Join-Path $StateRoot "screenshots"
$AuditPath = Join-Path $StateRoot "audit.jsonl"
$StopPath = Join-Path $StateRoot "STOP"
New-Item -ItemType Directory -Force -Path $PendingRoot, $ShotRoot | Out-Null

if (-not (Test-Path -LiteralPath $Policy -PathType Leaf)) {
    throw "Windows computer-use policy not found: $Policy"
}
$PolicyData = Get-Content -LiteralPath $Policy -Raw | ConvertFrom-Json
if (-not $PolicyData.allowed_apps -or @($PolicyData.allowed_apps).Count -eq 0) {
    throw "Windows computer-use policy must contain a non-empty allowed_apps list"
}

Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class AutocodeNativeInput {
    [DllImport("user32.dll", SetLastError = true)]
    private static extern void mouse_event(uint flags, uint dx, uint dy, uint data, UIntPtr extraInfo);
    public static void LeftClick() {
        mouse_event(0x0002, 0, 0, 0, UIntPtr.Zero);
        mouse_event(0x0004, 0, 0, 0, UIntPtr.Zero);
    }
}
"@

function Write-Protocol($Value) {
    [Console]::Out.WriteLine(($Value | ConvertTo-Json -Depth 24 -Compress))
    [Console]::Out.Flush()
}

function Write-Audit([string]$Tool, [string]$Outcome, $Details) {
    $record = [ordered]@{
        timestamp = [DateTimeOffset]::UtcNow.ToString("o")
        tool = $Tool
        outcome = $Outcome
        details = $Details
    }
    Add-Content -LiteralPath $AuditPath -Value ($record | ConvertTo-Json -Depth 10 -Compress) -Encoding UTF8
}

function Tool-Result($Value, [bool]$IsError = $false) {
    $text = if ($Value -is [string]) { $Value } else { $Value | ConvertTo-Json -Depth 16 -Compress }
    return @{ content = @(@{ type = "text"; text = $text }); isError = $IsError }
}

function Tool-Definition([string]$Name, [string]$Description, $Schema, [bool]$ReadOnly) {
    $annotations = if ($ReadOnly) {
        @{ readOnlyHint = $true; destructiveHint = $false; openWorldHint = $false; idempotentHint = $true }
    } else {
        @{ readOnlyHint = $false; destructiveHint = $true; openWorldHint = $false; idempotentHint = $false }
    }
    return @{ name = $Name; description = $Description; inputSchema = $Schema; annotations = $annotations }
}

function Normalize-App([string]$App) {
    $raw = if ($null -eq $App) { "" } else { $App }
    $name = [IO.Path]::GetFileNameWithoutExtension($raw).ToLowerInvariant()
    if (-not $name -or $name -notmatch '^[a-z0-9._-]+$') { throw "invalid application name" }
    return $name
}

function Assert-AllowedApp([string]$App) {
    $name = Normalize-App $App
    $allowed = @($PolicyData.allowed_apps | ForEach-Object { (Normalize-App ([string]$_)) })
    if ($allowed -notcontains $name) { throw "application '$name' is not in the computer-use allowlist" }
    return $name
}

function Get-AppProcess([string]$App) {
    $name = Assert-AllowedApp $App
    $process = Get-Process -Name $name -ErrorAction SilentlyContinue |
        Where-Object { $_.MainWindowHandle -ne 0 } |
        Sort-Object StartTime |
        Select-Object -First 1
    if (-not $process) { throw "allowed application '$name' has no visible main window" }
    return $process
}

function Get-AppRoot([string]$App) {
    $process = Get-AppProcess $App
    $root = [System.Windows.Automation.AutomationElement]::FromHandle($process.MainWindowHandle)
    if (-not $root) { throw "UI Automation could not inspect '$($process.ProcessName)'" }
    return @{ process = $process; root = $root }
}

function Get-ElementRecord($Element) {
    try {
        $r = $Element.Current.BoundingRectangle
        return [ordered]@{
            name = $Element.Current.Name
            automation_id = $Element.Current.AutomationId
            control_type = $Element.Current.ControlType.ProgrammaticName
            enabled = $Element.Current.IsEnabled
            offscreen = $Element.Current.IsOffscreen
            password = $Element.Current.IsPassword
            rect = @{ x = [int]$r.X; y = [int]$r.Y; width = [int]$r.Width; height = [int]$r.Height }
        }
    } catch { return $null }
}

function Get-UiElements($Root, [int]$Limit) {
    $walker = [System.Windows.Automation.TreeWalker]::ControlViewWalker
    $queue = New-Object System.Collections.Queue
    $queue.Enqueue($Root)
    $out = New-Object System.Collections.ArrayList
    while ($queue.Count -gt 0 -and $out.Count -lt $Limit) {
        $element = $queue.Dequeue()
        $record = Get-ElementRecord $element
        if ($record) { [void]$out.Add($record) }
        try {
            $child = $walker.GetFirstChild($element)
            while ($child) {
                $queue.Enqueue($child)
                $child = $walker.GetNextSibling($child)
            }
        } catch {}
    }
    return $out.ToArray()
}

function Find-UiElement($Root, [string]$Selector) {
    if (-not $Selector -or $Selector.Length -gt 256) { throw "selector is required and must be <= 256 characters" }
    $walker = [System.Windows.Automation.TreeWalker]::ControlViewWalker
    $queue = New-Object System.Collections.Queue
    $queue.Enqueue($Root)
    $seen = 0
    while ($queue.Count -gt 0 -and $seen -lt [int]$PolicyData.max_tree_elements) {
        $element = $queue.Dequeue(); $seen++
        try {
            if ($element.Current.AutomationId -ieq $Selector -or $element.Current.Name -ieq $Selector) { return $element }
            $child = $walker.GetFirstChild($element)
            while ($child) { $queue.Enqueue($child); $child = $walker.GetNextSibling($child) }
        } catch {}
    }
    throw "UI element '$Selector' was not found within the bounded automation tree"
}

function Test-Term([string]$Text, $Terms) {
    $raw = if ($null -eq $Text) { "" } else { $Text }
    $haystack = $raw.ToLowerInvariant()
    foreach ($term in @($Terms)) {
        if ($haystack.Contains(([string]$term).ToLowerInvariant())) { return $true }
    }
    return $false
}

function Assert-HardGuard($Element, [string]$Selector) {
    $record = Get-ElementRecord $Element
    $description = "$Selector $($record.name) $($record.automation_id) $($record.control_type)"
    if ($record.password) { throw "credential fields are always blocked by the tool server" }
    if (Test-Term $description $PolicyData.blocked_terms) {
        throw "CAPTCHA, credential, payment-card, and verification-code controls are always blocked"
    }
    return $record
}

function Get-Hash([string]$Text) {
    $sha = [Security.Cryptography.SHA256]::Create()
    try { return ([BitConverter]::ToString($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes($Text))).Replace("-", "").ToLowerInvariant()) }
    finally { $sha.Dispose() }
}

function Escape-SendKeys([string]$Text) {
    if ($Text.Length -gt 4096) { throw "synthetic keyboard text is limited to 4096 characters" }
    if ($Text -match '[\x00-\x08\x0B\x0C\x0E-\x1F]') { throw "synthetic keyboard text contains blocked control characters" }
    $builder = New-Object Text.StringBuilder
    foreach ($char in $Text.ToCharArray()) {
        switch ($char) {
            '+' { [void]$builder.Append('{+}') }
            '^' { [void]$builder.Append('{^}') }
            '%' { [void]$builder.Append('{%}') }
            '~' { [void]$builder.Append('{~}') }
            '(' { [void]$builder.Append('{(}') }
            ')' { [void]$builder.Append('{)}') }
            '[' { [void]$builder.Append('{[}') }
            ']' { [void]$builder.Append('{]}') }
            '{' { [void]$builder.Append('{{}') }
            '}' { [void]$builder.Append('{}}') }
            "`n" { [void]$builder.Append('{ENTER}') }
            default { [void]$builder.Append($char) }
        }
    }
    return $builder.ToString()
}

function Assert-Running() {
    if (Test-Path -LiteralPath $StopPath) { throw "computer use is stopped; a human must run /computer resume" }
}

function Prepare-Action($Args) {
    Assert-Running
    $action = [string]$Args.action
    if (@("invoke", "set_value", "click", "send_keys") -notcontains $action) { throw "action must be invoke, set_value, click, or send_keys" }
    $app = Assert-AllowedApp ([string]$Args.app)
    $target = Get-AppRoot $app
    $element = Find-UiElement $target.root ([string]$Args.selector)
    $record = Assert-HardGuard $element ([string]$Args.selector)
    $sensitive = Test-Term "$($Args.selector) $($record.name)" $PolicyData.sensitive_action_terms
    $id = [Guid]::NewGuid().ToString("N")
    $pending = [ordered]@{
        id = $id; created = [DateTimeOffset]::UtcNow.ToString("o"); app = $app
        action = $action; selector = [string]$Args.selector; sensitive = $sensitive
        value_sha256 = if (@("set_value", "send_keys") -contains $action) { Get-Hash ([string]$Args.value) } else { $null }
    }
    $pendingPath = Join-Path $PendingRoot "$id.json"
    Set-Content -LiteralPath $pendingPath -Value ($pending | ConvertTo-Json -Compress) -Encoding UTF8
    $autoApproved = [bool]$PolicyData.yolo -and -not $sensitive
    if ($autoApproved) { Set-Content -LiteralPath (Join-Path $PendingRoot "$id.approved") -Value "restricted-yolo" -Encoding UTF8 }
    Write-Audit "computer_prepare_action" "prepared" @{ id = $id; app = $app; action = $action; selector = $Args.selector; sensitive = $sensitive; auto_approved = $autoApproved }
    return @{ request_id = $id; approved = $autoApproved; sensitive = $sensitive; instruction = if ($autoApproved) { "call computer_execute_action" } else { "human must enter /computer approve $id in the Autocode TUI" } }
}

function Execute-Action($Args) {
    Assert-Running
    $id = [string]$Args.request_id
    if ($id -notmatch '^[a-f0-9]{32}$') { throw "invalid request_id" }
    $pendingPath = Join-Path $PendingRoot "$id.json"
    $approvedPath = Join-Path $PendingRoot "$id.approved"
    if (-not (Test-Path -LiteralPath $pendingPath -PathType Leaf)) { throw "pending action not found" }
    if (-not (Test-Path -LiteralPath $approvedPath -PathType Leaf)) { throw "action is awaiting explicit human approval" }
    $pending = Get-Content -LiteralPath $pendingPath -Raw | ConvertFrom-Json
    $age = [DateTimeOffset]::UtcNow - [DateTimeOffset]::Parse([string]$pending.created)
    if ($age.TotalSeconds -gt [int]$PolicyData.approval_ttl_seconds) { throw "approval expired" }
    $target = Get-AppRoot ([string]$pending.app)
    $element = Find-UiElement $target.root ([string]$pending.selector)
    [void](Assert-HardGuard $element ([string]$pending.selector))

    if ($pending.action -eq "invoke") {
        $pattern = $null
        if (-not $element.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$pattern)) {
            throw "target does not support the UI Automation Invoke pattern"
        }
        $pattern.Invoke()
    } elseif ($pending.action -eq "set_value") {
        $value = [string]$Args.value
        if ((Get-Hash $value) -ne [string]$pending.value_sha256) { throw "value does not match the human-approved action" }
        $pattern = $null
        if (-not $element.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern, [ref]$pattern)) {
            throw "target does not support the UI Automation Value pattern"
        }
        if ($pattern.Current.IsReadOnly) { throw "target value is read-only" }
        $pattern.SetValue($value)
    } elseif ($pending.action -eq "click") {
        $record = Get-ElementRecord $element
        if (-not $record.enabled -or $record.offscreen -or $record.rect.width -le 0 -or $record.rect.height -le 0) {
            throw "target is not a visible enabled click target"
        }
        $x = [int]($record.rect.x + ($record.rect.width / 2))
        $y = [int]($record.rect.y + ($record.rect.height / 2))
        [System.Windows.Forms.Cursor]::Position = New-Object Drawing.Point($x, $y)
        [AutocodeNativeInput]::LeftClick()
    } elseif ($pending.action -eq "send_keys") {
        $value = [string]$Args.value
        if ((Get-Hash $value) -ne [string]$pending.value_sha256) { throw "value does not match the human-approved action" }
        $element.SetFocus()
        [System.Windows.Forms.SendKeys]::SendWait((Escape-SendKeys $value))
    }
    Remove-Item -LiteralPath $approvedPath, $pendingPath -Force
    Write-Audit "computer_execute_action" "executed" @{ id = $id; app = $pending.app; action = $pending.action; selector = $pending.selector; value = if ($pending.action -eq "set_value") { "[redacted]" } else { $null } }
    return @{ request_id = $id; executed = $true; action = $pending.action; app = $pending.app; selector = $pending.selector }
}

$tools = @(
    Tool-Definition "computer_status" "Report the local Windows computer-use server state and hard guardrails." @{ type="object"; properties=@{}; additionalProperties=$false } $true
    Tool-Definition "computer_list_apps" "List visible allowlisted Windows applications. Never lists disallowed apps." @{ type="object"; properties=@{}; additionalProperties=$false } $true
    Tool-Definition "computer_inspect" "Return a bounded structured UI Automation tree for one allowlisted app." @{ type="object"; properties=@{ app=@{type="string"}; max_elements=@{type="integer";minimum=1;maximum=500} }; required=@("app"); additionalProperties=$false } $true
    Tool-Definition "computer_screenshot" "Capture one allowlisted app window to a workspace artifact and return its path and dimensions." @{ type="object"; properties=@{ app=@{type="string"} }; required=@("app"); additionalProperties=$false } $true
)

while (($line = [Console]::In.ReadLine()) -ne $null) {
    try {
        $request = $line | ConvertFrom-Json
        if ($null -eq $request.id) { continue }
        $result = switch ([string]$request.method) {
            "initialize" { @{ protocolVersion="2025-11-25"; capabilities=@{tools=@{}}; serverInfo=@{name="autocode-windows-computer";version="0.1.0"} } }
            "ping" { @{} }
            "tools/list" { @{ tools=$tools } }
            "tools/call" {
                $name = [string]$request.params.name
                $args = $request.params.arguments
                try {
                    $value = switch ($name) {
                        "computer_status" { @{ stopped=(Test-Path -LiteralPath $StopPath); allowed_apps=@($PolicyData.allowed_apps); yolo=[bool]$PolicyData.yolo; hard_blocks=@("captcha","credential fields","payment-card fields","verification codes"); audit_path=$AuditPath } }
                        "computer_list_apps" {
                            $visible = foreach ($app in @($PolicyData.allowed_apps)) {
                                Get-Process -Name (Normalize-App ([string]$app)) -ErrorAction SilentlyContinue | Where-Object MainWindowHandle -ne 0 | ForEach-Object { @{ app=$_.ProcessName; pid=$_.Id; title=$_.MainWindowTitle } }
                            }
                            @{ apps=@($visible) }
                        }
                        "computer_inspect" {
                            Assert-Running
                            $target = Get-AppRoot ([string]$args.app)
                            $limit = if ($args.max_elements) { [Math]::Min([int]$args.max_elements, [int]$PolicyData.max_tree_elements) } else { [int]$PolicyData.max_tree_elements }
                            @{ app=$target.process.ProcessName; pid=$target.process.Id; elements=@(Get-UiElements $target.root $limit); truncated=($limit -le (Get-UiElements $target.root ($limit + 1)).Count) }
                        }
                        "computer_screenshot" {
                            Assert-Running
                            $target = Get-AppRoot ([string]$args.app)
                            $r = $target.root.Current.BoundingRectangle
                            if ($r.Width -le 0 -or $r.Height -le 0) { throw "application window has no capturable bounds" }
                            $file = Join-Path $ShotRoot ("{0}-{1}.png" -f [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds(), $target.process.ProcessName)
                            $bitmap = New-Object Drawing.Bitmap ([int]$r.Width), ([int]$r.Height)
                            $graphics = [Drawing.Graphics]::FromImage($bitmap)
                            try { $graphics.CopyFromScreen([int]$r.X,[int]$r.Y,0,0,$bitmap.Size); $bitmap.Save($file,[Drawing.Imaging.ImageFormat]::Png) }
                            finally { $graphics.Dispose(); $bitmap.Dispose() }
                            Write-Audit "computer_screenshot" "captured" @{ app=$target.process.ProcessName; path=$file; width=[int]$r.Width; height=[int]$r.Height }
                            @{ app=$target.process.ProcessName; path=$file; width=[int]$r.Width; height=[int]$r.Height; note="Use the structured UI tree when the model endpoint cannot consume images." }
                        }
                        default { throw "unknown computer-use tool: $name" }
                    }
                    Tool-Result $value
                } catch {
                    Write-Audit $name "denied_or_failed" @{ error=$_.Exception.Message }
                    Tool-Result $_.Exception.Message $true
                }
            }
            default { throw "method not found" }
        }
        Write-Protocol @{ jsonrpc="2.0"; id=$request.id; result=$result }
    } catch {
        Write-Protocol @{ jsonrpc="2.0"; id=if($request){$request.id}else{$null}; error=@{code=-32603;message=$_.Exception.Message} }
    }
}
