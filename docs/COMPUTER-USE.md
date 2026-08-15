# Autocode computer use

## Implemented architecture

```text
Autocode Agent
  |-- native stdio MCP client and effect broker
  |-- Playwright MCP (isolated browser, accessibility snapshots, image output omitted)
  `-- Autocode Windows MCP
        |-- application allowlist
        |-- UI Automation inspection
        |-- bounded application-window screenshots
        |-- hard CAPTCHA and credential-field refusal
        |-- emergency stop and JSONL audit trail
        `-- mutation tools disabled pending a guarded approval broker
```

The Windows provider is `tools/windows-mcp/server.ps1`. Project registration is in
`.autocode.toml`; its fail-closed policy is `tools/windows-mcp/policy.json`.

## Why UI Automation comes first

Microsoft describes UI Automation as the Windows accessibility and automated-testing framework
for discovering UI elements and invoking their supported control patterns. It is more reliable and
auditable than guessing screen coordinates. Synthetic input remains a future fallback: Windows
documents that `SendInput` is constrained by User Interface Privilege Isolation and can only inject
into applications at an equal or lower integrity level.

Sources:

- Microsoft [UI Automation](https://learn.microsoft.com/en-us/dotnet/framework/ui-automation/)
- Microsoft [UI Automation client interfaces](https://learn.microsoft.com/en-us/windows/win32/winauto/uiauto-entry-uiautoclientinterfaces)
- Microsoft [`SendInput` and UIPI](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput)
- Microsoft [Windows screen capture](https://learn.microsoft.com/en-us/windows/uwp/audio-video-camera/screen-capture)
- MCP [security and consent principles](https://modelcontextprotocol.io/specification/2025-03-26/index)
- OpenAI [Codex use cases](https://developers.openai.com/codex/use-cases)
- Microsoft [Playwright MCP](https://github.com/microsoft/playwright-mcp/blob/main/README.md)

## Windows tools

| Tool | Behavior |
|---|---|
| `computer_status` | Reports stop state, policy, audit location, and hard blocks. |
| `computer_list_apps` | Lists only visible processes in `allowed_apps`. |
| `computer_inspect` | Returns a bounded accessibility tree with names, automation IDs, types, state, password flags, and rectangles. |
| `computer_screenshot` | Captures only the selected allowlisted application window into `.auto/computer-use/screenshots`. |

The default allowlist contains only `notepad`. Add process names deliberately to
`tools/windows-mcp/policy.json`; an empty allowlist prevents startup.

## Mutation boundary

The previously implemented prepare/approve/execute flow stored its pending request and approval
marker below `.auto/computer-use`. That directory is writable by repository tools and commands, so
the model could forge approval or change an action after a human reviewed it. Those mutation tools
are now neither advertised nor dispatched. Invoke, Value, click, keyboard, and restricted-YOLO
execution stay disabled until a guarded out-of-band broker binds human approval to the exact action.

Emergency controls are human-local commands:

```text
/computer stop
/computer resume
```

`stop` creates a sentinel checked before inspection, screenshots, preparation, and execution.
`resume` removes only that sentinel; it does not relax any policy.

## Hard rules

- CAPTCHA/challenge controls remain prohibited for any future mutation broker.
- Password, OTP, card-number, CVV/CVC, security-code, and UIA password fields are refused.
- Purchase, submission, send, publish, delete, transfer, and confirmation controls remain outside
  the observation-only provider surface.
- Applications outside the allowlist are invisible to the provider.
- Screenshots are scoped to the chosen application window, not the full desktop.
- Every capture, denial, and failure is appended to
  `.auto/computer-use/audit.jsonl` without typed values.

These controls reduce risk but are not a security boundary against a compromised same-user Windows
desktop or malicious accessibility provider.

## Browser status

The locally installed `@playwright/mcp` is registered in isolated mode. It returns full
accessibility snapshots and omits image responses because Autocode's current gateway messages are
text-only. Read-only browser observations are available through MCP.

Playwright's own documentation explicitly says its origin allow/block settings are not a security
boundary and do not cover redirects. Consequently, Autocode does **not** claim hard website
allowlisting or safe autonomous browser mutations yet. Playwright tools marked destructive remain
under Autocode's ordinary effect staging; `server_enforced_approval` is deliberately disabled for
that server. A guarded browser proxy or browser-specific retryable approval broker is the next
required slice before enabling autonomous navigation, click, type, upload, or JavaScript tools.

## Model and image limitation

The gateway currently sends text messages and tool calls, not multimodal image parts. MCP image
content is therefore not a reliable visual input for the local Fara route. The Windows provider
returns structured UI data alongside a screenshot artifact path, and Playwright is configured to
prefer accessibility snapshots. Native image blocks and model capability negotiation remain future
work.

## Verification

```powershell
powershell.exe -NoProfile -File tests\windows_mcp_contract.ps1
cargo check --all-targets -j 1
```

The contract test performs no desktop actions. A live acceptance check also verified discovery of a
disposable Notepad window, a structured UI Automation response, and a bounded 1438x673 PNG capture;
the exact Notepad process was then closed.
