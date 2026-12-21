//! org.freedesktop.portal.GlobalShortcuts. Subscribe before each request can
//! complete, then match responses to the returned object paths.
use super::Watches;
use crate::shortcuts::{Binding, CONFLICT, UNAVAILABLE};
use gtk::{
    gio::{self, DBusCallFlags, DBusConnection},
    glib::{
        self, Variant,
        variant::{FromVariant, ObjectPath, StaticVariantType, ToVariant},
    },
};
use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    rc::Rc,
    time::SystemTime,
};

const SERVICE: &str = "org.freedesktop.portal.Desktop";
const ROOT: &str = "/org/freedesktop/portal/desktop";
const GLOBAL: &str = "org.freedesktop.portal.GlobalShortcuts";
const SESSION: &str = "org.freedesktop.portal.Session";
const REQUEST: &str = "org.freedesktop.portal.Request";
const DBUS: &str = "org.freedesktop.DBus";
const LOST: &str = "전역 단축키 연결이 끊겼습니다. ‘다시 확인’을 눌러 등록하세요.";
const DENIED: &str =
    "전역 단축키를 등록하지 못했습니다. ‘다시 확인’을 누르고 시스템의 단축키 요청을 허용하세요.";
type Dict = HashMap<String, Variant>;
type Entries = Vec<(String, Dict)>;

struct Signal {
    path: String,
    interface: String,
    name: String,
    params: Variant,
}

#[derive(Default)]
struct Registration {
    pending: Option<ObjectPath>,
    session: Option<ObjectPath>,
}

#[derive(Debug, PartialEq)]
enum Update {
    Ignore,
    Bind,
    Report(String),
    Edge(bool),
}

fn decode<T: FromVariant + StaticVariantType>(value: &Variant) -> Option<T> {
    if value.is::<T>() {
        value.get::<T>()
    } else {
        None
    }
}

fn label(entries: Entries) -> Result<Update, &'static str> {
    entries
        .into_iter()
        .find(|(name, _)| name == "ptt")
        .and_then(|(_, fields)| fields.get("trigger_description")?.str().map(str::to_owned))
        .filter(|label| !label.trim().is_empty())
        .map(Update::Report)
        .ok_or(CONFLICT)
}

impl Registration {
    fn receive(&mut self, event: Signal) -> Result<Update, &'static str> {
        let Signal {
            interface,
            name,
            path,
            params,
        } = event;
        match (interface.as_str(), name.as_str()) {
            (DBUS, "NameOwnerChanged")
                if decode::<(String, String, String)>(&params)
                    .is_some_and(|(service, old, _)| service == SERVICE && !old.is_empty()) =>
            {
                Err(LOST)
            }
            (SESSION, "Closed") if self.session.as_deref() == Some(path.as_str()) => Err(LOST),
            (REQUEST, "Response") if self.pending.as_deref() == Some(path.as_str()) => {
                self.pending = None;
                let (code, result) = decode::<(u32, Dict)>(&params).ok_or(DENIED)?;
                if code != 0 {
                    return Err(DENIED);
                }
                if self.session.is_none() {
                    let path = result
                        .get("session_handle")
                        .and_then(Variant::str)
                        .ok_or(DENIED)?;
                    self.session = Some(ObjectPath::try_from(path).map_err(|_| DENIED)?);
                    Ok(Update::Bind)
                } else {
                    label(result.get("shortcuts").and_then(decode).ok_or(CONFLICT)?)
                }
            }
            (GLOBAL, _) if path == ROOT && self.pending.is_none() && self.session.is_some() => {
                match name.as_str() {
                    "Activated" | "Deactivated" => {
                        if let Some((session, id, _, _)) =
                            decode::<(ObjectPath, String, u64, Dict)>(&params)
                            && Some(&session) == self.session.as_ref()
                            && id == "ptt"
                        {
                            return Ok(Update::Edge(name == "Activated"));
                        }
                    }
                    "ShortcutsChanged" => {
                        if let Some((session, entries)) = decode::<(ObjectPath, Entries)>(&params)
                            && Some(&session) == self.session.as_ref()
                        {
                            return label(entries);
                        }
                    }
                    _ => {}
                }
                Ok(Update::Ignore)
            }
            _ => Ok(Update::Ignore),
        }
    }
}

fn token() -> Variant {
    format!("cue_{}", glib::uuid_string_random().replace('-', "")).to_variant()
}

fn request(bus: &DBusConnection, method: &str, args: Variant) -> Result<ObjectPath, &'static str> {
    let reply = bus
        .call_sync(
            Some(SERVICE),
            ROOT,
            GLOBAL,
            method,
            Some(&args),
            None,
            DBusCallFlags::NONE,
            3000,
            gio::Cancellable::NONE,
        )
        .map_err(|_| UNAVAILABLE)?;
    decode::<(ObjectPath,)>(&reply)
        .map(|(path,)| path)
        .ok_or(UNAVAILABLE)
}

fn bind_params(session: &ObjectPath, key: &str) -> Variant {
    let shortcut = HashMap::from([
        (
            "description",
            "CueThread · 누르는 동안만 마이크 사용".to_variant(),
        ),
        ("preferred_trigger", key.to_ascii_uppercase().to_variant()),
    ]);
    let options = HashMap::from([("handle_token", token())]);
    (session, vec![("ptt", shortcut)], "", options).to_variant()
}

pub(super) fn run(
    binding: &Binding,
    bus: DBusConnection,
    watches: &mut Watches,
) -> Result<(), &'static str> {
    let queue = Rc::new(RefCell::new(VecDeque::new()));
    for iface in [REQUEST, SESSION, GLOBAL, DBUS] {
        let events = queue.clone();
        let owner = iface == DBUS;
        let id = bus.signal_subscribe(
            Some(if owner { DBUS } else { SERVICE }),
            Some(iface),
            owner.then_some("NameOwnerChanged"),
            None,
            owner.then_some(SERVICE),
            gio::DBusSignalFlags::NONE,
            move |_, _, path, interface, name, params| {
                events.borrow_mut().push_back(Signal {
                    path: path.into(),
                    interface: interface.into(),
                    name: name.into(),
                    params: params.clone(),
                });
            },
        );
        watches.subscriptions.push((bus.clone(), id));
    }

    let options = HashMap::from([("handle_token", token()), ("session_handle_token", token())]);
    let mut registration = Registration {
        pending: Some(request(&bus, "CreateSession", (options,).to_variant())?),
        session: None,
    };
    let result = (|| {
        let mut last = SystemTime::now();
        while let Some(blocked) = watches.tick(binding, &mut last) {
            if bus.is_closed() {
                return Err(LOST);
            }
            while let Some(event) = queue.borrow_mut().pop_front() {
                match registration.receive(event)? {
                    Update::Ignore => {}
                    Update::Edge(held) => binding.edge(held && !blocked),
                    Update::Report(label) => binding.report(&label, ""),
                    Update::Bind => {
                        let session = registration.session.as_ref().ok_or(DENIED)?;
                        let args = bind_params(session, &binding.key().to_string());
                        registration.pending = Some(request(&bus, "BindShortcuts", args)?);
                    }
                }
            }
        }
        Ok(())
    })();
    // Release a held mic before waiting on portal cleanup, even on failure.
    binding.edge(false);
    for (path, iface) in [
        (registration.pending, REQUEST),
        (registration.session, SESSION),
    ] {
        if let Some(path) = path
            && !bus.is_closed()
        {
            let _ = bus.call_sync(
                Some(SERVICE),
                &path,
                iface,
                "Close",
                None,
                None,
                DBusCallFlags::NO_AUTO_START,
                500,
                gio::Cancellable::NONE,
            );
        }
    }
    result
}

#[cfg(test)]
mod tests;
