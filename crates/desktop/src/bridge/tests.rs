use super::*;

fn check(payload: &Value) -> Option<Value> {
    match parse(&payload.to_string()) {
        Some(Action::Request(value)) => Some(value),
        _ => None,
    }
}

fn valid(mut expected: Value) {
    let request = expected.clone();
    expected["path"] = "/ignored".into();
    expected["scope"] = "global".into();
    expected["text"] = "ignored".into();
    assert_eq!(check(&expected).as_ref(), Some(&request), "{expected}");
}

fn reject(payload: Value) {
    assert!(parse(&payload.to_string()).is_none(), "{payload}");
}

#[test]
fn allowlist_strips_paths_and_imposes_utf8_byte_limits() {
    for payload in [
        Value::Null,
        json!({"type":[]}),
        json!({"type":"quit"}),
        json!({"type":"start_audio"}),
        json!({"type":"save_session","title":"김".repeat(214)}),
        json!({"type":"trash_session","id":"a".repeat(65)}),
        json!({"type":"install_models","id":"../folder"}),
    ] {
        reject(payload);
    }
    for payload in [
        json!({"type":"start"}),
        json!({"type":"ready"}),
        json!({"type":"open_library"}),
        json!({"type":"save_session","title":"김".repeat(213)}),
        json!({"type":"trash_session","id":"a".repeat(64)}),
        json!({"type":"install_models","id":"speaker"}),
    ] {
        valid(payload);
    }
    assert_eq!(
        parse(r#"{"type":"choose_model_folder","parent":"/untrusted"}"#),
        Some(Action::ChooseFolder)
    );
    assert_eq!(
        parse(r#"{"type":"set_theme","theme":"light"}"#),
        Some(Action::SetTheme("light".into()))
    );
    reject(json!({"type":"set_theme","theme":"dark\n"}));
    reject(json!({"type":"set_theme","theme":"black"}));
    assert!(parse(&" ".repeat(65_537)).is_none());
    assert!(parse(r#"{"type":"open_session","id":"\uD800"}"#).is_none());
}

#[test]
fn bridge_preserves_offline_policy_and_target_specific_message_transport() {
    let template = include_str!("../../../../ui/index.html");
    for (windows, platform, port) in [
        (true, "windows", "window.chrome.webview"),
        (false, "linux", "window.webkit.messageHandlers.cue"),
    ] {
        let html = interface(template, "light", windows);
        assert!(html.contains(&format!(r#"data-theme="light" data-desktop="{platform}""#)));
        assert!(html.contains(&format!("{port}.postMessage(JSON.stringify(value))")));
        assert!(html.contains("<script>window.cueDesktop"));
        assert!(html.contains("connect-src 'none'"));
        assert!(!html.contains("unsafe-eval"));
        for preference in ["dark", "black"] {
            assert!(
                interface(template, preference, windows)
                    .contains(&format!(r#"data-theme="dark" data-desktop="{platform}""#))
            );
        }
        assert!(interface(template, "invalid", windows).contains(r#"data-theme="system""#));
    }
}

#[test]
fn webview2_accepts_its_exact_initial_document_once() {
    let html = "data:text/html;charset=utf-8;base64,7ZWc6riA";
    let mut initial = Some(html.to_owned());
    for uri in [
        "https://example.invalid/",
        "file:///home",
        "data:text/html;base64,QQ==",
        &format!("{html}AAAA"),
    ] {
        assert!(!allow_navigation(&mut initial, uri));
    }
    assert!(allow_navigation(&mut initial, "about:blank"));
    assert!(allow_navigation(&mut initial, html));
    assert!(!allow_navigation(&mut initial, html));
}

#[test]
fn snapshot_strings_are_data_even_with_embedded_script_syntax() {
    let value = json!({"text":"한글'); window.close(); // \n🙂", "__proto__": {"a":1}});
    let script = snapshot(&value.to_string());
    let quoted = script
        .strip_prefix("window.cueReceive(JSON.parse(")
        .unwrap()
        .strip_suffix("))")
        .unwrap();
    let json: String = serde_json::from_str(quoted).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&json).unwrap(), value);
}

#[test]
fn model_actions_validate_future_and_current_profile_ids() {
    for id in [
        Value::Null,
        json!([]),
        json!(""),
        json!("-file"),
        json!("../file"),
        json!("test/path"),
        json!("A"),
        json!("한글"),
        json!("a\n"),
        json!("x".repeat(65)),
    ] {
        reject(json!({"type":"install_models","id":id}));
        reject(json!({"type":"trial_models","id":id}));
    }
    let catalog: Value =
        serde_json::from_str(include_str!("../../../../support/catalog.json")).unwrap();
    for id in catalog["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].clone())
        .chain([json!("future_v2-3"), json!("x".repeat(64))])
    {
        for action in [
            "install_models",
            "trial_models",
            "download_models",
            "pause_install",
            "resume_install",
            "resume_test",
            "cancel_install",
            "verify_models",
            "benchmark_models",
            "activate_profile",
            "remove_profile",
            "remove_current_profile",
        ] {
            let mut payload = json!({"type":action,"id":id});
            if action.starts_with("remove") {
                payload["token"] = "a".repeat(64).into();
            } else {
                let mut extra = payload.clone();
                extra["token"] = "a".repeat(64).into();
                assert_eq!(check(&extra), Some(payload.clone()));
            }
            valid(payload);
        }
    }
}

#[test]
fn speaker_settings_require_booleans_and_only_install_can_bundle() {
    for enabled in [true, false] {
        valid(json!({"type":"set_speaker_labels","enabled":enabled}));
        valid(json!({"type":"install_models","id":"light","include_speaker":enabled}));
    }
    reject(json!({"type":"set_speaker_labels"}));
    for invalid in [Value::Null, json!(1), json!("true"), json!([])] {
        reject(json!({"type":"set_speaker_labels","enabled":invalid}));
        reject(json!({"type":"install_models","id":"light","include_speaker":invalid}));
    }
    for action in [
        "resume_install",
        "download_models",
        "trial_models",
        "activate_profile",
    ] {
        assert_eq!(
            check(&json!({"type":action,"id":"light","include_speaker":true})),
            Some(json!({"type":action,"id":"light"}))
        );
    }
}

#[test]
fn component_removals_require_bounded_strictly_ordered_model_keys() {
    let token = "a".repeat(64);
    let keys: Vec<_> = (0..65).map(|n| format!("model_{n:02}")).collect();
    for action in ["preview_model_removal", "remove_model_components"] {
        let mut request = json!({"type":action});
        if action == "remove_model_components" {
            request["token"] = token.clone().into();
        }
        reject(request.clone());
        for invalid in [
            Value::Null,
            json!("speaker"),
            json!([]),
            json!(keys),
            json!(["a", 1]),
            json!(["a", "a"]),
            json!(["b", "a"]),
            json!([""]),
            json!(["1key"]),
            json!(["A"]),
            json!(["한글"]),
            json!(["../file"]),
            json!(["a", "b/file"]),
            json!(["a\n"]),
            json!(["x".repeat(65)]),
        ] {
            request["keys"] = invalid;
            reject(request.clone());
        }
        for valid_keys in [
            json!(["speaker"]),
            json!(["a", "a-", "a0", "a_", "future_v2-3", "x".repeat(64)]),
            json!(&keys[..64]),
        ] {
            request["keys"] = valid_keys;
            valid(request.clone());
            let mut extra = request.clone();
            extra["id"] = "speaker".into();
            extra["token"] = token.clone().into();
            assert_eq!(check(&extra), Some(request.clone()));
        }
    }
}

#[test]
fn only_local_activation_and_switches_carry_a_validated_warning_token() {
    let token = "0123456789abcdef".repeat(4);
    valid(json!({"type":"activate_profile","id":"light","warning_token":token}));
    valid(
        json!({"type":"select_translation","id":"local:hy18q4","confirmed":true,"warning_token":token}),
    );
    for invalid in [
        Value::Null,
        json!(1),
        json!(false),
        json!(""),
        json!(token.to_uppercase()),
        json!([token]),
    ] {
        reject(json!({"type":"activate_profile","id":"light","warning_token":invalid}));
        reject(
            json!({"type":"select_translation","id":"local:hy18q4","confirmed":true,"warning_token":invalid}),
        );
    }
    for action in ["install_models", "benchmark_models", "trial_models"] {
        let input = json!({"type":action,"id":"light","warning_token":token});
        assert_eq!(check(&input), Some(json!({"type":action,"id":"light"})));
    }
}

#[test]
fn removals_require_an_exact_lowercase_preview_token() {
    let token = "0123456789abcdef".repeat(4);
    for action in [
        "remove_profile",
        "remove_current_profile",
        "remove_model_components",
        "clear_models",
        "clear_partials",
        "dismiss_pending",
    ] {
        let mut payload = if action == "remove_model_components" {
            json!({"type":action,"keys":["speaker"]})
        } else {
            json!({"type":action,"id":"speaker"})
        };
        reject(payload.clone());
        for invalid in [
            Value::Null,
            json!(1),
            json!(true),
            json!([token]),
            json!(""),
            json!(&token[..63]),
            json!(format!("{token}0")),
            json!(format!("{token}\n")),
            json!(token.to_uppercase()),
            json!("x".repeat(64)),
        ] {
            payload["token"] = invalid;
            reject(payload.clone());
        }
        payload["token"] = token.clone().into();
        if matches!(
            action,
            "clear_models" | "clear_partials" | "dismiss_pending"
        ) {
            assert_eq!(check(&payload), Some(json!({"type":action,"token":token})));
            payload.as_object_mut().unwrap().remove("id");
        } else if action != "remove_model_components" {
            reject(json!({"type":action,"token":token}));
            reject(json!({"type":action,"token":token,"id":"../file"}));
        }
        valid(payload);
    }
}

#[test]
fn window_cannot_forge_a_native_press_or_change_global_scope() {
    reject(json!({"type":"ptt_shortcut","scope":"global","key":"F8"}));
    reject(json!({"type":"set_microphone_mode","mode":"on"}));
    reject(json!({"type":"set_ptt","fast":1,"key":"F8"}));
    for key in [
        Value::Null,
        json!([]),
        json!("F01"),
        json!("F0"),
        json!("F12"),
        json!("Shift+F12"),
        json!("F21"),
        json!("F8\n"),
        json!("Ctrl+A"),
        json!("ControlRight"),
    ] {
        reject(json!({"type":"set_ptt","fast":true,"key":key}));
    }
    for mode in ["off", "always", "hold"] {
        valid(json!({"type":"set_microphone_mode","mode":mode}));
    }
    let edge = json!({"type":"ptt_held","session":4,"origin":"window","held":true});
    for (field, bad) in [
        ("origin", json!("native")),
        ("origin", json!([])),
        ("held", json!(1)),
    ] {
        let mut payload = edge.clone();
        payload[field] = bad;
        reject(payload);
    }
    for session in [
        json!(true),
        json!(0),
        json!(-1),
        json!(1.5),
        json!(1u64 << 53),
        json!("4"),
    ] {
        let mut payload = edge.clone();
        payload["session"] = session;
        reject(payload);
    }
    valid(edge);
    valid(json!({"type":"ptt_held","session":4,"origin":"button","held":false}));
    valid(json!({"type":"set_ptt","key":"Shift+F20","fast":true}));
    valid(json!({"type":"edit_ptt","editing":false}));
    assert_eq!(
        parse(r#"{"type":"ptt_permission","session":9,"key":"F2"}"#),
        Some(Action::RetryShortcut)
    );
}

#[test]
fn provider_management_accepts_only_exact_provider_ids_and_booleans() {
    for provider in [
        json!("gemini"),
        json!("cursor"),
        json!("agy"),
        json!("Antigravity"),
        json!("antigravity\n"),
        json!(""),
        Value::Null,
        json!(1),
    ] {
        reject(json!({"type":"connect_translation","provider":provider,"enabled":true}));
    }
    for enabled in [
        json!(0),
        json!(1),
        json!("true"),
        json!("false"),
        Value::Null,
        json!([true]),
    ] {
        reject(json!({"type":"connect_translation","provider":"codex","enabled":enabled}));
    }
    reject(json!({"type":"connect_translation","enabled":true}));
    reject(json!({"type":"connect_translation","provider":"codex"}));
    valid(json!({"type":"refresh_translation_providers"}));
    for provider in ["codex", "claude", "antigravity"] {
        for enabled in [true, false] {
            valid(json!({"type":"connect_translation","provider":provider,"enabled":enabled}));
        }
    }
}

#[test]
fn translation_actions_are_typed_and_bounded() {
    let model = "antigravity:gemini-4-neon";
    let selection = json!({"type":"select_translation","id":"claude:A/b-c_2.1+e","confirmed":true});
    let automatic = json!({"type":"select_translation","id":model,"confirmed":true,
        "automatic":true,"effort":"xhigh","consent_version":0});
    let review = json!({"type":"review_translation","id":model,"confirmed":true,
        "caption":u64::MAX.to_string(),"version":"32"});
    let pin = json!({"type":"pin_translation","id":"a".repeat(160)});
    for (payload, field, invalid) in [
        (&selection, "confirmed", json!(["true", 1, null])),
        (
            &automatic,
            "effort",
            json!([
                "medium\n",
                1,
                "A",
                "-foo",
                "a--b",
                "a_-b",
                "a_",
                "a".repeat(33)
            ]),
        ),
        (&automatic, "automatic", json!(["true", 1, null])),
        (
            &automatic,
            "consent_version",
            json!([true, -1, 1u64 << 53, 3.5, "0"]),
        ),
        (&review, "confirmed", json!([0])),
        (&review, "version", json!(["12a", 2])),
        (
            &review,
            "caption",
            json!([
                null,
                1,
                "",
                "-1",
                "１",
                "9\n",
                "18446744073709551616",
                "0".repeat(21)
            ]),
        ),
    ] {
        for value in invalid.as_array().unwrap() {
            let mut data = payload.clone();
            data[field] = value.clone();
            reject(data);
        }
    }
    for payload in [selection, automatic, review, pin] {
        for invalid in json!([null, [], "", "a".repeat(161), "bad id", "a\n", "a?", "ß"])
            .as_array()
            .unwrap()
        {
            let mut data = payload.clone();
            data["id"] = invalid.clone();
            reject(data);
        }
        valid(payload);
    }
}

#[test]
fn vocabulary_is_translation_only_and_limits_pairs() {
    let save = |terms: Value| json!({"type":"save_vocabulary","vocabulary":{"enabled":true,"terms":terms}});
    for terms in [
        json!([["CueThread"]]),
        json!([["a", 1]]),
        json!(vec![["a", "b"]; 9]),
        json!([["a", "나".repeat(61)]]),
    ] {
        reject(save(terms));
    }
    let terms = json!([["CueThread", "큐스레드"]]);
    assert_eq!(
        check(&save(terms.clone())),
        Some(json!({"type":"save_vocabulary","vocabulary":{"enabled":false,"terms":terms}}))
    );
}

#[test]
fn portable_locale_is_independent_of_caption_support() {
    let mut payload = json!({"type":"set_language","target":"ko","recognition":"en","locale":"en","show_original":true});
    valid(payload.clone());
    payload["target"] = "en".into();
    reject(payload);
}
