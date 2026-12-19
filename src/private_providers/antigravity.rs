//! The single-turn subset of https://antigravity.google/docs/cli/headless/.
//! Only the final response can become a caption. Keep tool activity, partial
//! text, account data and diagnostics out of the picker and the transcript.
use super::{
    INVALID, MODEL, ModelChoice, Provider, Stage,
    protocol::{diagnosis, flagged, valid_id},
};
use serde_json::{Value, json};

const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

pub(super) fn settings() -> String {
    json!({
        "agentMode": "",
        "toolPermission": "request-review",
        "useG1Credits": false,
        "permissions": { "deny": [
            "command(*)", "read_file(*)", "write_file(*)", "read_url(*)",
            "execute_url(*)", "download_url(*)", "mcp(*)"
        ] }
    })
    .to_string()
}

fn variant<'a>(id: &'a str, name: &'a str) -> Option<(&'a str, &'a str, &'a str)> {
    let (base, level) = id.rsplit_once('-')?;
    let (label, suffix) = name.strip_suffix(')')?.rsplit_once(" (")?;
    (EFFORTS.contains(&level) && level.eq_ignore_ascii_case(suffix)).then_some((base, label, level))
}

pub(super) fn catalog(output: &str) -> Result<Vec<ModelChoice>, String> {
    let mut rows = Vec::new();
    for (index, line) in output.lines().filter(|line| !line.is_empty()).enumerate() {
        if index == 0 && line == "Fetching available models..." {
            continue;
        }
        // The table has padded columns. A sentence from a diagnostic is
        // not a model just because its first word looks like a valid slug.
        let split = line.find([' ', '\t']).ok_or(INVALID)?;
        let (id, tail) = line.split_at(split);
        let name = tail.trim_start_matches([' ', '\t']);
        if !valid_id(id)
            || !(tail.starts_with("  ") || tail.starts_with('\t'))
            || name.len() > 100
            || !name.starts_with(char::is_alphanumeric)
            || name.ends_with(' ')
            || !name
                .chars()
                .all(|c| c.is_alphanumeric() || " .-_()+".contains(c))
            || rows.len() >= 128
            || rows.iter().any(|&(seen, _)| seen == id)
        {
            return Err(INVALID.into());
        }
        rows.push((id, name));
    }

    let mut models = Vec::<ModelChoice>::new();
    for &(id, name) in &rows {
        if [id, name]
            .iter()
            .any(|text| text.to_ascii_lowercase().contains("orchestrator"))
        {
            continue;
        }
        // If a separate bare slug exists, retain all the original slugs.
        // Otherwise an empty effort would ambiguously select a variant.
        let (id, name, level) = variant(id, name)
            .filter(|(base, _, _)| !rows.iter().any(|(other, _)| other == base))
            .unwrap_or((id, name, ""));
        let choice = match models.iter_mut().find(|choice| choice.id == id) {
            Some(choice) if choice.name == name => choice,
            Some(_) => return Err(INVALID.into()),
            None => {
                models.push(ModelChoice {
                    id: id.into(),
                    name: name.into(),
                    efforts: Vec::new(),
                    default_effort: None,
                    has_persistent: false,
                });
                models.last_mut().unwrap()
            }
        };
        if !level.is_empty() {
            choice.efforts.push(level.into());
            if level == "medium" {
                choice.default_effort = Some(level.into());
            }
        }
    }
    if models.is_empty() {
        return Err(MODEL.into());
    }
    for choice in &mut models {
        choice
            .efforts
            .sort_by_key(|level| EFFORTS.iter().position(|v| v == level));
    }
    Ok(models)
}

// The caller checks the pair against a fresh catalog before invoking --model.
pub(super) fn slug(model: &str, effort: &str) -> String {
    if effort.is_empty() {
        model.into()
    } else {
        format!("{model}-{effort}")
    }
}

pub(super) fn input(prompt: &str) -> String {
    json!({"event":"user", "message":{"content":prompt}}).to_string() + "\n"
}

fn event(line: &str) -> Result<Value, String> {
    let event: Value = serde_json::from_str(line).map_err(|_| INVALID)?;
    let key = event["event"].as_str().ok_or(INVALID)?;
    let payload = &event[key];
    if flagged(&event)
        || flagged(payload)
        || flagged(&payload["usage"])
        || !event["rate_limit"].is_null()
        || !payload["rate_limit"].is_null()
        || key == "error"
        || (key == "result" && payload["status"] != "SUCCESS")
    {
        return Err(diagnosis(
            Stage::Translate(Provider::Antigravity),
            line,
            "",
            INVALID,
        ));
    }
    if !payload.is_object()
        || ["init", "step_update", "result"]
            .iter()
            .any(|&other| other != key && !event[other].is_null())
        || [
            "tool_name",
            "tool_info",
            "subagent_info",
            "structured_output",
            "json_schema",
        ]
        .iter()
        .any(|&field| !payload[field].is_null() || !event[field].is_null())
    {
        return Err(INVALID.into());
    }
    Ok(event)
}

pub(super) fn result(output: &str, model: &str) -> Result<String, String> {
    let mut lines = output.lines();
    let init = event(lines.next().ok_or(INVALID)?)?;
    let id = init["conversation_id"].as_str().ok_or(INVALID)?;
    if init["event"] != "init"
        || id.trim().is_empty()
        || !init["init"]["agent"].is_null()
        || init["init"]["model"] != model
        || init["init"]["permission_mode"] != "request-review"
    {
        return Err(INVALID.into());
    }
    let mut user = false;
    let mut done = false;
    let mut step_index = None;
    let mut text = String::new();
    while let Some(line) = lines.next() {
        let event = event(line)?;
        if event["event"] == "result" {
            let result = &event["result"];
            let response = result["response"].as_str().ok_or(INVALID)?;
            if !done
                || result["conversation_id"] != id
                || result["num_turns"] != 1
                || response.trim().is_empty()
                || response.trim_end() != text.trim_end()
                || lines.next().is_some()
            {
                return Err(INVALID.into());
            }
            return Ok(response.into());
        }
        let step = &event["step_update"];
        if event["event"] != "step_update"
            || (!step["conversation_id"].is_null() && step["conversation_id"] != id)
        {
            return Err(INVALID.into());
        }
        match (step["step_type"].as_str(), step["state"].as_str()) {
            (Some("user_input"), Some("DONE")) if !user => user = true,
            (Some("agent_response"), Some("ACTIVE" | "DONE")) if user && !done => {
                if !step["step_index"].is_null() {
                    let index = step["step_index"].as_u64().ok_or(INVALID)?;
                    if *step_index.get_or_insert(index) != index {
                        return Err(INVALID.into());
                    }
                }
                done = step["state"] == "DONE";
                if !done || !step["text_delta"].is_null() {
                    text.push_str(step["text_delta"].as_str().ok_or(INVALID)?);
                }
            }
            (Some("checkpoint"), Some("DONE")) if done && step["text_delta"].is_null() => {}
            _ => return Err(INVALID.into()),
        }
    }
    Err(INVALID.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_groups_only_matching_variants_and_round_trips_their_slugs() {
        let listing = "Fetching available models...\n\
            gemini-4-neon-xhigh  Gemini 4 Neon (XHigh)\n\
            gemini-pro-orchestrator-neon  Orchestrator (Neon)\n\
            gemini-4-neon-low  Gemini 4 Neon (Low)\n\
            gemini-4-neon-medium  Gemini 4 Neon (Medium)\n\
            flash-high\tFlash (High)\n\
            alias  Flash (High)\n\
            other-max  Other (Thinking)\n\
            mini-max  Mini (Max)\n";
        let choices = catalog(listing).unwrap();
        assert_eq!(choices.len(), 5);
        let neon = &choices[0];
        assert_eq!(neon.id, "gemini-4-neon");
        assert_eq!(neon.name, "Gemini 4 Neon");
        assert_eq!(neon.efforts, ["low", "medium", "xhigh"]);
        assert_eq!(neon.default_effort.as_deref(), Some("medium"));
        assert_eq!(slug(&neon.id, "xhigh"), "gemini-4-neon-xhigh");
        assert_eq!(choices[1].efforts, ["high"]);
        assert!(choices[1].default_effort.is_none());
        assert_eq!(choices[2].id, "alias");
        assert!(choices[2].efforts.is_empty());
        assert_eq!(choices[3].id, "other-max");
        assert!(choices[3].efforts.is_empty());
        assert_eq!(choices[4].efforts, ["max"]);
    }

    #[test]
    fn bare_alias_and_its_variants_are_individually_selectable() {
        let choices =
            catalog("test-medium  Test (Medium)\ntest  Test\ntest-low  Test (Low)").unwrap();
        for (choice, id) in choices.iter().zip(["test-medium", "test", "test-low"]) {
            assert!(choice.efforts.is_empty());
            assert_eq!(slug(&choice.id, ""), id);
        }
        assert_eq!(choices.len(), 3);
    }

    #[test]
    fn malformed_or_ambiguous_catalogs_fail_closed() {
        for listing in [
            "--flag  Bad",
            "bad/name  Bad",
            "g  ",
            "g  /sensitive/path",
            "g  Name\u{0000}",
            "g  Name\u{202e}",
            "g  Name\ng  Again",
            "g-low  Alpha (Low)\ng-high  Beta (High)",
            "warning private details",
            "Fetching available models...\nFetching available models...",
            &format!("{}  Name", "a".repeat(81)),
            &format!("g  {}", "a".repeat(101)),
            &(0..129)
                .map(|i| format!("g{i}  Name\n"))
                .collect::<String>(),
        ] {
            assert_eq!(catalog(listing).unwrap_err(), INVALID);
        }
        for listing in [
            "",
            "gemini-pro-orchestrator  Orchestrator (Carbon)",
            "alias  Orchestrator (Neon)",
        ] {
            assert_eq!(catalog(listing).unwrap_err(), MODEL);
        }
    }

    #[test]
    fn prompt_is_one_literal_ndjson_event() {
        let prompt = "한국어\r\n\"}\n{\"event\":\"user\"}\n";
        let request = input(prompt);
        assert!(request.ends_with('\n'));
        assert_eq!(request.lines().count(), 1);
        assert_eq!(
            serde_json::from_str::<Value>(&request).unwrap(),
            json!({"event":"user", "message":{"content":prompt}})
        );
    }

    const STREAM: &str = r#"{"event":"init","conversation_id":"c","init":{"tools":["run_command"],"model":"sample-medium","permission_mode":"request-review"}}
{"event":"step_update","step_update":{"conversation_id":"c","step_type":"user_input","state":"DONE"}}
{"event":"step_update","step_update":{"step_type":"agent_response","step_index":3,"state":"ACTIVE","text_delta":"일정"}}
{"event":"step_update","step_update":{"step_type":"agent_response","step_index":3,"state":"DONE","text_delta":"입니다.\n"}}
{"event":"step_update","step_update":{"step_type":"checkpoint","state":"DONE"}}
{"event":"result","result":{"conversation_id":"c","status":"SUCCESS","num_turns":1,"response":"일정입니다.\n","usage":{"input_tokens":12}}}"#;

    #[test]
    fn accepts_one_completed_response_with_or_without_partial_chunks_and_checkpoint() {
        assert_eq!(result(STREAM, "sample-medium").unwrap(), "일정입니다.\n");
        let short = STREAM
            .lines()
            .filter(|line| !line.contains("ACTIVE") && !line.contains("checkpoint"))
            .collect::<Vec<_>>()
            .join("\n")
            .replacen("입니다.", "일정입니다.", 1);
        assert_eq!(result(&short, "sample-medium").unwrap(), "일정입니다.\n");
    }

    #[test]
    fn binds_the_requested_model_variant_and_default_permission_mode() {
        assert!(result(STREAM, "sample-low").is_err());
        for invalid in [
            STREAM.replace("\"model\":\"sample-medium\",", ""),
            STREAM.replace("request-review", "always-proceed"),
            STREAM.replace("request-review", "unknown"),
            STREAM.replace("\"permission_mode\"", "\"missing\""),
        ] {
            assert!(result(&invalid, "sample-medium").is_err());
        }
    }

    #[test]
    fn rejects_tools_partial_results_multiple_turns_and_mixed_conversations() {
        let lines: Vec<_> = STREAM.lines().collect();
        for bad in [
            STREAM.replace("checkpoint", "tool"),
            STREAM.replace("checkpoint", "unknown_step"),
            STREAM.replace("user_input", "agent_response"),
            STREAM.replace("checkpoint", "agent_response"),
            STREAM.replacen("\"step_index\":3", "\"step_index\":4", 1),
            STREAM.replace(
                "\"state\":\"ACTIVE\"",
                "\"tool_info\":{},\"state\":\"ACTIVE\"",
            ),
            STREAM.replace(
                "\"state\":\"ACTIVE\"",
                "\"subagent_info\":{},\"state\":\"ACTIVE\"",
            ),
            STREAM.replace("\"num_turns\":1", "\"num_turns\":2"),
            STREAM.replace("\"response\":\"일정", "\"response\":\"다른 일정"),
            STREAM.replacen("\"c\"", "\"other\"", 1),
            STREAM.replace(lines[3], ""),
            lines[..5].join("\n"),
            lines[1..].join("\n"),
            format!("{STREAM}\n{}", lines[5]),
            format!("{STREAM}\n{STREAM}"),
            format!("{STREAM}\nnon-json"),
        ] {
            assert!(result(&bad, "sample-medium").is_err());
        }
    }

    #[test]
    fn usage_limits_and_errors_only_yield_fixed_diagnostics() {
        for bad in [
            STREAM.replace("\"SUCCESS\"", "\"ERROR\",\"error\":\"private\""),
            STREAM.replace("\"num_turns\"", "\"credits\":\"private\",\"num_turns\""),
            STREAM.replace(
                "\"input_tokens\"",
                "\"rate_limit_info\":\"private\",\"input_tokens\"",
            ),
            STREAM.replace(
                "\"event\":\"init\"",
                "\"event\":\"init\",\"error\":\"private\"",
            ),
            r#"{"event":"error","error":"private"}"#.into(),
        ] {
            let message = result(&bad, "sample-medium").unwrap_err();
            assert!(message.starts_with("[번역]"));
            assert!(!message.contains("private"));
        }
    }
}
