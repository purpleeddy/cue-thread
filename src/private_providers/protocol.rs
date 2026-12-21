//! Treat CLI output as untrusted. Return validated model names or text and
//! fixed, user-facing diagnostics. Do not forward raw provider errors.
use super::{ACCOUNT, INVALID, MODEL, ModelChoice, Provider, Stage, valid_effort};
use serde_json::Value;

pub(super) fn signed_in(provider: Provider, status: &str) -> bool {
    match provider {
        // The caller already checked the exit code of login --status.
        // Do not extract or display the account identifier.
        Provider::Antigravity => status
            .trim()
            .strip_prefix("Signed in as ")
            .is_some_and(|account| !account.is_empty() && !account.contains(['\n', '\r'])),
        Provider::Codex => status.lines().any(|line| line == "Logged in using ChatGPT"),
        Provider::Claude => serde_json::from_str::<Value>(status).is_ok_and(|value| {
            value["loggedIn"] == true
                && value["apiProvider"] == "firstParty"
                && value["forcedLoginMethod"] == "claudeai"
                && match value["authMethod"].as_str() {
                    Some("claude.ai") => {
                        value["storedClaudeAiLogin"] == true
                            && matches!(
                                value["subscriptionType"].as_str(),
                                Some("pro" | "max" | "ultra")
                            )
                    }
                    // The CLI does not expose the tier of a setup-token.
                    Some("oauth_token") => {
                        value["storedClaudeAiLogin"].is_null()
                            && value["subscriptionType"].is_null()
                    }
                    _ => false,
                }
        }),
    }
}

pub(super) fn catalog(output: &str) -> Result<Vec<ModelChoice>, String> {
    let data: Value = serde_json::from_str(output).map_err(|_| INVALID)?;
    let mut models = Vec::<ModelChoice>::new();
    for entry in data["models"].as_array().ok_or(INVALID)? {
        if entry["visibility"] != "list" {
            continue;
        }
        let id = entry["slug"].as_str().ok_or(INVALID)?;
        let name = entry["display_name"].as_str().ok_or(INVALID)?;
        if !valid_id(id)
            || name.trim().is_empty()
            || name.len() > 100
            || name.chars().any(char::is_control)
            || models.len() >= 128
            || models.iter().any(|choice| choice.id == id)
        {
            return Err(INVALID.into());
        }
        let levels = entry["supported_reasoning_levels"]
            .as_array()
            .filter(|levels| levels.len() <= 64)
            .ok_or(INVALID)?;
        let mut efforts = Vec::<String>::new();
        let mut has_persistent = false;
        for value in levels.iter().filter_map(|level| level["effort"].as_str()) {
            if value == "persistent" {
                has_persistent = true;
            } else if valid_effort(value) && !efforts.iter().any(|level| level == value) {
                efforts.push(value.to_owned());
            }
        }
        // A persistent-only or malformed list must never turn into an
        // unrestricted request with the CLI's implicit default.
        if efforts.is_empty() && (!levels.is_empty() || !entry["default_reasoning_level"].is_null())
        {
            continue;
        }
        let default_effort = entry["default_reasoning_level"]
            .as_str()
            .filter(|value| efforts.iter().any(|level| level == *value))
            .map(str::to_owned);
        models.push(ModelChoice {
            id: id.to_owned(),
            name: name.to_owned(),
            efforts,
            default_effort,
            has_persistent,
        });
    }
    if models.is_empty() {
        return Err(MODEL.into());
    }
    Ok(models)
}

pub(super) fn valid_id(id: &str) -> bool {
    id.len() <= 80
        && id.starts_with(|c: char| c.is_ascii_alphanumeric())
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
}

pub(super) fn codex_result(output: &str) -> Result<String, String> {
    let mut text = None;
    let mut completed = false;
    let mut started = false;
    let mut notices = 0;
    for line in output.lines() {
        let event: Value = serde_json::from_str(line).map_err(|_| INVALID)?;
        if flagged(&event) || matches!(event["type"].as_str(), Some("error" | "turn.failed")) {
            return Err(diagnosis(
                Stage::Translate(Provider::Codex),
                line,
                "",
                INVALID,
            ));
        }
        if completed {
            return Err(INVALID.into());
        }
        let item = &event["item"];
        match event["type"].as_str() {
            Some("thread.started" | "turn.started") if started => return Err(INVALID.into()),
            Some("thread.started") => {}
            // Releases report disabled features or configuration notices
            // before the turn, such as the code-mode host this app turns off.
            // A notice never becomes part of the caption. One about billing
            // or a different model means the request did not run as asked.
            Some("item.completed") if !started && item["type"] == "error" && !flagged(item) => {
                let message = item["message"].as_str().unwrap_or("").to_ascii_lowercase();
                notices += 1;
                if notices > 8
                    || LIMIT_NEEDLES
                        .iter()
                        .chain(MODEL_NEEDLES)
                        .chain(&["falling back", "fallback model"])
                        .any(|needle| message.contains(needle))
                {
                    return Err(diagnosis(
                        Stage::Translate(Provider::Codex),
                        line,
                        "",
                        INVALID,
                    ));
                }
            }
            Some("turn.started") => started = true,
            Some("item.started" | "item.updated" | "item.completed") if started => {
                match item["type"].as_str() {
                    Some("reasoning") => {}
                    Some("agent_message") if event["type"] != "item.completed" => {}
                    Some("agent_message") if text.is_none() => {
                        text = Some(item["text"].as_str().ok_or(INVALID)?.to_owned());
                    }
                    // Commands, tool calls, and partial or ambiguous responses
                    // must never become a caption.
                    _ => return Err(INVALID.into()),
                }
            }
            Some("turn.completed") if started => completed = true,
            // Unknown turn, thread or item events may change the outcome.
            Some(kind)
                if ["turn.", "thread.", "item."]
                    .iter()
                    .any(|prefix| kind.starts_with(prefix)) =>
            {
                return Err(INVALID.into());
            }
            // Newer releases add progress events. One without an item cannot
            // carry a command, a tool call or text, so it is skipped.
            Some(_) if item.is_null() => {}
            _ => return Err(INVALID.into()),
        }
    }
    text.filter(|_| completed).ok_or_else(|| INVALID.into())
}

pub(super) fn flagged(event: &Value) -> bool {
    !event["error"].is_null()
        || !event["api_error_status"].is_null()
        || event["is_error"] == true
        || !event["credits"].is_null()
        || !event["rate_limit_info"].is_null()
        || !event["usage_limit"].is_null()
        || event["usage"]["is_using_overage"] == true
        || event["usage"]["extra_usage"] == true
}

// The first stream event lists what the session loaded. With the translator
// options, every release must report no tool, MCP server or slash command.
fn claude_inits(output: &str) -> impl Iterator<Item = Value> + '_ {
    output
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|event| event["type"] == "system" && event["subtype"] == "init")
}

pub(super) fn claude_has_init(output: &str) -> bool {
    claude_inits(output).next().is_some()
}

pub(super) fn claude_isolated(output: &str) -> bool {
    let empty = |value: &Value| value.as_array().is_some_and(Vec::is_empty);
    let none = |value: &Value| value.is_null() || empty(value);
    let mut inits = claude_inits(output).peekable();
    inits.peek().is_some()
        && inits.all(|init| {
            empty(&init["tools"])
                && empty(&init["mcp_servers"])
                && none(&init["slash_commands"])
                && none(&init["skills"])
                && (init["permissionMode"].is_null() || init["permissionMode"] == "dontAsk")
                // Plugins bundled with the CLI only; with no tools they add nothing.
                && (init["plugins"].is_null()
                    || init["plugins"]
                        .as_array()
                        .is_some_and(|plugins| plugins.iter().all(|p| p["path"] == "builtin")))
        })
}

// `codex features list` prints one feature per line: name, stage, state.
// Names may be namespaced with dots, as in `guardianv2.thread_context`.
// Anything else leaves the list unknown, which keeps every isolation flag.
pub(super) fn codex_features(output: &str) -> Option<Vec<String>> {
    let mut names = Vec::new();
    for line in output.lines().filter(|line| !line.trim().is_empty()) {
        let mut words = line.split_whitespace();
        let name = words.next()?;
        let state = words.last()?;
        if !matches!(state, "true" | "false")
            || !name.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_.-".contains(&byte)
            })
        {
            return None;
        }
        names.push(name.to_owned());
    }
    (names.len() >= 20).then_some(names)
}

pub(super) fn claude_result(output: &str, model: &str) -> Result<String, String> {
    let data: Value = serde_json::from_str(output).map_err(|_| INVALID)?;
    if flagged(&data) || data["subtype"] != "success" {
        return Err(diagnosis(
            Stage::Translate(Provider::Claude),
            output,
            "",
            INVALID,
        ));
    }
    if data["type"] != "result"
        || !data["deferred_tool_use"].is_null()
        || !data["local_command"].is_null()
        || data["is_error"] != false
        || data["num_turns"] != 1
        || data["stop_reason"] != "end_turn"
        || !data["permission_denials"]
            .as_array()
            .is_some_and(Vec::is_empty)
        || !data["modelUsage"].as_object().is_some_and(|used| {
            used.len() == 1
                && used
                    .keys()
                    .all(|name| name.starts_with(&format!("claude-{model}-")))
        })
    {
        return Err(INVALID.into());
    }
    data["result"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| INVALID.into())
}

// Login and model discovery can require different account actions, even
// when the CLI exits successfully. Never return the link or account details.
pub(super) fn antigravity_account_error(stdout: &str, stderr: &str) -> Option<&'static str> {
    let output = [stdout.to_ascii_lowercase(), stderr.to_ascii_lowercase()];
    let has = |needle: &str| output.iter().any(|stream| stream.contains(needle));
    if has("verify your account") || has("account verification required") {
        Some("Google 계정 확인이 필요합니다. 터미널에서 agy models를 실행해 안내를 따라 주세요.")
    } else if has("account is not eligible") {
        Some("이 계정으로 Antigravity를 사용할 수 없습니다. 터미널에서 agy models로 확인하세요.")
    } else if [
        "please sign in",
        "not signed in",
        "authentication required",
        "run 'agy' to log in",
    ]
    .into_iter()
    .any(has)
    {
        Some("터미널에서 agy login으로 로그인한 뒤 다시 연결하세요.")
    } else {
        None
    }
}

// Match known diagnostics in memory. The CLI can echo a prompt, account
// details or paths on either stream. Do not return any part of those bytes.
const LIMIT_NEEDLES: &[&str] = &[
    "quota",
    "credits",
    "usage limit",
    "rate limit",
    "rate_limit",
    "overage",
    "insufficient balance",
    "payment required",
    "extra usage",
    "pay-as-you-go",
    "status\":429",
];
const MODEL_NEEDLES: &[&str] = &[
    "unknown model",
    "model not found",
    "model is not",
    "model unavailable",
    "unsupported model",
    "invalid model",
    "reasoning effort",
    "not supported for this model",
];

pub(super) fn diagnosis(stage: Stage, stdout: &str, stderr: &str, fallback: &str) -> String {
    if matches!(
        stage,
        Stage::Catalog(Provider::Antigravity)
            | Stage::Login(Provider::Antigravity)
            | Stage::Translate(Provider::Antigravity)
    ) && let Some(message) = antigravity_account_error(stdout, stderr)
    {
        return message.into();
    }
    let detail = stderr
        .lines()
        .chain(stdout.lines())
        .filter(|line| !line.contains("could not create PATH aliases"))
        .collect::<Vec<_>>()
        .join("\n")
        .to_ascii_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|needle| detail.contains(needle));
    let reason = if has(LIMIT_NEEDLES) {
        "구독 사용량 또는 요청 한도를 확인해 주세요."
    } else if has(&[
        "unknown option",
        "unexpected argument",
        "incompatible with",
        "cannot be used with",
        "invalid value",
        "unrecognized option",
        "unknown feature flag",
        "unknown configuration field",
        "flags provided but not defined",
    ]) {
        // An auto-updated CLI is usually newer than the app, not older.
        "앱과 CLI의 실행 옵션이 맞지 않습니다. CLI와 CueThread를 모두 최신 버전으로 업데이트해 주세요."
    } else if has(MODEL_NEEDLES) {
        MODEL
    } else if matches!(stage, Stage::Translate(Provider::Claude))
        && has(&[
            "could not refresh your login",
            "could not be refreshed",
            "failed to refresh oauth token",
            "can't save to the keychain",
            "not logged in",
        ])
    {
        // The login check passed, so the CLI could not renew its token.
        "Claude Code 로그인을 갱신하지 못했습니다. 터미널에서 claude를 한 번 실행한 뒤 다시 시도해 주세요."
    } else if has(&[
        "unauthorized",
        "api key",
        "not logged",
        "authentication",
        "login required",
        "sign in",
        "invalid token",
        "token has expired",
        "failed to refresh",
        "status\":401",
    ]) {
        ACCOUNT
    } else if has(&[
        "eperm",
        "eacces",
        "permission denied",
        "operation not permitted",
        "os error 1)",
        "os error 13)",
        "file not found",
        "no such file or directory",
        "read-only file system",
        "unable to open database",
        "sandbox-exec:",
    ]) {
        "격리 환경에서 필요한 접근이 거부되었습니다."
    } else if has(&[
        "network",
        "dns",
        "connect",
        "timed out",
        "timeout",
        "error sending request",
        "certificate",
        "tls handshake",
    ]) {
        "네트워크 연결을 확인해 주세요."
    } else if has(&["api_error", "api error", "failed to fetch"]) {
        "구독 서비스에서 요청을 처리하지 못했습니다."
    } else {
        fallback
    };
    let label = match stage {
        Stage::Signature => "서명 확인",
        Stage::Isolation => "격리 확인",
        Stage::Login(_) => "로그인 확인",
        Stage::Catalog(_) => "모델 조회",
        Stage::Translate(_) => "번역",
    };
    format!("[{label}] {reason}")
}
