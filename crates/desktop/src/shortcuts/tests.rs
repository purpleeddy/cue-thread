use super::*;
use std::sync::mpsc;

fn fixture() -> (Shortcuts, mpsc::Receiver<Value>) {
    let (tx, rx) = mpsc::channel();
    (
        Shortcuts::new(Arc::new(move |event| {
            tx.send(event).unwrap();
        })),
        rx,
    )
}

#[test]
fn meter_updates_keep_the_active_shortcut_and_hold() {
    let (mut controller, rx) = fixture();
    let worker = controller.worker.clone();
    let _guard = worker.lock().unwrap();
    let session = json!({"ptt":{"mode":"hold","session":7,"key":"F8"}});
    controller.snapshot(&session);
    let binding = controller.binding.as_ref().unwrap().clone();
    binding.report("", "");
    binding.edge(true);
    for input in ["system", "microphone"] {
        controller.snapshot(&json!({"meter":input,"peak":500}));
    }
    controller.snapshot(&session);
    assert!(Arc::ptr_eq(&binding, controller.binding.as_ref().unwrap()));
    assert!(binding.state.lock().unwrap().held);
    controller.snapshot(&json!({"ptt":null}));
    assert!(!binding.active());
    let edges: Vec<_> = rx.try_iter().filter_map(|e| e["held"].as_bool()).collect();
    assert_eq!(edges, [true, false]);
}

#[test]
fn portable_function_key_range_is_exact() {
    for prefix in ["", "Shift+"] {
        for number in 0..25 {
            let key = format!("{prefix}F{number}");
            assert_eq!(
                Key::parse(&key).is_some(),
                (1..=20).contains(&number) && number != 12
            );
        }
    }
    for key in [
        "F+1",
        "Shift+F01",
        "F00",
        "Shift+Shift+F1",
        "f8",
        "AltRight",
        "F8\n",
    ] {
        assert!(Key::parse(key).is_none());
    }
}

#[test]
fn stale_assignments_are_cleared_while_a_new_session_or_retry_is_pending() {
    let (mut controller, rx) = fixture();
    // Hold the worker mutex until all bindings are cancelled. None of these
    // tests requests real desktop permissions or grabs a keyboard shortcut.
    let worker = controller.worker.clone();
    let _guard = worker.lock().unwrap();
    let target = json!({"mode":"hold","session":2,"key":"F8","scope":"global","label":"Ctrl+F6"});
    let pending = json!({"type":"ptt_shortcut","key":"F8","scope":"window","label":"","reason":""});
    controller.configure(&target);
    controller.configure(&target);
    let old = controller.binding.clone().unwrap();
    old.edge(true);
    assert_eq!(rx.try_recv().unwrap(), pending);
    assert!(rx.try_recv().is_err());
    old.report("", UNAVAILABLE);
    assert_eq!(rx.try_recv().unwrap()["scope"], "window");
    controller.retry();
    assert!(!old.active());
    assert_eq!(rx.try_recv().unwrap(), pending);
    controller
        .binding
        .as_ref()
        .unwrap()
        .report("  Alt+F5 \n", "");
    let current = rx.try_recv().unwrap();
    assert_eq!(current["label"], "Alt+F5");
    assert_eq!(current["scope"], "global");
    controller.configure(&Value::Null);
}

#[test]
fn rebind_release_and_cancel_reject_stale_native_callbacks() {
    let (mut controller, rx) = fixture();
    let worker = controller.worker.clone();
    let _guard = worker.lock().unwrap();
    for config in [
        Value::Null,
        json!({}),
        json!({"mode":"always","session":7}),
        json!({"mode":"off","session":7}),
        json!({"mode":"hold","session":0}),
        json!({"mode":"hold","session":true}),
        json!({"mode":"hold","session":1,"key":"Enter"}),
    ] {
        controller.configure(&config);
        assert!(controller.binding.is_none());
    }
    controller.retry();
    controller.configure(&json!({"mode":"hold","session":1}));
    let old = controller.binding.clone().unwrap();
    assert_eq!(old.key().to_string(), "F8");
    controller.configure(&json!({"mode":"hold","session":1,"fast":true}));
    assert!(Arc::ptr_eq(&old, controller.binding.as_ref().unwrap()));
    old.edge(true);
    old.report("", "");
    old.report("", "");
    old.edge(true);
    old.edge(true);
    controller.configure(&json!({"mode":"hold","session":1,"key":"F10"}));
    old.report("", "late");
    old.edge(true);
    let events = rx.try_iter().collect::<Vec<_>>();
    assert_eq!(events.len(), 3);
    assert_eq!(events[0]["scope"], "global");
    assert_eq!(
        events[1],
        json!({"type":"ptt_held","origin":"native","session":1,"held":true})
    );
    assert_eq!(events[2]["held"], false);
    let second = controller.binding.clone().unwrap();
    second.report("Maj+F10", CONFLICT);
    second.edge(true);
    let failed = rx.try_recv().unwrap();
    assert_eq!(failed["label"], "Maj+F10");
    assert_eq!(failed["scope"], "window");
    assert!(rx.try_recv().is_err());
    controller.retry();
    assert!(!second.active());
    let third = controller.binding.clone().unwrap();
    third.report("", "");
    third.edge(true);
    controller.release();
    third.edge(true);
    controller.configure(&json!({"mode":"hold","session":2,"key":"F10"}));
    let edges: Vec<_> = rx.try_iter().filter_map(|e| e["held"].as_bool()).collect();
    assert_eq!(edges, [true, false, true, false]);
    controller.configure(&Value::Null);
    assert!(controller.binding.is_none());
}

#[test]
fn suspend_time_jump_and_registration_loss_release_an_active_hold() {
    let (controller, rx) = fixture();
    let binding = Binding {
        ui: controller.ui.clone(),
        target: Target::parse(&json!({"mode":"hold","session":2,"key":"Shift+F8"})).unwrap(),
        state: Default::default(),
    };
    binding.report("SHIFT+F8", "");
    assert_eq!(rx.try_recv().unwrap()["label"], "Shift+F8");
    for mut last in [
        SystemTime::now() - Duration::from_secs(60),
        SystemTime::now() + Duration::from_secs(60),
    ] {
        binding.edge(true);
        assert_eq!(binding.tick(&mut last), Some(true));
        assert_eq!(rx.try_recv().unwrap()["held"], true);
        assert_eq!(rx.try_recv().unwrap()["held"], false);
    }
    binding.edge(true);
    binding.report("", UNAVAILABLE);
    assert_eq!(rx.try_recv().unwrap()["held"], true);
    assert_eq!(rx.try_recv().unwrap()["held"], false);
    assert_eq!(rx.try_recv().unwrap()["scope"], "window");
    binding.report(&"키".repeat(80), "");
    assert!(rx.try_recv().unwrap()["label"].as_str().unwrap().len() <= 128);
}

#[test]
fn registered_press_is_required_after_modifier_loss_or_suspend() {
    let mut physical = Physical::default();
    assert!(!physical.polling());
    let events: Vec<_> = [
        (false, true, true), // matching state alone never arms
        (true, true, true),
        (true, true, true),   // initial grab and auto-repeat
        (false, true, false), // modifier, desktop, or lock loss
        (false, true, true),
        (true, true, true), // still down
        (false, false, true),
        (true, true, true),
        (false, false, false),
    ]
    .into_iter()
    .filter_map(|(pressed, down, allowed)| physical.update(pressed, down, allowed))
    .collect();
    assert_eq!(events, [true, false, true, false]);
    assert!(!physical.polling());
}
