# trace-view

Shared typed presentation contract leaf for simIR trace views.

The crate owns filter masks, deterministic event-field text rendering, and typed
trace/selection/view/action/evidence/capability projections with canonical JSON output,
plus bounded page/cursor metadata and stable error codes/hints for MCP tool responses.
It contains no execution, host I/O, observer mutation, or external dependencies; rendered
text is presentation only and is never parsed back. See [ADR 0073](../../docs/adr/0073-agent-mcp-workbench-and-direct-manipulation-gui-boundary.md)
and [TOOL-07](../../docs/ISSUES.md#tool-07).
