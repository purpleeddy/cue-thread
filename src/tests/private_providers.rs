use super::*;
use serde_json::json;

// Codex 0.178 reports the code-mode host this app disables as a pre-turn
// error item. Other releases may word it differently or add more notices.
const HOST_NOTICE: &str = "Code Mode is unavailable because code-mode host is disabled. Code mode will fail closed; enable `features.code_mode_host` and install `codex-code-mode-host`.";

fn mock(provider: Provider) -> Session {
    let session = Session {
        provider,
        home: "/private/tmp/cue-nonexistent-home".into(),
        binary: Executable::new(
            "/bin/cat".into(),
            &fs::symlink_metadata("/bin/cat").unwrap(),
        ),
        temp: temp_dir().unwrap(),
        features: None,
    };
    fs::create_dir(session.work()).unwrap();
    session
}

#[test]
fn scan_uses_only_fixed_directories_and_reports_each_verified_provider_once() {
    let fixture = mock(Provider::Codex);
    let home = &fixture.temp;
    let dirs = [home.join(".local/bin"), home.join("second")];
    assert_eq!(
        bin_dirs(home),
        [
            dirs[0].clone(),
            "/opt/homebrew/bin".into(),
            "/usr/local/bin".into()
        ]
    );
    for dir in &dirs {
        fs::create_dir_all(dir).unwrap();
    }
    let codex = home.join("native-codex");
    let claude = home.join("native-claude");
    let agy = home.join("native-agy");
    let marker = home.join("executed");
    for file in [&codex, &claude, &agy] {
        fs::write(file, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
        fs::set_permissions(file, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let signed = |provider, path: &Path, _: Instant| {
        Ok(match provider {
            Provider::Codex => path == codex,
            Provider::Claude => path == claude,
            Provider::Antigravity => path == agy,
        })
    };
    let empty = scan_in(&dirs, signed);
    assert!(empty.installed.is_empty() && empty.failed.is_empty() && empty.invalid.is_empty());
    symlink(&claude, dirs[0].join("claude")).unwrap();
    assert_eq!(scan_in(&dirs, signed).installed, [Provider::Claude]);
    // An incompatible wrapper must not mask a later, verified native binary.
    symlink(&claude, dirs[0].join("codex")).unwrap();
    symlink(&codex, dirs[1].join("codex")).unwrap();
    symlink(&claude, dirs[1].join("claude")).unwrap();
    symlink(&agy, dirs[0].join("agy")).unwrap();
    let verified = scan_in(&dirs, signed);
    assert_eq!(verified.installed, Provider::ALL);
    assert!(verified.invalid.is_empty() && verified.failed.is_empty());
    assert_eq!(
        resolve(Provider::Codex, &dirs, &|provider, path| signed(
            provider,
            path,
            Instant::now()
        ))
        .unwrap(),
        Resolution::Verified(Executable::new(codex.clone(), &codex.metadata().unwrap()))
    );
    let partial = scan_in(&dirs, |provider, path, deadline| match provider {
        Provider::Codex => Err(FAILED),
        Provider::Claude => Ok(path == claude && deadline > Instant::now()),
        Provider::Antigravity => Ok(path == agy && deadline > Instant::now()),
    });
    assert_eq!(partial.failed, [Provider::Codex]);
    assert!(partial.invalid.is_empty());
    assert_eq!(partial.installed, [Provider::Claude, Provider::Antigravity]);
    assert!(!marker.exists());
}

#[test]
fn a_cli_replaced_after_verification_cannot_receive_the_translation() {
    let mut session = mock(Provider::Antigravity);
    let dir = session.work();
    let file = dir.join("agy");
    let replacement = dir.join("updated");
    for path in [&file, &replacement] {
        fs::write(path, "synthetic").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let Resolution::Verified(verified) =
        resolve(Provider::Antigravity, &[dir], &|_, _| Ok(true)).unwrap()
    else {
        panic!()
    };
    session.binary = verified;
    assert!(session.command().is_ok());
    fs::rename(replacement, &file).unwrap();
    assert!(session.translation("chosen", "medium").is_err());
}

#[test]
fn scan_distinguishes_missing_rejected_and_failed_providers() {
    let fixture = mock(Provider::Codex);
    let dir = fixture.work();
    let dirs = std::slice::from_ref(&dir);
    let signed = |provider, _: &Path, _: Instant| match provider {
        Provider::Codex => Ok(false),
        Provider::Claude => Err(FAILED),
        Provider::Antigravity => panic!("missing agy must not run a check"),
    };
    symlink("/bin/cat", dir.join("claude")).unwrap();
    let missing = scan_in(dirs, signed);
    assert!(missing.installed.is_empty() && missing.invalid.is_empty());
    assert_eq!(missing.failed, [Provider::Claude]);

    symlink("/bin/cat", dir.join("codex")).unwrap();
    let mixed = scan_in(dirs, signed);
    assert!(mixed.installed.is_empty());
    assert_eq!(mixed.invalid, [Provider::Codex]);
    assert_eq!(mixed.failed, [Provider::Claude]);

    let global = Inventory::scan_failed();
    assert!(global.installed.is_empty() && global.invalid.is_empty());
    assert_eq!(global.failed, Provider::ALL);
}

#[test]
fn scan_rejects_non_executables_broken_links_and_untrusted_signatures() {
    let fixture = mock(Provider::Codex);
    let dir = fixture.work();
    let dirs = std::slice::from_ref(&dir);
    let candidate = dir.join("codex");
    fs::write(&candidate, "not executable").unwrap();
    fs::create_dir(dir.join("claude")).unwrap();
    let launcher = dir.join("Antigravity.app/Contents/MacOS/agy");
    fs::create_dir_all(launcher.parent().unwrap()).unwrap();
    fs::write(&launcher, "not a CLI").unwrap();
    fs::set_permissions(&launcher, fs::Permissions::from_mode(0o700)).unwrap();
    symlink(launcher, dir.join("agy")).unwrap();
    let rejected = scan_in(dirs, |_, _, _| panic!("not an executable"));
    assert!(rejected.installed.is_empty() && rejected.failed.is_empty());
    assert_eq!(rejected.invalid, Provider::ALL);
    fs::remove_file(&candidate).unwrap();
    symlink(dir.join("missing"), &candidate).unwrap();
    assert_eq!(
        resolve(Provider::Codex, dirs, &|_, _| panic!("broken link")).unwrap(),
        Resolution::Rejected
    );
    fs::remove_file(&candidate).unwrap();
    let marker = dir.join("executed");
    fs::write(
        &candidate,
        format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
    )
    .unwrap();
    fs::set_permissions(&candidate, fs::Permissions::from_mode(0o700)).unwrap();
    let deadline = Instant::now() + CHECK_TIMEOUT;
    let unsigned = scan_in(dirs, |provider, path, deadline| {
        verify(provider, path, deadline, &|| false)
    });
    assert!(unsigned.installed.is_empty() && unsigned.failed.is_empty());
    assert_eq!(unsigned.invalid, Provider::ALL);
    assert!(!marker.exists());
    // Even a real, signed system tool cannot stand in for a provider.
    assert!(!verify(Provider::Claude, Path::new("/bin/cat"), deadline, &|| false).unwrap());
    assert_eq!(
        verify(Provider::Codex, &candidate, deadline, &|| true),
        Err(CANCELLED)
    );
    let partial = scan_in(dirs, |_, _, _| Err(FAILED));
    assert_eq!(partial.failed, [Provider::Codex]);
    assert_eq!(partial.invalid, [Provider::Claude, Provider::Antigravity]);
    assert_eq!(
        scan_in(&[".".into()], |_, _, _| panic!("relative path")).failed,
        Provider::ALL
    );
}

#[test]
fn auth_rejects_keys_and_non_personal_logins() {
    assert!(signed_in(Provider::Codex, "Logged in using ChatGPT\n"));
    assert!(!signed_in(Provider::Codex, "Logged in using an API key"));
    let account = json!({
        "loggedIn":true, "authMethod":"claude.ai", "apiProvider":"firstParty",
        "storedClaudeAiLogin":true, "forcedLoginMethod":"claudeai", "subscriptionType":"max"
    });
    assert!(signed_in(Provider::Claude, &account.to_string()));
    let cli_login = json!({"loggedIn":true, "authMethod":"oauth_token",
        "apiProvider":"firstParty", "forcedLoginMethod":"claudeai"});
    assert!(signed_in(Provider::Claude, &cli_login.to_string()));
    for (field, value) in [
        ("authMethod", "oauth_token"),
        ("authMethod", "api_key"),
        ("subscriptionType", "enterprise"),
        ("apiProvider", "bedrock"),
    ] {
        let mut invalid = account.clone();
        invalid[field] = json!(value);
        assert!(!signed_in(Provider::Claude, &invalid.to_string()));
    }
}

#[test]
fn diagnostics_only_return_stage_and_known_categories() {
    let private = "user/secret-1234";
    for (detail, expected) in [
        ("rate_limit_error", "한도"),
        ("usage credits", "한도"),
        ("unknown model", "모델"),
        ("authentication_error", "로그인"),
        ("operation not permitted", "거부"),
        ("connection reset", "네트워크"),
        ("unrecognized option", "옵션"),
        ("unclassified failure", FAILED),
    ] {
        let message = format!("{private} {detail}");
        for (stdout, stderr) in [("", message.as_str()), (message.as_str(), "")] {
            let result = diagnosis(Stage::Translate(Provider::Codex), stdout, stderr, FAILED);
            assert!(result.starts_with("[번역]"));
            assert!(result.contains(expected));
            assert!(!result.contains(private));
        }
    }
    let error = json!({"type":"error", "message":format!("{private} quota exceeded")});
    let result = codex_result(&error.to_string()).unwrap_err();
    assert!(result.contains("한도") && !result.contains(private));
}

#[test]
fn catalog_filters_hidden_models_and_unbounded_work() {
    let fixtures = json!({"models":[
        {"slug":"hidden","visibility":"hide"},
        {"slug":"gpt-test","visibility":"list","display_name":"Test",
            "default_reasoning_level":"low",
            "supported_reasoning_levels":[{"effort":"low"},{"effort":"persistent"}]}
    ]});
    assert_eq!(
        catalog(&fixtures.to_string()).unwrap(),
        vec![ModelChoice {
            id: "gpt-test".into(),
            name: "Test".into(),
            efforts: vec!["low".into()],
            default_effort: Some("low".into()),
            has_persistent: true,
        }]
    );
    for invalid in ["", "-m", "../local", "bad name", "model\n", "$(command)"] {
        let mut data = fixtures.clone();
        data["models"][1]["slug"] = json!(invalid);
        assert_eq!(catalog(&data.to_string()).unwrap_err(), INVALID);
    }
}

#[test]
fn catalog_preserves_per_model_order_defaults_and_new_levels() {
    let data = json!({"models":[
        {"slug":"gpt-6.3-astra","visibility":"list","display_name":"Astra",
            "default_reasoning_level":"low",
            "supported_reasoning_levels":[
                {"effort":"low"},{"effort":"medium"},{"effort":"high"},{"effort":"xhigh"},
                {"effort":"max"},{"effort":"ultra"},{"effort":"persistent"}
            ]},
        {"slug":"gpt-other","visibility":"list","display_name":"Other",
            "default_reasoning_level":"minimal",
            "supported_reasoning_levels":[
                {"effort":"none"},{"effort":"minimal"},{"effort":"none"},{"effort":"new-level_2"}
            ]}
    ]});
    let choices = catalog(&data.to_string()).unwrap();
    assert_eq!(choices.len(), 2);
    let astra = &choices[0];
    assert_eq!(
        astra.efforts,
        ["low", "medium", "high", "xhigh", "max", "ultra"]
    );
    assert_eq!(astra.default_effort.as_deref(), Some("low"));
    assert!(astra.has_persistent);
    assert!(!supports_effort(&astra.efforts, "persistent"));
    assert!(!supports_effort(&astra.efforts, ""));
    let other = &choices[1];
    assert_eq!(other.efforts, ["none", "minimal", "new-level_2"]);
    assert_eq!(other.default_effort.as_deref(), Some("minimal"));
    assert!(!other.has_persistent);
    assert!(supports_effort(&other.efforts, "none"));
    assert!(supports_effort(&other.efforts, "new-level_2"));
    assert!(!supports_effort(&other.efforts, "medium"));
}

#[test]
fn catalog_never_offers_untrusted_or_incompatible_levels() {
    let mut model = json!({"slug":"test","visibility":"list","display_name":"Test",
        "default_reasoning_level":"persistent",
        "supported_reasoning_levels":[{"effort":"high"}]});
    for value in [
        "",
        "--help",
        "x\ny",
        "a\"b",
        "a=b",
        "a.b",
        "two words",
        "low\u{0}",
        "High",
        "최고",
        "ultracode",
        "persistent",
        &"x".repeat(33),
    ] {
        assert!(!supports_effort(&[value.into()], value));
        model["supported_reasoning_levels"]
            .as_array_mut()
            .unwrap()
            .push(json!({"effort":value}));
    }
    let choice = catalog(&json!({"models":[&model]}).to_string())
        .unwrap()
        .remove(0);
    assert_eq!(choice.efforts, ["high"]);
    assert!(choice.has_persistent);
    assert!(choice.default_effort.is_none());
    for invalid in [
        json!(null),
        json!("low"),
        json!(vec![json!({"effort":"high"}); 65]),
    ] {
        model["supported_reasoning_levels"] = invalid;
        assert_eq!(
            catalog(&json!({"models":[&model]}).to_string()).unwrap_err(),
            INVALID
        );
    }
}

#[test]
fn only_explicitly_unconfigurable_models_accept_no_effort() {
    let mut model = json!({"slug":"test","visibility":"list","display_name":"Test",
        "supported_reasoning_levels":[]});
    let choice = catalog(&json!({"models":[&model]}).to_string())
        .unwrap()
        .remove(0);
    assert!(choice.efforts.is_empty());
    assert!(supports_effort(&choice.efforts, ""));
    assert!(!supports_effort(&choice.efforts, "none"));
    assert!(choice.default_effort.is_none());
    assert!(!choice.has_persistent);
    model["default_reasoning_level"] = json!("persistent");
    assert_eq!(
        catalog(&json!({"models":[&model]}).to_string()).unwrap_err(),
        MODEL
    );
    model["default_reasoning_level"] = json!(null);
    for level in [
        json!({"effort":"persistent"}),
        json!({"effort":"--help"}),
        json!({}),
    ] {
        model["supported_reasoning_levels"] = json!([level]);
        assert_eq!(
            catalog(&json!({"models":[&model]}).to_string()).unwrap_err(),
            MODEL
        );
    }
}

#[test]
fn claude_offers_first_party_aliases_without_a_version_gate() {
    let choices = mock(Provider::Claude).models(&|| false).unwrap();
    assert_eq!(choices.len(), 3);
    for (choice, (alias, name)) in
        choices
            .iter()
            .zip([("sonnet", "Sonnet"), ("opus", "Opus"), ("haiku", "Haiku")])
    {
        assert_eq!(choice.id, alias);
        assert_eq!(choice.name, format!("Claude {name} (별칭)"));
        assert_eq!(choice.efforts, ["low", "medium", "high", "xhigh", "max"]);
        assert_eq!(choice.default_effort.as_deref(), Some("medium"));
        assert!(!choice.has_persistent);
        assert!(!supports_effort(&choice.efforts, "ultracode"));
    }
}

#[test]
fn rejects_unsafe_input_before_opening_any_cli() {
    assert!(discover("../bin", &|| false).is_err());
    assert_eq!(
        complete("codex", "test", "sample", "low", &|| true).unwrap_err(),
        CANCELLED
    );
    assert!(complete("codex", "-m", "sample", "low", &|| false).is_err());
    assert!(complete("claude", "sonnet", "sample", "--help", &|| false).is_err());
    assert!(
        complete("codex", "test", &"a".repeat(TEXT_BYTES + 1), "low", &|| {
            false
        })
        .is_err()
    );
}

#[test]
fn codex_requires_a_single_completed_text_response() {
    let events = r#"{"type":"thread.started"}
{"type":"turn.started"}
{"type":"item.completed","item":{"type":"agent_message","text":"번역"}}
{"type":"turn.completed","usage":{"input_tokens":5}}"#;
    assert_eq!(codex_result(events).unwrap(), "번역");
    let warning = json!({"type":"item.completed","item":{
        "id":"item_0", "type":"error", "message":HOST_NOTICE}});
    let before_turn = events.replace(
        r#"{"type":"turn.started"}"#,
        &format!("{warning}\n{{\"type\":\"turn.started\"}}"),
    );
    assert_eq!(codex_result(&before_turn).unwrap(), "번역");
    // Version-tolerant: other pre-turn notices, progress events without an
    // item, and streamed message updates do not change the result.
    for good in [
        before_turn.replace(HOST_NOTICE, "another release notice"),
        format!("{warning}\n{before_turn}"),
        events.replace(
            r#"{"type":"turn.started"}"#,
            "{\"type\":\"turn.started\"}\n{\"type\":\"session.heartbeat\",\"step\":1}",
        ),
        events.replace(
            r#"{"type":"item.completed","item":{"type":"agent_message","text":"번역"}}"#,
            "{\"type\":\"item.updated\",\"item\":{\"type\":\"agent_message\",\"text\":\"번\"}}\n{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"번역\"}}",
        ),
    ] {
        assert_eq!(codex_result(&good).unwrap(), "번역", "{good}");
    }
    let notice = |message: &str| {
        json!({"type":"item.completed","item":{"type":"error","message":message}}).to_string()
    };
    for bad in [
        before_turn.replace(r#""message":"Code"#, r#""usage_limit":1,"message":"Code"#),
        format!("{}\n{events}", notice("This request is billed to credits (pay-as-you-go).")),
        format!("{}\n{events}", notice("Model gpt-test is unavailable, falling back to gpt-other.")),
        format!("{}\n{events}", vec![notice("notice"); 9].join("\n")),
        format!("{{\"type\":\"turn.completed\"}}\n{events}"),
        events.replace(
            r#"{"type":"turn.started"}"#,
            "{\"type\":\"turn.started\"}\n{\"type\":\"turn.aborted\"}",
        ),
        events.replace(
            r#"{"type":"turn.started"}"#,
            "{\"type\":\"turn.started\"}\n{\"type\":\"item.cancelled\"}",
        ),
        events.replace(
            r#"{"type":"thread.started"}"#,
            r#"{"type":"thread.started"}
{"type":"item.completed","item":{"type":"command_execution","command":"ls"}}"#,
        ),
        events.replace(
            r#"{"type":"turn.completed""#,
            "{\"type\":\"item.delta\",\"item\":{\"type\":\"command_execution\"}}\n{\"type\":\"turn.completed\"",
        ),
        events.replace(
            r#"{"type":"turn.completed""#,
            "{\"type\":\"turn.started\"}\n{\"type\":\"turn.completed\"",
        ),
        events.replace(
            r#"{"type":"turn.started"}"#,
            &format!("{{\"type\":\"turn.started\"}}\n{warning}"),
        ),
        events.replace("agent_message", "command_execution"),
        events.replace("agent_message", "mcp_tool_call"),
        events.replace("turn.completed", "turn.failed"),
        events.replace("usage", "credits"),
        format!("{events}\n{events}"),
        events.lines().take(3).collect::<Vec<_>>().join("\n"),
        "unstructured private text".to_owned(),
    ] {
        assert!(codex_result(&bad).is_err());
    }
}

#[test]
fn claude_rejects_refusals_tool_use_errors_and_model_switches() {
    let result = json!({"type":"result","subtype":"success","is_error":false,
        "result":"번역","num_turns":1,"stop_reason":"end_turn","permission_denials":[],
        "modelUsage":{"claude-sonnet-test":{}}});
    assert_eq!(
        claude_result(&result.to_string(), "sonnet").unwrap(),
        "번역"
    );
    assert!(claude_result(&result.to_string(), "opus").is_err());
    for (field, value) in [
        ("subtype", json!("error_max_turns")),
        ("is_error", json!(true)),
        ("stop_reason", json!("refusal")),
        ("stop_reason", json!("tool_use")),
        ("permission_denials", json!([{}])),
        ("api_error_status", json!(429)),
        ("usage", json!({"is_using_overage":true})),
    ] {
        let mut bad = result.clone();
        bad[field] = value;
        assert!(claude_result(&bad.to_string(), "sonnet").is_err());
    }
}

#[test]
fn antigravity_login_hint_is_scoped_and_never_echoes_account_details() {
    for error in [
        "Error: Please sign in to view available models. Launch the CLI without arguments to sign in.",
        "Authentication required. Run 'agy' to log in, then retry.",
    ] {
        let response = format!("{error} private@example.invalid");
        let message = diagnosis(Stage::Catalog(Provider::Antigravity), "", &response, FAILED);
        assert_eq!(
            message,
            "터미널에서 agy login으로 로그인한 뒤 다시 연결하세요."
        );
        let other = diagnosis(Stage::Catalog(Provider::Codex), "", &response, FAILED);
        assert!(!other.contains("agy") && !other.contains("private"));
    }
}

#[test]
fn signed_in_antigravity_may_still_require_google_account_verification() {
    assert!(signed_in(
        Provider::Antigravity,
        "Signed in as private@example.invalid\n"
    ));
    assert!(!signed_in(Provider::Antigravity, "Not signed in"));
    for bad in [
        "Signed incorrectly",
        "Signed in as ",
        "Signed in as user\nNot signed in",
    ] {
        assert!(!signed_in(Provider::Antigravity, bad));
    }
    for stage in [
        Stage::Login(Provider::Antigravity),
        Stage::Catalog(Provider::Antigravity),
        Stage::Translate(Provider::Antigravity),
    ] {
        let message = diagnosis(
            stage,
            "",
            "Your current account is not eligible. Verify your account at https://example.invalid/private",
            FAILED,
        );
        assert_eq!(
            message,
            "Google 계정 확인이 필요합니다. 터미널에서 agy models를 실행해 안내를 따라 주세요."
        );
        let denied = diagnosis(
            stage,
            "Account is not eligible. private@example.invalid",
            "",
            FAILED,
        );
        assert_eq!(
            denied,
            "이 계정으로 Antigravity를 사용할 수 없습니다. 터미널에서 agy models로 확인하세요."
        );
    }
}

#[test]
fn antigravity_detects_account_gates_even_on_successful_exits_and_error_events() {
    for stage in [
        Stage::Login(Provider::Antigravity),
        Stage::Catalog(Provider::Antigravity),
    ] {
        for script in ["echo 'Please sign in'", "echo 'Please sign in' >&2"] {
            let response = run(
                Command::new("/bin/sh").args(["-c", script]),
                "",
                stage,
                100,
                Instant::now() + CHECK_TIMEOUT,
                &|| false,
            );
            assert!(response.unwrap_err().contains("agy login"));
        }
    }
    let error = json!({"event":"error","error":{"message":"verify your account at https://example.invalid/private"}});
    let message = antigravity::result(&error.to_string(), "chosen").unwrap_err();
    assert!(message.contains("agy models") && !message.contains("private"));
}

#[test]
fn offline_commands_only_add_a_network_denial() {
    for provider in Provider::ALL {
        let session = mock(provider);
        let args = |command: Command| {
            command
                .get_args()
                .map(|arg| arg.to_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        let online = args(session.command().unwrap());
        let offline = args(session.sandboxed(true).unwrap());
        assert!(!online.iter().any(|arg| arg.contains("(deny network*)")));
        assert_eq!(online.len(), offline.len());
        for (online, offline) in online.iter().zip(&offline) {
            if online != offline {
                assert_eq!(format!("{online}\n(deny network*)"), *offline);
            }
        }
    }
}

#[test]
fn claude_isolation_check_uses_the_translation_options_offline() {
    let session = mock(Provider::Claude);
    let mut probe = session.sandboxed(true).unwrap();
    claude_print(&mut probe, "haiku", "", true);
    let probe: Vec<_> = probe
        .get_args()
        .map(|a| a.to_str().unwrap().to_owned())
        .collect();
    let translation: Vec<_> = session
        .translation("haiku", "")
        .unwrap()
        .get_args()
        .map(|a| a.to_str().unwrap().to_owned())
        .collect();
    assert!(probe.iter().any(|arg| arg.ends_with("(deny network*)")));
    assert!(
        probe
            .windows(2)
            .any(|pair| pair == ["--output-format", "stream-json"])
    );
    assert!(probe.contains(&"--verbose".to_owned()));
    // Apart from the stream format and the network denial, the options match.
    let strip = |args: &[String]| {
        args.iter()
            .filter(|arg| !["json", "stream-json", "--verbose"].contains(&arg.as_str()))
            .map(|arg| arg.trim_end_matches("\n(deny network*)").to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(strip(&probe), strip(&translation));
}

#[test]
fn claude_isolation_requires_no_tools_mcp_servers_or_commands() {
    let init = json!({"type":"system","subtype":"init","tools":[],"mcp_servers":[],
        "slash_commands":[],"agents":["claude"],"model":"claude-haiku-5-5"});
    let stream = |init: &serde_json::Value| {
        format!(
            "not json\n{}\n{}\n{}",
            json!({"type":"system","subtype":"ui_invalidate"}),
            init,
            json!({"type":"result","is_error":true,"result":"Not logged in"})
        )
    };
    assert!(claude_isolated(&stream(&init)));
    let mut without_commands = init.clone();
    without_commands
        .as_object_mut()
        .unwrap()
        .remove("slash_commands");
    assert!(claude_isolated(&stream(&without_commands)));
    let mut released = init.clone();
    released["skills"] = json!([]);
    released["permissionMode"] = json!("dontAsk");
    released["plugins"] = json!([{"name":"bundled","path":"builtin","source":"bundled@builtin"}]);
    assert!(claude_isolated(&stream(&released)));
    let twice = format!(
        "{}\n{}",
        stream(&init),
        json!({"type":"system","subtype":"init",
        "tools":["Bash"],"mcp_servers":[]})
    );
    assert!(!claude_isolated(&twice));
    for (field, value) in [
        ("skills", json!(["review"])),
        ("permissionMode", json!("bypassPermissions")),
        ("plugins", json!([{"name":"local","path":"/tmp/plugin"}])),
        ("plugins", json!("builtin")),
        ("slash_commands", json!("review")),
        ("tools", json!(["Read"])),
        (
            "mcp_servers",
            json!([{"name":"builtin","status":"connected"}]),
        ),
        ("slash_commands", json!(["review"])),
        ("tools", json!(null)),
        ("mcp_servers", json!("none")),
    ] {
        let mut changed = init.clone();
        changed[field] = value;
        assert!(!claude_isolated(&stream(&changed)), "{field}");
    }
    assert!(!claude_isolated(""));
    assert!(!claude_isolated(&json!({"type":"result"}).to_string()));
}

#[test]
fn isolation_stage_keeps_the_output_of_a_failed_offline_run() {
    let init = r#"{"type":"system","subtype":"init","tools":[],"mcp_servers":[]}"#;
    let mut isolation = Command::new("/bin/sh");
    isolation.args(["-c", &format!("echo '{init}'; exit 1")]);
    let deadline = Instant::now() + CHECK_TIMEOUT;
    assert_eq!(
        run(&mut isolation, "", Stage::Isolation, 256, deadline, &|| {
            false
        })
        .unwrap(),
        format!("{init}\n")
    );
    // Without the first event, the failure keeps its own diagnosis.
    let mut unknown = Command::new("/bin/sh");
    unknown.args([
        "-c",
        "echo \"error: unknown option '--new-flag'\" >&2; exit 1",
    ]);
    let error = run(&mut unknown, "", Stage::Isolation, 256, deadline, &|| false).unwrap_err();
    assert!(
        error.starts_with("[격리 확인]") && error.contains("옵션"),
        "{error}"
    );
    let mut translate = Command::new("/bin/sh");
    translate.args(["-c", "echo first; exit 1"]);
    assert!(
        run(
            &mut translate,
            "",
            Stage::Translate(Provider::Claude),
            64,
            deadline,
            &|| false
        )
        .is_err()
    );
}

#[test]
fn claude_may_renew_its_login_but_no_other_profile_file() {
    let session = mock(Provider::Claude);
    let command = session.command().unwrap();
    let args: Vec<_> = command.get_args().map(|a| a.to_str().unwrap()).collect();
    let home = session.home.to_str().unwrap();
    for param in [
        format!("KEYCHAIN={home}/Library/Keychains/login.keychain-db"),
        format!("KEYCHAIN_META={home}/Library/Keychains/metadata.keychain-db"),
        format!("KEYCHAINS={home}/Library/Keychains"),
        format!("REFRESH_LOCK={home}/.claude/.oauth_refresh.lock"),
        format!("STORAGE_LOCK={home}/.claude/.storage-write.lock"),
        format!("AUTH={home}/.claude.json"),
    ] {
        assert!(
            args.windows(2).any(|pair| pair == ["-D", param.as_str()]),
            "{param}"
        );
    }
    let policy = args.windows(2).find(|pair| pair[0] == "-p").unwrap()[1];
    assert!(policy.ends_with(CLAUDE_REFRESH));
    // Only the login keychain files; other keychains stay unreadable.
    assert!(!policy.contains(r#"(subpath (param "KEYCHAINS"))"#));
    assert!(policy.contains(r#"(deny file-write* (literal (param "AUTH")))"#));
    for provider in [Provider::Codex, Provider::Antigravity] {
        let other = mock(provider).command().unwrap();
        assert!(!other.get_args().any(|arg| {
            let arg = arg.to_string_lossy();
            arg.contains("REFRESH_LOCK") || arg.contains("KEYCHAINS")
        }));
    }
}

#[test]
fn claude_login_renewal_failures_say_what_to_do() {
    let output = json!({"type":"result","subtype":"success","is_error":true,
        "result":"Not logged in · Please run /login"});
    let message = claude_result(&output.to_string(), "sonnet").unwrap_err();
    assert!(
        message.contains("갱신") && message.contains("claude"),
        "{message}"
    );
    assert_eq!(
        diagnosis(Stage::Login(Provider::Claude), "Not logged in", "", FAILED),
        format!("[로그인 확인] {ACCOUNT}")
    );
    let old = diagnosis(
        Stage::Translate(Provider::Claude),
        "",
        "error: unknown option '--prompt-suggestions'",
        FAILED,
    );
    assert!(
        old.contains("최신 버전") && old.contains("CueThread"),
        "{old}"
    );
    for detail in [
        "Error: Unknown feature flag: shell_tool",
        "Error: unknown configuration field `web_search`",
        "flags provided but not defined: -no-server",
    ] {
        let message = diagnosis(Stage::Translate(Provider::Codex), "", detail, FAILED);
        assert!(message.contains("실행 옵션"), "{message}");
    }
    let keychain = diagnosis(
        Stage::Translate(Provider::Claude),
        "",
        "OAuth access token could not be refreshed: can't save to the macOS Keychain",
        FAILED,
    );
    assert!(keychain.contains("갱신"), "{keychain}");
}

#[test]
fn codex_skips_only_feature_flags_the_installed_release_does_not_know() {
    let mut listed: Vec<String> = (0..24).map(|i| format!("feature_{i}")).collect();
    listed.extend([
        "shell_tool".into(),
        "hooks".into(),
        "guardianv2.thread_context".into(),
    ]);
    let output = listed
        .iter()
        .map(|name| format!("{name:<40} stable             true"))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(codex_features(&output).unwrap(), listed);
    for broken in [
        "",
        "shell_tool stable true",
        &format!("{output}\nWARNING: something changed"),
        &output.replace("shell_tool", "Shell-Tool"),
    ] {
        assert!(codex_features(broken).is_none(), "{broken}");
    }
    let args = |session: &Session| {
        session
            .translation("chosen", "")
            .unwrap()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    };
    let mut session = mock(Provider::Codex);
    let all = args(&session);
    assert!(all.windows(2).any(|pair| pair == ["--disable", "plugins"]));
    assert!(
        all.windows(2)
            .any(|pair| pair == ["--enable", "skip_host_skill_discovery"])
    );
    session.features = Some(listed);
    let known = args(&session);
    for pair in [["--disable", "shell_tool"], ["--disable", "hooks"]] {
        assert!(known.windows(2).any(|window| window == pair));
    }
    assert!(
        !known
            .windows(2)
            .any(|pair| pair == ["--disable", "plugins"])
    );
    assert!(!known.iter().any(|arg| arg == "skip_host_skill_discovery"));
}

#[test]
fn antigravity_does_not_share_a_server_with_an_interactive_session() {
    let session = mock(Provider::Antigravity);
    let catalog = session.command().unwrap();
    let translate = session.translation("chosen", "medium").unwrap();
    for command in [catalog, translate] {
        assert!(command.get_args().any(|arg| arg == "--no-server"));
        assert!(!command.get_args().any(|arg| arg == "--server"));
    }
}

#[test]
fn translation_uses_the_selected_model_in_an_empty_directory() {
    for provider in Provider::ALL {
        let session = mock(provider);
        let mut model = "chosen";
        if provider == Provider::Antigravity {
            model = "chosen-medium";
        }
        let cmd = session.translation("chosen", "medium").unwrap();
        assert_eq!(cmd.get_program(), "/usr/bin/sandbox-exec");
        assert_eq!(cmd.get_current_dir(), Some(session.work().as_path()));
        assert_eq!(fs::read_dir(session.work()).unwrap().count(), 0);
        let args: Vec<_> = cmd.get_args().map(|arg| arg.to_str().unwrap()).collect();
        assert!(args.windows(2).any(|pair| pair == ["--model", model]));
        match provider {
            Provider::Codex => {
                assert!(args.contains(&"--ephemeral"));
                assert!(args.contains(&"model_reasoning_effort=\"medium\""));
                assert!(
                    args.windows(2)
                        .any(|pair| pair == ["--disable", "shell_tool"])
                );
            }
            Provider::Claude => {
                assert!(args.contains(&"--no-session-persistence"));
                assert!(args.windows(2).any(|pair| pair == ["--tools", ""]));
                assert!(args.windows(2).any(|pair| pair == ["--effort", "medium"]));
            }
            Provider::Antigravity => {
                assert!(args.contains(&"--disable-slash-commands"));
                assert!(!args.contains(&"--mode"));
                assert!(!args.contains(&"--dangerously-skip-permissions"));
                assert!(!args.contains(&"--effort"));
                for flag in ["--input-format", "--output-format"] {
                    assert!(args.windows(2).any(|pair| pair == [flag, "stream-json"]));
                }
                assert!(
                    cmd.get_envs().any(
                        |(key, value)| key == "HOME" && value == Some(session.home.as_os_str())
                    )
                );
                assert!(args.contains(&"AUTH=/private/tmp/cue-nonexistent-home/.gemini/antigravity-cli/installation_id"));
                let option = |key: &str| args.windows(2).find(|pair| pair[0] == key).unwrap()[1];
                assert_eq!(
                    Path::new(option("--log-file")),
                    session.temp.join("agy.log")
                );
                let data: serde_json::Value = serde_json::from_str(option("--settings")).unwrap();
                assert_eq!(data["agentMode"], "");
                assert_eq!(data["toolPermission"], "request-review");
                assert_eq!(data["useG1Credits"], false);
                for tool in [
                    "command",
                    "read_file",
                    "write_file",
                    "read_url",
                    "execute_url",
                    "download_url",
                    "mcp",
                ] {
                    assert!(
                        data["permissions"]["deny"]
                            .as_array()
                            .unwrap()
                            .contains(&json!(format!("{tool}(*)")))
                    );
                }
            }
        }
        assert!(cmd.get_envs().all(|(key, value)| value.is_none()
            || (!key.to_string_lossy().contains("TOKEN")
                && !key.to_string_lossy().contains("API_KEY"))));
    }
}

#[test]
fn translation_omits_the_effort_override_only_for_an_empty_selection() {
    for provider in Provider::ALL {
        let session = mock(provider);
        let cmd = session.translation("chosen", "").unwrap();
        assert!(
            !cmd.get_args().any(|arg| arg == "--effort"
                || arg.to_string_lossy().starts_with("model_reasoning_effort="))
        );
    }
    let session = mock(Provider::Codex);
    let cmd = session.translation("chosen", "none").unwrap();
    assert!(
        cmd.get_args()
            .any(|arg| arg == "model_reasoning_effort=\"none\"")
    );
}

#[test]
fn sandbox_blocks_sibling_files_and_cleans_up() {
    let allowed = mock(Provider::Codex);
    let isolated = mock(Provider::Codex);
    let fixture = allowed.temp.join("fixture");
    fs::write(&fixture, "synthetic").unwrap();
    let invoke = |session: &Session| {
        run(
            session.command().unwrap().arg(&fixture),
            "",
            Stage::Translate(Provider::Codex),
            64,
            Instant::now() + CHECK_TIMEOUT,
            &|| false,
        )
    };
    assert_eq!(invoke(&allowed).unwrap(), "synthetic");
    assert!(invoke(&isolated).unwrap_err().contains("거부"));
    drop(allowed);
    assert!(!fixture.exists());
}

#[test]
fn pipe_limits_and_literal_input() {
    let input = "$(false) ; \n \u{1f310}";
    assert_eq!(
        run(
            &mut Command::new("/bin/cat"),
            input,
            Stage::Translate(Provider::Codex),
            64,
            Instant::now() + CHECK_TIMEOUT,
            &|| false
        )
        .unwrap(),
        input
    );
    assert_eq!(
        run(
            &mut Command::new("/usr/bin/yes"),
            "",
            Stage::Translate(Provider::Codex),
            32,
            Instant::now() + CHECK_TIMEOUT,
            &|| false
        )
        .unwrap_err(),
        INVALID
    );
}

#[test]
fn cancellation_applies_to_all_catalog_sources() {
    for provider in Provider::ALL {
        assert_eq!(mock(provider).models(&|| true).unwrap_err(), CANCELLED);
    }
}

#[test]
fn stuck_process_is_cancelled_or_timed_out_even_with_full_stdin() {
    for cancel in [true, false] {
        let now = Instant::now();
        let error = run(
            Command::new("/bin/sleep").arg("10"),
            &"x".repeat(256 * 1024),
            Stage::Translate(Provider::Codex),
            64,
            now + Duration::from_millis(200),
            &|| cancel && now.elapsed() >= Duration::from_millis(20),
        )
        .unwrap_err();
        assert_eq!(error == CANCELLED, cancel);
        assert!(now.elapsed() < Duration::from_secs(3));
    }
}
#[test]
fn cancelled_discovery_stops_before_resolving_the_cli() {
    // This dummy provider cannot start a real process even on regression.
    let result = discover("mock", &|| true);
    assert_eq!(result.unwrap_err(), CANCELLED);
}

#[test]
fn live_preflight_requires_the_exact_current_executable_before_expiry() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().canonicalize().unwrap();
    let dirs = [base.join("first"), base.join("second")];
    for dir in &dirs {
        fs::create_dir(dir).unwrap();
    }
    let install = |path: &Path| {
        fs::write(path, "synthetic").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    };
    let link = dirs[1].join("codex");
    let original = base.join("original");
    let other = base.join("other");
    install(&original);
    install(&other);
    symlink(&original, &link).unwrap();
    let prior = resolve_live(&dirs, None, &|_, _| Ok(true)).unwrap();
    let ready = || Some((prior.clone(), Instant::now() + CHECK_TIMEOUT));
    let reject = |_: Provider, _: &Path| Ok(false);
    assert_eq!(
        resolve_live(&dirs, ready(), &|_, _| panic!("duplicate verification")).unwrap(),
        prior
    );
    assert!(resolve_live(&dirs, Some((prior.clone(), Instant::now())), &reject).is_err());
    assert!(resolve_live(&dirs, None, &reject).is_err());

    let first = dirs[0].join("codex");
    install(&first);
    assert_eq!(
        resolve_live(&dirs, ready(), &|_, path| Ok(path == first))
            .unwrap()
            .path,
        first
    );
    fs::remove_file(first).unwrap();
    fs::remove_file(&link).unwrap();
    symlink(&other, &link).unwrap();
    assert!(resolve_live(&dirs, ready(), &reject).is_err());
    fs::remove_file(&link).unwrap();
    symlink(&original, &link).unwrap();
    fs::rename(&other, &original).unwrap();
    assert!(resolve_live(&dirs, ready(), &reject).is_err());
    let updated = resolve_live(&dirs, ready(), &|_, _| Ok(true)).unwrap();
    assert_ne!(updated, prior);
    fs::write(&original, "modified in place").unwrap();
    assert!(
        resolve_live(
            &dirs,
            Some((updated, Instant::now() + CHECK_TIMEOUT)),
            &reject
        )
        .is_err()
    );
}

#[test]
fn live_preflight_discarded_on_expiry_or_worker_failure() {
    for expired in [true, false] {
        let (tx, result) = mpsc::channel();
        let expires = if expired {
            Instant::now()
        } else {
            Instant::now() + CHECK_TIMEOUT
        };
        let check = LiveCheck {
            result,
            expires,
            _lifetime: Arc::new(()),
        };
        if expired {
            tx.send(mock(Provider::Codex).binary.clone()).unwrap();
        }
        drop(tx);
        assert!(check.finish().is_none());
    }
}

#[test]
#[ignore = "times local codesign only, requires a signed standalone Codex installation"]
fn time_live_preflight_offline() {
    for delay in [None, Some(0), Some(250), Some(850), Some(10500)] {
        let check = delay.map(|ms| {
            let check = LiveCheck::begin().unwrap();
            thread::sleep(Duration::from_millis(ms));
            check
        });
        let start = Instant::now();
        let home = home_dir().unwrap();
        let prepared = check.and_then(LiveCheck::finish);
        let fresh = std::cell::Cell::new(false);
        resolve_live(&bin_dirs(&home), prepared, &|provider, path| {
            fresh.set(true);
            verify(provider, path, Instant::now() + CHECK_TIMEOUT, &|| false)
        })
        .unwrap();
        eprintln!(
            "selection_ms={delay:?} remaining_ms={} fresh={}",
            start.elapsed().as_millis(),
            fresh.get()
        );
        assert_eq!(fresh.get(), delay.is_none() || delay == Some(10500));
    }
}

#[test]
fn stopped_live_start_cannot_use_a_completed_preflight() {
    let root = tempfile::tempdir().unwrap();
    let (tx, result) = mpsc::channel();
    tx.send(mock(Provider::Codex).binary.clone()).unwrap();
    let check = LiveCheck {
        result,
        expires: Instant::now() + CHECK_TIMEOUT,
        _lifetime: Arc::new(()),
    };
    let entered = std::cell::Cell::new(false);
    let result = live_command(
        crate::recognition::Language::En,
        root.path(),
        Some(check),
        &|| entered.replace(true),
    );
    assert_eq!(result.unwrap_err(), CANCELLED);
    assert!(!root.path().join(".codex").exists());
}
