use super::*;

fn path(value: &str) -> ObjectPath {
    ObjectPath::try_from(value).unwrap()
}

fn entries(value: &str) -> Entries {
    vec![(
        "ptt".into(),
        Dict::from([("trigger_description".into(), value.to_variant())]),
    )]
}

fn signal(interface: &str, path: &str, name: &str, params: Variant) -> Signal {
    Signal {
        interface: interface.into(),
        path: path.into(),
        name: name.into(),
        params,
    }
}

fn response(handle: &str, code: u32, fields: Dict) -> Signal {
    signal(REQUEST, handle, "Response", (code, fields).to_variant())
}

fn registered() -> Registration {
    let mut registration = Registration {
        pending: Some(path("/create")),
        session: None,
    };
    assert_eq!(
        registration.receive(response("/other", 1, Dict::new())),
        Ok(Update::Ignore)
    );
    let fields = Dict::from([("session_handle".into(), "/session".to_variant())]);
    assert_eq!(
        registration.receive(response("/create", 0, fields)),
        Ok(Update::Bind)
    );
    let params = bind_params(registration.session.as_ref().unwrap(), "Shift+F8");
    assert_eq!(params.type_().as_str(), "(oa(sa{sv})sa{sv})");
    let shortcuts = params.child_value(1).get::<Entries>().unwrap();
    assert_eq!(shortcuts[0].1["preferred_trigger"].str(), Some("SHIFT+F8"));
    registration.pending = Some(path("/bind"));
    registration
}

#[test]
fn portal_filters_foreign_sessions_and_honors_reassignment_and_revocation() {
    let mut registration = registered();
    let activation = |session: &str, id: &str, action: &str| {
        signal(
            GLOBAL,
            ROOT,
            action,
            (path(session), id, 1u64, Dict::new()).to_variant(),
        )
    };
    assert_eq!(
        registration.receive(activation("/session", "ptt", "Activated")),
        Ok(Update::Ignore)
    );
    let fields = Dict::from([("shortcuts".into(), entries("Ctrl+F6").to_variant())]);
    assert_eq!(
        registration.receive(response("/bind", 0, fields)),
        Ok(Update::Report("Ctrl+F6".into()))
    );
    assert_eq!(
        registration.receive(activation("/foreign", "ptt", "Activated")),
        Ok(Update::Ignore)
    );
    assert_eq!(
        registration.receive(activation("/session", "other", "Activated")),
        Ok(Update::Ignore)
    );
    for (name, held) in [("Activated", true), ("Deactivated", false)] {
        assert_eq!(
            registration.receive(activation("/session", "ptt", name)),
            Ok(Update::Edge(held))
        );
    }
    let changed = signal(
        GLOBAL,
        ROOT,
        "ShortcutsChanged",
        (path("/session"), entries("Alt+F2")).to_variant(),
    );
    assert_eq!(
        registration.receive(changed),
        Ok(Update::Report("Alt+F2".into()))
    );
    assert_eq!(
        registration.receive(signal(SESSION, "/foreign", "Closed", ().to_variant())),
        Ok(Update::Ignore)
    );
    assert_eq!(
        registration.receive(signal(SESSION, "/session", "Closed", ().to_variant())),
        Err(LOST)
    );
    assert_eq!(
        registration.receive(signal(
            DBUS,
            ROOT,
            "NameOwnerChanged",
            (SERVICE, ":1.5", "").to_variant()
        )),
        Err(LOST)
    );
}

#[test]
fn denied_missing_and_empty_triggers_fall_back_to_window_scope() {
    let mut registration = registered();
    assert_eq!(
        registration.receive(response("/bind", 1, Dict::new())),
        Err(DENIED)
    );
    for value in [
        Entries::new().to_variant(),
        entries("  ").to_variant(),
        false.to_variant(),
    ] {
        let fields = Dict::from([("shortcuts".into(), value)]);
        assert_eq!(
            registered().receive(response("/bind", 0, fields)),
            Err(CONFLICT)
        );
    }
}
