//! `winisland-hook.exe` — the fail-open bridge between agent hooks and the
//! WinIsland core.
//!
//! Invoked by Codex / Antigravity hooks:
//! `winisland-hook --source codex [--event PermissionRequest]`
//!
//! It reads the hook JSON from stdin, normalises it into a WinIsland event,
//! sends it over the per-user named pipe and — for Codex `PermissionRequest` —
//! waits for the user's decision and renders it in Codex's stdout contract.
//!
//! Hard rules:
//! * Never block an agent when WinIsland is not running: exit 0 and print
//!   nothing (Codex) or the documented pass-through JSON (Antigravity).
//! * Never print anything to stdout for Codex except a well-formed decision.
//! * Startup and forwarding overhead stays in the low tens of milliseconds.

#![cfg_attr(not(test), windows_subsystem = "windows")]

use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::Duration;
use uuid::Uuid;
use winisland_core::paths;
use winisland_core::protocol::*;

const MAX_STDIN_BYTES: u64 = 2 * 1024 * 1024;
/// How long Codex `PermissionRequest` may wait for a human decision (59 min).
/// The installed hook config allows 3600 s, leaving a safety margin.
const DEFAULT_CODEX_WAIT_MS: u64 = 3_550_000;
/// Established connection + acknowledgement budget for one event.
const ACK_TIMEOUT_MS: u64 = 1_500;

#[derive(Debug, Default, Clone)]
struct Args {
    source: Option<String>,
    event: Option<String>,
    pipe: Option<String>,
    timeout_ms: Option<u64>,
    help: bool,
    version: bool,
}

fn parse_args<I: Iterator<Item = String>>(mut it: I) -> Args {
    let mut args = Args::default();
    while let Some(arg) = it.next() {
        let (flag, inline) = match arg.split_once('=') {
            Some((k, v)) if k.starts_with("--") => (k.to_string(), Some(v.to_string())),
            _ => (arg.clone(), None),
        };
        let value = |it: &mut I| inline.clone().or_else(|| it.next());
        match flag.as_str() {
            "--source" => args.source = value(&mut it),
            "--event" => args.event = value(&mut it),
            "--pipe" => args.pipe = value(&mut it),
            "--timeout-ms" => args.timeout_ms = value(&mut it).and_then(|v| v.parse::<u64>().ok()),
            "--help" | "-h" => args.help = true,
            "--version" | "-V" => args.version = true,
            // Hook runners may append unknown arguments in the future; ignore them.
            _ => {}
        }
    }
    args
}

fn usage() -> &'static str {
    "winisland-hook — forward agent hook events to WinIsland\n\n\
     USAGE:\n    winisland-hook --source <codex|antigravity> [--event <HookEvent>] [--pipe <name>] [--timeout-ms <n>]\n\n\
     Reads one hook JSON object from stdin. Always exits 0 (fail-open).\n"
}

fn read_stdin_limited() -> String {
    use std::io::Read;
    let mut buf = Vec::new();
    let stdin = std::io::stdin();
    let _ = stdin.lock().take(MAX_STDIN_BYTES).read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).to_string()
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args = parse_args(std::env::args().skip(1));
    if args.help {
        print!("{}", usage());
        return;
    }
    if args.version {
        println!("winisland-hook {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let source = args
        .source
        .as_deref()
        .map(AgentSource::parse_lenient)
        .unwrap_or(AgentSource::Unknown);
    if source == AgentSource::Unknown {
        // Nothing we know how to translate: stay out of the agent's way.
        return;
    }
    let input = read_stdin_limited();
    let pipe_name = args
        .pipe
        .clone()
        .or_else(|| std::env::var("WINISLAND_PIPE").ok().filter(|s| !s.trim().is_empty()))
        .unwrap_or_else(paths::default_pipe_name);
    if let Some(out) = run_hook(source, args.event.as_deref(), args.timeout_ms, &input, &pipe_name).await {
        print!("{out}");
        use std::io::Write;
        let _ = std::io::stdout().flush();
    }
}

// ---------------------------------------------------------------------------
// Planning: raw agent payload -> normalised event + stdout fallback
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct HookPlan {
    event: Event,
    blocking: bool,
    wait_ms: u64,
    /// Output to use when no decision comes back (Antigravity pass-through, or none for Codex).
    fallback_stdout: Option<String>,
}

fn nonempty(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn nonempty_pointer(v: &Value, pointer: &str) -> Option<String> {
    v.pointer(pointer)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn captured_env() -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for key in CAPTURED_ENV_VARS {
        if let Ok(value) = std::env::var(key) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                out.insert((*key).to_string(), cap_chars(trimmed, 1024));
            }
        }
    }
    out
}

fn cap_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn truncate_ws(text: &str, max: usize) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    cap_chars(&collapsed, max)
}

fn pick_string<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for key in keys {
        if let Some(Value::String(s)) = v.get(key) {
            if !s.trim().is_empty() {
                return Some(s);
            }
        }
    }
    None
}

fn summarize_input(name: &str, input: Option<&Value>) -> String {
    match input {
        Some(Value::String(s)) => truncate_ws(s, 140),
        Some(v @ Value::Object(_)) => {
            const KEYS: &[&str] = &[
                "command", "cmd", "CommandLine", "commandLine", "toolSummary", "file_path", "path", "Path",
                "query", "prompt", "Prompt", "pattern", "url", "description",
            ];
            if let Some(s) = pick_string(v, KEYS) {
                return truncate_ws(s, 140);
            }
            serde_json::to_string(v).map(|s| cap_chars(&s, 120)).unwrap_or_else(|_| name.to_string())
        }
        _ => name.to_string(),
    }
}

fn command_text(input: Option<&Value>) -> Option<String> {
    match input? {
        Value::Null => None,
        Value::String(s) => Some(cap_chars(s, 60_000)),
        Value::Object(map) => {
            for key in ["command", "cmd", "CommandLine", "commandLine"] {
                if let Some(Value::String(s)) = map.get(key) {
                    if !s.trim().is_empty() {
                        return Some(cap_chars(s, 60_000));
                    }
                }
            }
            serde_json::to_string_pretty(input?).ok().map(|s| cap_chars(&s, 60_000))
        }
        other => serde_json::to_string(other).ok().map(|s| cap_chars(&s, 60_000)),
    }
}

/// Display-only risk hint for approval cards. Never used to auto-decide.
fn risk_for(tool_name: &str, input: Option<&Value>) -> RiskLevel {
    let text = input.map(|v| v.to_string()).unwrap_or_default().to_ascii_lowercase();
    let high_patterns = [
        "rm -rf", "rm -fr", "rmdir /s", "del /s", "del /q", "remove-item", "git reset --hard",
        "git clean -f", "git push --force", "git push -f", "--force-with-lease", "format ", "shutdown",
        "reg delete", "takeown", "icacls", "invoke-expression", "| iex", "| sh", "| bash",
        "chmod -r", "chown -r", "> /dev/", "mkfs", "dd if=", ":(){", "drop table", "drop database",
    ];
    if high_patterns.iter().any(|p| text.contains(p)) {
        return RiskLevel::High;
    }
    let name = tool_name.to_ascii_lowercase();
    if ["write", "edit", "patch", "delete", "remove", "move", "rename", "run_command", "run_terminal"]
        .iter()
        .any(|p| name.contains(p))
    {
        return RiskLevel::Medium;
    }
    RiskLevel::Low
}

fn tool_from_parts(name: String, input: Option<Value>) -> ToolInfo {
    let summary = Some(summarize_input(&name, input.as_ref()));
    ToolInfo { name, input, summary }
}

fn fallback_stdout(source: AgentSource, event_name: Option<&str>) -> Option<String> {
    match source {
        AgentSource::Antigravity => Some(antigravity_passthrough(event_name.unwrap_or("")).to_string()),
        _ => None,
    }
}

fn antigravity_passthrough(event_name: &str) -> &'static str {
    match event_name {
        // "allow" here delegates to the next hook / normal policy; it is not auto-approval.
        "PreToolUse" | "Stop" => "{\"decision\":\"allow\"}\n",
        _ => "{}\n",
    }
}

#[cfg(test)]
async fn run_hook_with_env(
    source: AgentSource,
    explicit_event: Option<&str>,
    timeout_override: Option<u64>,
    input: &str,
    pipe_name: &str,
    env: &BTreeMap<String, String>,
) -> Option<String> {
    run_hook_inner(source, explicit_event, timeout_override, input, pipe_name, env).await
}

async fn run_hook(
    source: AgentSource,
    explicit_event: Option<&str>,
    timeout_override: Option<u64>,
    input: &str,
    pipe_name: &str,
) -> Option<String> {
    let env = captured_env();
    run_hook_inner(source, explicit_event, timeout_override, input, pipe_name, &env).await
}

async fn run_hook_inner(
    source: AgentSource,
    explicit_event: Option<&str>,
    timeout_override: Option<u64>,
    input: &str,
    pipe_name: &str,
    env: &BTreeMap<String, String>,
) -> Option<String> {
    let payload: Value = match serde_json::from_str(input) {
        Ok(v @ Value::Object(_)) => v,
        _ => return fallback_stdout(source, explicit_event),
    };
    let event_name = explicit_event.map(str::to_string).or_else(|| {
        nonempty(&payload, "hook_event_name").or_else(|| nonempty(&payload, "hookEventName"))
    });
    let fallback = fallback_stdout(source, event_name.as_deref());
    let Some(plan) = build_plan(source, event_name.as_deref(), &payload, timeout_override, env) else {
        return fallback;
    };
    if plan.blocking {
        // The decision renderer may return None (e.g. return_to_client), which
        // means "print nothing" and let Codex show its native prompt.
        deliver(&plan, pipe_name).await
    } else {
        // Fire-and-forget: still try to deliver, but stdout is fully determined locally.
        let _ = deliver(&plan, pipe_name).await;
        plan.fallback_stdout.or(fallback)
    }
}

fn build_plan(
    source: AgentSource,
    event_name: Option<&str>,
    payload: &Value,
    timeout_override: Option<u64>,
    env: &BTreeMap<String, String>,
) -> Option<HookPlan> {
    let derived = event_name.map(str::to_string).or_else(|| {
        nonempty(payload, "hook_event_name").or_else(|| nonempty(payload, "hookEventName"))
    });
    let event_name = derived.as_deref()?;
    match source {
        AgentSource::Codex => build_codex_plan(event_name, payload, timeout_override, env),
        AgentSource::Antigravity => build_antigravity_plan(event_name, payload, env),
        _ => None,
    }
}

fn build_codex_plan(
    event_name: &str,
    payload: &Value,
    timeout_override: Option<u64>,
    env: &BTreeMap<String, String>,
) -> Option<HookPlan> {
    let session_id = nonempty(payload, "session_id")?;
    let turn_id = nonempty(payload, "turn_id");
    let cwd = nonempty(payload, "cwd");
    let mut base = Event::new(AgentSource::Codex, EventKind::Unknown, session_id);
    base.turn_id = turn_id;
    base.cwd = cwd;
    base.ts = Some(now_ms());
    base.meta.model = nonempty(payload, "model");
    base.meta.agent_version = nonempty(payload, "codex_version");
    base.meta.env = env.clone();

    let with_kind = |kind: EventKind| {
        let mut e = base.clone();
        e.kind = kind;
        e
    };

    match event_name {
        "SessionStart" => {
            let mut e = with_kind(EventKind::SessionStart);
            e.text = nonempty(payload, "source");
            Some(HookPlan { event: e, blocking: false, wait_ms: 0, fallback_stdout: None })
        }
        "UserPromptSubmit" => {
            let mut e = with_kind(EventKind::Prompt);
            e.text = nonempty(payload, "prompt");
            Some(HookPlan { event: e, blocking: false, wait_ms: 0, fallback_stdout: None })
        }
        "PreToolUse" => {
            let mut e = with_kind(EventKind::ToolStart);
            let name = nonempty(payload, "tool_name").unwrap_or_else(|| "tool".to_string());
            let input = payload.get("tool_input").filter(|v| !v.is_null()).cloned();
            e.tool = Some(tool_from_parts(name, input));
            Some(HookPlan { event: e, blocking: false, wait_ms: 0, fallback_stdout: None })
        }
        "PostToolUse" => {
            let mut e = with_kind(EventKind::ToolEnd);
            let name = nonempty(payload, "tool_name").unwrap_or_else(|| "tool".to_string());
            e.tool = Some(ToolInfo { name, input: None, summary: None });
            Some(HookPlan { event: e, blocking: false, wait_ms: 0, fallback_stdout: None })
        }
        "PermissionRequest" => {
            let wait_ms = timeout_override.unwrap_or(DEFAULT_CODEX_WAIT_MS);
            let tool_name = nonempty(payload, "tool_name").unwrap_or_else(|| "tool".to_string());
            let input = payload.get("tool_input").filter(|v| !v.is_null()).cloned();
            let summary = summarize_input(&tool_name, input.as_ref());
            let reason = input
                .as_ref()
                .and_then(|v| v.get("description"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let request_id = match nonempty(payload, "tool_use_id") {
                Some(id) => format!("codex-perm-{}", cap_chars(&id, 96)),
                None => format!("codex-perm-{}", Uuid::new_v4().simple()),
            };
            let mut e = with_kind(EventKind::ApprovalRequest);
            e.request_id = Some(request_id);
            e.tool = Some(tool_from_parts(tool_name.clone(), input.clone()));
            e.approval = Some(ApprovalInfo {
                title: Some(format!("{}: {}", tool_name, cap_chars(&summary, 100))),
                command: command_text(input.as_ref()),
                reason,
                risk: Some(risk_for(&tool_name, input.as_ref())),
                options: vec![DecisionKind::AllowOnce, DecisionKind::Deny],
                allow_always: false,
            });
            e.meta.ttl_ms = Some(wait_ms.saturating_add(5_000));
            Some(HookPlan { event: e, blocking: true, wait_ms, fallback_stdout: None })
        }
        "Stop" => {
            let mut e = with_kind(EventKind::TurnEnd);
            let text = nonempty(payload, "last_assistant_message");
            e.turn = Some(TurnInfo { outcome: TurnOutcome::Completed, text, duration_ms: None, error: None });
            Some(HookPlan { event: e, blocking: false, wait_ms: 0, fallback_stdout: None })
        }
        "Interrupt" => {
            let mut e = with_kind(EventKind::TurnEnd);
            e.turn = Some(TurnInfo { outcome: TurnOutcome::Interrupted, ..TurnInfo::default() });
            Some(HookPlan { event: e, blocking: false, wait_ms: 0, fallback_stdout: None })
        }
        "SessionEnd" => {
            let mut e = with_kind(EventKind::SessionEnd);
            e.text = nonempty(payload, "reason");
            Some(HookPlan { event: e, blocking: false, wait_ms: 0, fallback_stdout: None })
        }
        _ => None,
    }
}

fn unwrap_user_request(raw: &str) -> String {
    let trimmed = raw.trim();
    if let (Some(start), Some(end)) = (trimmed.find("<USER_REQUEST>"), trimmed.rfind("</USER_REQUEST>")) {
        if start < end {
            return cap_chars(trimmed[start + "<USER_REQUEST>".len()..end].trim(), 8000);
        }
    }
    cap_chars(trimmed, 8000)
}

fn first_question_title(args: &Value) -> Option<String> {
    let first = args.get("questions")?.as_array()?.first()?;
    let question = first.get("question")?.as_str()?.trim();
    if question.is_empty() {
        None
    } else {
        Some(cap_chars(question, 100))
    }
}

fn build_antigravity_plan(event_name: &str, payload: &Value, env: &BTreeMap<String, String>) -> Option<HookPlan> {
    let conversation = nonempty(payload, "conversationId").or_else(|| nonempty(payload, "conversation_id"))?;
    let cwd = nonempty(payload, "cwd").or_else(|| {
        payload
            .get("workspacePaths")
            .and_then(Value::as_array)
            .and_then(|a| a.iter().find_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from)))
    });
    let mut base = Event::new(AgentSource::Antigravity, EventKind::Unknown, conversation);
    base.cwd = cwd;
    base.ts = Some(now_ms());
    base.meta.model = nonempty(payload, "modelName");
    base.meta.env = env.clone();
    let with_kind = |kind: EventKind| {
        let mut e = base.clone();
        e.kind = kind;
        e
    };
    let fallback = Some(antigravity_passthrough(event_name).to_string());
    let non_blocking = |event: Event| HookPlan { event, blocking: false, wait_ms: 0, fallback_stdout: fallback.clone() };

    match event_name {
        "SessionStart" => Some(non_blocking(with_kind(EventKind::SessionStart))),
        "PreInvocation" => {
            let mut e = with_kind(EventKind::Prompt);
            e.text = nonempty(payload, "lastUserInput").map(|t| unwrap_user_request(&t)).filter(|t| !t.is_empty());
            Some(non_blocking(e))
        }
        "PreToolUse" => {
            let call = payload.get("toolCall");
            let tool_name = call.and_then(|c| nonempty(c, "name")).unwrap_or_else(|| "tool".to_string());
            let args = call.and_then(|c| c.get("args")).filter(|v| !v.is_null()).cloned();
            let mut e = with_kind(EventKind::ToolStart);
            if tool_name == "ask_question" {
                // Antigravity hooks cannot return answers; surface the question as a read-only step.
                e.title = args.as_ref().and_then(first_question_title);
            }
            e.tool = Some(tool_from_parts(tool_name, args));
            Some(non_blocking(e))
        }
        "PostToolUse" => {
            let call = payload.get("toolCall");
            let tool_name = call.and_then(|c| nonempty(c, "name")).unwrap_or_else(|| "tool".to_string());
            let mut e = with_kind(EventKind::ToolEnd);
            e.tool = Some(ToolInfo { name: tool_name, input: None, summary: None });
            Some(non_blocking(e))
        }
        "Stop" => {
            let termination = nonempty(payload, "terminationReason").unwrap_or_default().to_ascii_uppercase();
            let error = nonempty(payload, "error");
            let final_text = nonempty_pointer(payload, "/metadata/lastAssistantMessageBody")
                .or_else(|| nonempty_pointer(payload, "/metadata/lastAssistantMessage"));
            let outcome = if error.is_some() || termination == "ERROR" || termination.starts_with("MAX_") {
                TurnOutcome::Error
            } else if termination == "USER_CANCELED" || termination == "USER_CANCELLED" {
                TurnOutcome::Interrupted
            } else {
                TurnOutcome::Completed
            };
            let mut e = with_kind(EventKind::TurnEnd);
            e.turn = Some(TurnInfo {
                outcome,
                text: if outcome == TurnOutcome::Error { None } else { final_text },
                duration_ms: None,
                error: if outcome == TurnOutcome::Error {
                    Some(error.unwrap_or_else(|| {
                        if termination.is_empty() { "Antigravity stopped with an error".to_string() } else { termination.clone() }
                    }))
                } else {
                    None
                },
            });
            Some(non_blocking(e))
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Rendering a decision into the agent's stdout contract
// ---------------------------------------------------------------------------

fn render_decision(event: &Event, decision: &Decision) -> Option<String> {
    match event.source {
        AgentSource::Codex if event.kind == EventKind::ApprovalRequest => match decision.decision {
            DecisionKind::AllowOnce | DecisionKind::AllowAlways => Some(
                json!({
                    "hookSpecificOutput": {
                        "hookEventName": "PermissionRequest",
                        "decision": { "behavior": "allow" }
                    }
                })
                .to_string(),
            ),
            DecisionKind::Deny => {
                let message = decision
                    .reason
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Denied from WinIsland");
                Some(
                    json!({
                        "hookSpecificOutput": {
                            "hookEventName": "PermissionRequest",
                            "decision": { "behavior": "deny", "message": message }
                        }
                    })
                    .to_string(),
                )
            }
            // Return to the native prompt, or an unexpected decision: print nothing.
            DecisionKind::ReturnToClient | DecisionKind::Answer => None,
        },
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Transport
// ---------------------------------------------------------------------------

async fn open_pipe(path: &str) -> Option<tokio::net::windows::named_pipe::NamedPipeClient> {
    use tokio::net::windows::named_pipe::ClientOptions;
    let deadline = tokio::time::Instant::now() + Duration::from_millis(150);
    loop {
        match ClientOptions::new().open(path) {
            Ok(client) => return Some(client),
            Err(_) if tokio::time::Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
            Err(_) => return None,
        }
    }
}

/// Send the event and, when blocking, wait for and render the decision.
/// Returns `None` on any transport problem (caller fails open).
async fn deliver(plan: &HookPlan, pipe_name: &str) -> Option<String> {
    let path = paths::pipe_path(pipe_name);
    let mut client = open_pipe(&path).await?;
    let hello = PipeMessage::Hello {
        v: PROTOCOL_VERSION,
        pid: std::process::id(),
        source: plan.event.source,
        argv: std::env::args().skip(1).take(24).collect(),
    };
    write_frame(&mut client, &hello).await.ok()?;
    write_frame(&mut client, &PipeMessage::Event { event: plan.event.clone() }).await.ok()?;
    let ack = tokio::time::timeout(Duration::from_millis(ACK_TIMEOUT_MS), read_frame::<_, PipeMessage>(&mut client))
        .await
        .ok()?
        .ok()??;
    match ack {
        PipeMessage::Ack { accepted: true, .. } => {}
        _ => return None,
    }
    if !plan.blocking {
        return None;
    }
    let request_id = plan.event.request_id.clone()?;
    let deadline = tokio::time::Instant::now() + Duration::from_millis(plan.wait_ms);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return None;
        }
        match tokio::time::timeout(remaining, read_frame::<_, PipeMessage>(&mut client)).await {
            Ok(Ok(Some(PipeMessage::Decision { decision }))) if decision.request_id == request_id => {
                return render_decision(&plan.event, &decision);
            }
            Ok(Ok(Some(PipeMessage::Ping))) => continue,
            Ok(Ok(Some(_))) => continue,
            _ => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use winisland_core::server::start_pipe;
    use winisland_core::Engine;

    fn env() -> BTreeMap<String, String> {
        BTreeMap::new()
    }

    #[test]
    fn parses_cli_flags() {
        let args = parse_args(
            ["--source", "codex", "--event=PermissionRequest", "--pipe", "p1", "--timeout-ms", "1234", "--unknown", "x"]
                .into_iter()
                .map(String::from),
        );
        assert_eq!(args.source.as_deref(), Some("codex"));
        assert_eq!(args.event.as_deref(), Some("PermissionRequest"));
        assert_eq!(args.pipe.as_deref(), Some("p1"));
        assert_eq!(args.timeout_ms, Some(1234));
        assert!(parse_args(["--help"].into_iter().map(String::from)).help);
        assert!(parse_args(["--version"].into_iter().map(String::from)).version);
        assert_eq!(AgentSource::parse_lenient("deepseek-harness"), AgentSource::Dsh);
    }

    #[test]
    fn codex_lifecycle_events_are_mapped() {
        let base = json!({"session_id":"thr_1","turn_id":"turn_1","cwd":"C:/repo","model":"gpt-5-codex"});
        let plan = |event: &str, extra: Value| {
            let mut payload = base.clone();
            payload.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            build_plan(AgentSource::Codex, Some(event), &payload, None, &env()).unwrap()
        };

        let p = plan("SessionStart", json!({"hook_event_name":"SessionStart","source":"startup"}));
        assert_eq!(p.event.kind, EventKind::SessionStart);
        assert!(!p.blocking);
        assert_eq!(p.event.session_id, "thr_1");
        assert_eq!(p.event.turn_id.as_deref(), Some("turn_1"));
        assert_eq!(p.event.cwd.as_deref(), Some("C:/repo"));
        assert_eq!(p.event.meta.model.as_deref(), Some("gpt-5-codex"));

        let p = plan("UserPromptSubmit", json!({"prompt":"Fix the failing test"}));
        assert_eq!(p.event.kind, EventKind::Prompt);
        assert_eq!(p.event.text.as_deref(), Some("Fix the failing test"));

        let p = plan("PreToolUse", json!({"tool_name":"Bash","tool_use_id":"call_1","tool_input":{"command":"cargo test --all"}}));
        assert_eq!(p.event.kind, EventKind::ToolStart);
        let tool = p.event.tool.unwrap();
        assert_eq!(tool.name, "Bash");
        assert_eq!(tool.summary.as_deref(), Some("cargo test --all"));
        assert_eq!(tool.input.unwrap()["command"], "cargo test --all");

        let p = plan("PostToolUse", json!({"tool_name":"Bash","tool_use_id":"call_1","tool_input":{"command":"cargo test --all"},"tool_response":{"exit_code":0}}));
        assert_eq!(p.event.kind, EventKind::ToolEnd);
        assert_eq!(p.event.tool.unwrap().name, "Bash");

        let p = plan("Stop", json!({"last_assistant_message":"All green.","stop_hook_active":false}));
        assert_eq!(p.event.kind, EventKind::TurnEnd);
        let turn = p.event.turn.unwrap();
        assert_eq!(turn.outcome, TurnOutcome::Completed);
        assert_eq!(turn.text.as_deref(), Some("All green."));

        let p = plan("Interrupt", json!({}));
        assert_eq!(p.event.turn.unwrap().outcome, TurnOutcome::Interrupted);
        assert_eq!(p.event.kind, EventKind::TurnEnd);

        let p = plan("SessionEnd", json!({"reason":"other"}));
        assert_eq!(p.event.kind, EventKind::SessionEnd);
    }

    #[test]
    fn codex_permission_request_builds_blocking_approval_card() {
        let payload = json!({
            "session_id":"thr_1","turn_id":"turn_9","cwd":"C:/repo","hook_event_name":"PermissionRequest",
            "model":"gpt-5-codex","permission_mode":"default","tool_name":"Bash","tool_use_id":"call_abc",
            "tool_input":{"command":"rm -rf build && cargo test","description":"Clean and run tests"}
        });
        let plan = build_plan(AgentSource::Codex, Some("PermissionRequest"), &payload, Some(600_000), &env()).unwrap();
        assert!(plan.blocking);
        assert_eq!(plan.wait_ms, 600_000);
        assert_eq!(plan.fallback_stdout, None);
        assert_eq!(plan.event.kind, EventKind::ApprovalRequest);
        assert_eq!(plan.event.request_id.as_deref(), Some("codex-perm-call_abc"));
        assert_eq!(plan.event.meta.ttl_ms, Some(605_000));
        let approval = plan.event.approval.as_ref().unwrap();
        assert_eq!(approval.title.as_deref(), Some("Bash: rm -rf build && cargo test"));
        assert_eq!(approval.command.as_deref(), Some("rm -rf build && cargo test"));
        assert_eq!(approval.reason.as_deref(), Some("Clean and run tests"));
        assert_eq!(approval.risk, Some(RiskLevel::High));
        assert_eq!(approval.options, vec![DecisionKind::AllowOnce, DecisionKind::Deny]);
        assert!(!approval.allow_always);

        // Without tool_use_id a fresh unique id is generated per call.
        let no_id = json!({"session_id":"thr_1","tool_name":"apply_patch","tool_input":{"command":"*** Begin Patch"}});
        let a = build_plan(AgentSource::Codex, Some("PermissionRequest"), &no_id, None, &env()).unwrap();
        let b = build_plan(AgentSource::Codex, Some("PermissionRequest"), &no_id, None, &env()).unwrap();
        let a_id = a.event.request_id.clone().unwrap();
        let b_id = b.event.request_id.clone().unwrap();
        assert!(a_id.starts_with("codex-perm-"));
        assert_ne!(a_id, b_id);
        assert_eq!(a.event.approval.unwrap().risk, Some(RiskLevel::Medium));
        assert_eq!(a.wait_ms, DEFAULT_CODEX_WAIT_MS);

        // Non-command tool input is rendered as pretty JSON.
        let mcp = json!({"session_id":"thr_1","tool_name":"mcp__fs__write","tool_input":{"path":"a.txt","content":"hi"}});
        let p = build_plan(AgentSource::Codex, Some("PermissionRequest"), &mcp, None, &env()).unwrap();
        let command = p.event.approval.unwrap().command.unwrap();
        assert!(command.contains("\"path\": \"a.txt\""));
    }

    #[test]
    fn codex_decisions_render_into_hook_output() {
        let mut event = Event::new(AgentSource::Codex, EventKind::ApprovalRequest, "thr_1");
        event.request_id = Some("r".into());
        let allow = Decision::new("r", DecisionKind::AllowOnce);
        let out: Value = serde_json::from_str(&render_decision(&event, &allow).unwrap()).unwrap();
        assert_eq!(out["hookSpecificOutput"]["hookEventName"], "PermissionRequest");
        assert_eq!(out["hookSpecificOutput"]["decision"]["behavior"], "allow");
        assert!(out["hookSpecificOutput"]["decision"].get("message").is_none());

        let mut deny = Decision::new("r", DecisionKind::Deny);
        deny.reason = Some("请不要删除 build".into());
        let out: Value = serde_json::from_str(&render_decision(&event, &deny).unwrap()).unwrap();
        assert_eq!(out["hookSpecificOutput"]["decision"]["behavior"], "deny");
        assert_eq!(out["hookSpecificOutput"]["decision"]["message"], "请不要删除 build");
        assert_eq!(render_decision(&event, &Decision::new("r", DecisionKind::Deny)).unwrap().contains("Denied from WinIsland"), true);

        // Returning to the native client prints nothing.
        assert_eq!(render_decision(&event, &Decision::new("r", DecisionKind::ReturnToClient)), None);
        // Other events never print a decision.
        let other = Event::new(AgentSource::Codex, EventKind::Prompt, "thr_1");
        assert_eq!(render_decision(&other, &allow), None);
    }

    #[test]
    fn malformed_or_unknown_payloads_fail_open() {
        let none = env();
        assert!(build_plan(AgentSource::Codex, Some("SessionStart"), &json!({"cwd":"C:/"}), None, &none).is_none());
        assert!(build_plan(AgentSource::Codex, Some("SomethingNew"), &json!({"session_id":"s"}), None, &none).is_none());
        assert!(build_plan(AgentSource::Codex, None, &json!({"session_id":"s"}), None, &none).is_none());
        assert!(build_plan(AgentSource::Dsh, Some("x"), &json!({}), None, &none).is_none());
        // Antigravity without conversationId is ignored (but its pass-through is still printed).
        assert!(build_plan(AgentSource::Antigravity, Some("PreToolUse"), &json!({"cwd":"C:/"}), None, &none).is_none());
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let out = rt.block_on(run_hook_with_env(AgentSource::Antigravity, Some("PreToolUse"), None, "{not json", "nope-pipe", &none));
        assert_eq!(out.as_deref(), Some("{\"decision\":\"allow\"}\n"));
        let out = rt.block_on(run_hook_with_env(AgentSource::Codex, Some("SessionStart"), None, "{not json", "nope-pipe", &none));
        assert_eq!(out, None);
    }

    #[test]
    fn antigravity_events_are_mapped_and_pass_through() {
        let payload = json!({
            "hookEventName":"PreInvocation","conversationId":"abc-123","cwd":"C:/work/demo","modelName":"gemini-x",
            "lastUserInput":"<USER_REQUEST>Fix the build</USER_REQUEST>","invocationNum":0
        });
        let plan = build_plan(AgentSource::Antigravity, None, &payload, None, &env()).unwrap();
        assert_eq!(plan.event.source, AgentSource::Antigravity);
        assert_eq!(plan.event.session_id, "abc-123");
        assert_eq!(plan.event.kind, EventKind::Prompt);
        assert_eq!(plan.event.text.as_deref(), Some("Fix the build"));
        assert_eq!(plan.event.cwd.as_deref(), Some("C:/work/demo"));
        assert_eq!(plan.event.meta.model.as_deref(), Some("gemini-x"));
        assert!(!plan.blocking);
        assert_eq!(plan.fallback_stdout.as_deref(), Some("{}\n"));

        let pre = json!({
            "hookEventName":"PreToolUse","conversationId":"abc-123","cwd":"C:/work/demo",
            "toolCall":{"id":"t1","name":"run_command","args":{"CommandLine":"npm test","toolSummary":"Run tests"}}
        });
        let plan = build_plan(AgentSource::Antigravity, Some("PreToolUse"), &pre, None, &env()).unwrap();
        assert_eq!(plan.event.kind, EventKind::ToolStart);
        let tool = plan.event.tool.clone().unwrap();
        assert_eq!(tool.name, "run_command");
        assert_eq!(tool.summary.as_deref(), Some("npm test"));
        assert!(!plan.blocking, "Antigravity approvals stay in the native client");
        assert_eq!(plan.fallback_stdout.as_deref(), Some("{\"decision\":\"allow\"}\n"));

        let ask = json!({
            "hookEventName":"PreToolUse","conversationId":"abc-123",
            "toolCall":{"id":"t2","name":"ask_question","args":{"questions":[{"question":"Which database should we use?"}]}}
        });
        let plan = build_plan(AgentSource::Antigravity, Some("PreToolUse"), &ask, None, &env()).unwrap();
        assert_eq!(plan.event.kind, EventKind::ToolStart);
        assert_eq!(plan.event.tool.unwrap().name, "ask_question");
        assert_eq!(plan.event.title.as_deref(), Some("Which database should we use?"));

        let post = json!({"hookEventName":"PostToolUse","conversationId":"abc-123","toolCall":{"id":"t1","name":"run_command"}});
        let plan = build_plan(AgentSource::Antigravity, None, &post, None, &env()).unwrap();
        assert_eq!(plan.event.kind, EventKind::ToolEnd);

        let stop_ok = json!({
            "hookEventName":"Stop","conversationId":"abc-123","terminationReason":"COMPLETED",
            "metadata":{"lastAssistantMessageBody":"Done! Tests pass."}
        });
        let plan = build_plan(AgentSource::Antigravity, None, &stop_ok, None, &env()).unwrap();
        assert_eq!(plan.event.kind, EventKind::TurnEnd);
        let turn = plan.event.turn.clone().unwrap();
        assert_eq!(turn.outcome, TurnOutcome::Completed);
        assert_eq!(turn.text.as_deref(), Some("Done! Tests pass."));
        assert_eq!(plan.fallback_stdout.as_deref(), Some("{\"decision\":\"allow\"}\n"));

        let stop_err = json!({"hookEventName":"Stop","conversationId":"abc-123","terminationReason":"ERROR","error":"quota exhausted"});
        let plan = build_plan(AgentSource::Antigravity, None, &stop_err, None, &env()).unwrap();
        let turn = plan.event.turn.unwrap();
        assert_eq!(turn.outcome, TurnOutcome::Error);
        assert_eq!(turn.error.as_deref(), Some("quota exhausted"));

        let stop_cancel = json!({"hookEventName":"Stop","conversationId":"abc-123","terminationReason":"USER_CANCELED"});
        let plan = build_plan(AgentSource::Antigravity, None, &stop_cancel, None, &env()).unwrap();
        assert_eq!(plan.event.turn.unwrap().outcome, TurnOutcome::Interrupted);
    }

    #[tokio::test]
    async fn end_to_end_pipe_decision_is_rendered() {
        let engine = Arc::new(Engine::in_memory().unwrap());
        let pipe_name = format!("winisland-helper-test-{}", Uuid::new_v4().simple());
        let server = start_pipe(engine.clone(), pipe_name.clone()).await.unwrap();
        let payload = json!({
            "session_id":"thr_1","turn_id":"turn_1","cwd":"C:/repo","hook_event_name":"PermissionRequest",
            "tool_name":"Bash","tool_use_id":"call_e2e","tool_input":{"command":"cargo publish --dry-run"}
        });
        let plan = build_plan(AgentSource::Codex, None, &payload, Some(5_000), &env()).unwrap();
        assert!(plan.blocking);
        let request_id = plan.event.request_id.clone().unwrap();

        let pipe_for_task = pipe_name.clone();
        let helper_task = tokio::spawn(async move { deliver(&plan, &pipe_for_task).await });

        // Wait until the event is visible in the engine.
        let mut ready = false;
        for _ in 0..100 {
            if engine.snapshot().pending_total == 1 {
                ready = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(ready, "helper event should reach the engine");
        let snap = engine.snapshot();
        assert_eq!(snap.sessions[0].agent, AgentSource::Codex);
        assert_eq!(snap.sessions[0].status, winisland_core::SessionStatus::WaitingApproval);
        let pending = snap.sessions[0].pending[0].clone();
        assert_eq!(pending.id, request_id);
        assert_eq!(pending.approval.unwrap().command.as_deref(), Some("cargo publish --dry-run"));

        engine.decide(Decision::new(&request_id, DecisionKind::AllowOnce));
        let out = helper_task.await.unwrap().unwrap();
        let json_out: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(json_out["hookSpecificOutput"]["decision"]["behavior"], "allow");
        server.shutdown().await;
    }

    #[tokio::test]
    async fn end_to_end_deny_and_return_to_client() {
        let engine = Arc::new(Engine::in_memory().unwrap());
        let pipe_name = format!("winisland-helper-test-{}", Uuid::new_v4().simple());
        let server = start_pipe(engine.clone(), pipe_name.clone()).await.unwrap();

        // Deny with feedback.
        let payload = json!({"session_id":"thr_2","hook_event_name":"PermissionRequest","tool_name":"Bash","tool_input":{"command":"rm -rf /"}});
        let plan = build_plan(AgentSource::Codex, None, &payload, Some(5_000), &env()).unwrap();
        let rid = plan.event.request_id.clone().unwrap();
        let pipe_clone = pipe_name.clone();
        let task = tokio::spawn(async move { deliver(&plan, &pipe_clone).await });
        for _ in 0..100 {
            if engine.snapshot().pending_total == 1 { break; }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let mut deny = Decision::new(&rid, DecisionKind::Deny);
        deny.reason = Some("destructive".into());
        engine.decide(deny);
        let out = task.await.unwrap().unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["hookSpecificOutput"]["decision"]["behavior"], "deny");
        assert_eq!(v["hookSpecificOutput"]["decision"]["message"], "destructive");

        // Return to client prints nothing.
        let payload = json!({"session_id":"thr_2","hook_event_name":"PermissionRequest","tool_name":"Bash","tool_input":{"command":"ls"}});
        let plan = build_plan(AgentSource::Codex, None, &payload, Some(5_000), &env()).unwrap();
        let rid = plan.event.request_id.clone().unwrap();
        let pipe_clone = pipe_name.clone();
        let task = tokio::spawn(async move { deliver(&plan, &pipe_clone).await });
        for _ in 0..100 {
            if engine.snapshot().pending_total == 1 { break; }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        engine.decide(Decision::new(&rid, DecisionKind::ReturnToClient));
        assert_eq!(task.await.unwrap(), None);
        server.shutdown().await;
    }

    #[tokio::test]
    async fn offline_core_fails_open_quickly() {
        let start = std::time::Instant::now();
        let out = run_hook_with_env(
            AgentSource::Antigravity,
            Some("PreToolUse"),
            None,
            &json!({"conversationId":"c1","toolCall":{"name":"run_command","args":{"CommandLine":"ls"}}}).to_string(),
            "winisland-pipe-that-does-not-exist",
            &env(),
        )
        .await;
        assert_eq!(out.as_deref(), Some("{\"decision\":\"allow\"}\n"));
        assert!(start.elapsed() < Duration::from_millis(900), "fail-open must be fast, took {:?}", start.elapsed());

        let start = std::time::Instant::now();
        let payload = json!({"session_id":"s1","hook_event_name":"UserPromptSubmit","prompt":"hi"}).to_string();
        let out = run_hook_with_env(AgentSource::Codex, None, None, &payload, "winisland-pipe-that-does-not-exist", &env()).await;
        assert_eq!(out, None);
        assert!(start.elapsed() < Duration::from_millis(900));

        // Blocking approval also fails open (no decision output) when offline.
        let payload = json!({"session_id":"s1","hook_event_name":"PermissionRequest","tool_name":"Bash","tool_input":{"command":"ls"}}).to_string();
        let out = run_hook_with_env(AgentSource::Codex, None, Some(300), &payload, "winisland-pipe-that-does-not-exist", &env()).await;
        assert_eq!(out, None);
    }
}
