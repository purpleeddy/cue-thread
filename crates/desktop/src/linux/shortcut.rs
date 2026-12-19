use crate::shortcuts::{Binding, UNAVAILABLE};
use gtk::{
    gio::{self, BusType, DBusConnection, DBusConnectionFlags, SignalSubscriptionId},
    glib::MainContext,
};
use std::{cell::RefCell, collections::HashSet, env, rc::Rc, time::SystemTime};

mod portal;
mod x11;

pub(crate) fn shortcut(binding: &Binding) -> Result<(), &'static str> {
    let context = MainContext::new();
    context
        .with_thread_default(|| {
            let mut watches = Watches {
                context: &context,
                subscriptions: Vec::new(),
                blocked: Default::default(),
            };
            if let Some(system) = connection(BusType::System) {
                watches.monitor(
                    &system,
                    "org.freedesktop.login1",
                    "org.freedesktop.login1.Manager",
                    "PrepareForSleep",
                );
            }
            let session = connection(BusType::Session);
            if let Some(bus) = &session {
                for service in ["org.freedesktop.ScreenSaver", "org.gnome.ScreenSaver"] {
                    watches.monitor(bus, service, service, "ActiveChanged");
                }
            }
            if !binding.active() {
                return Ok(());
            }
            if env::var("XDG_SESSION_TYPE").as_deref() == Ok("wayland")
                || env::var_os("WAYLAND_DISPLAY").is_some_and(|s| !s.is_empty())
            {
                portal::run(binding, session.ok_or(UNAVAILABLE)?, &mut watches)
            } else {
                x11::run(binding, &watches)
            }
        })
        .map_err(|_| UNAVAILABLE)?
}

fn connection(kind: BusType) -> Option<DBusConnection> {
    let address = gio::dbus_address_get_for_bus_sync(kind, gio::Cancellable::NONE).ok()?;
    if !address.starts_with("unix:") || address.contains(';') {
        return None;
    }
    // A private connection gives this registration its own session identity
    // and never lets a D-Bus disconnection terminate the application.
    DBusConnection::for_address_sync(
        &address,
        DBusConnectionFlags::AUTHENTICATION_CLIENT | DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
        None,
        gio::Cancellable::NONE,
    )
    .ok()
}

struct Watches<'a> {
    context: &'a MainContext,
    subscriptions: Vec<(DBusConnection, SignalSubscriptionId)>,
    blocked: Rc<RefCell<HashSet<String>>>,
}

impl Watches<'_> {
    fn monitor(&mut self, bus: &DBusConnection, service: &str, interface: &str, member: &str) {
        let blocked = self.blocked.clone();
        let id = bus.signal_subscribe(
            Some(service),
            Some(interface),
            Some(member),
            None,
            None,
            gio::DBusSignalFlags::NONE,
            move |_, _, _, iface, _, parameters| {
                if let Some((active,)) = parameters.get::<(bool,)>() {
                    if active {
                        blocked.borrow_mut().insert(iface.to_owned());
                    } else {
                        blocked.borrow_mut().remove(iface);
                    }
                }
            },
        );
        self.subscriptions.push((bus.clone(), id));
    }

    fn tick(&self, binding: &Binding, last: &mut SystemTime) -> Option<bool> {
        let mut blocked = binding.tick(last)?;
        while self.context.pending() {
            self.context.iteration(false);
            blocked |= !self.blocked.borrow().is_empty();
        }
        blocked |= !self.blocked.borrow().is_empty();
        if blocked {
            binding.edge(false)
        }
        Some(blocked)
    }
}

impl Drop for Watches<'_> {
    fn drop(&mut self) {
        for (connection, subscription) in self.subscriptions.drain(..) {
            connection.signal_unsubscribe(subscription);
        }
    }
}
