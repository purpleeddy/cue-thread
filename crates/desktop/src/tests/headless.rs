//! A test harness for running the platform-independent contracts on macOS.
use crate::{Window, audio::Capture, shortcuts::Binding};
use std::rc::Rc;

pub(crate) fn record(_: &Capture) -> Result<(), ()> {
    Err(())
}
pub(crate) fn shortcut(_: &Binding) -> Result<(), &'static str> {
    Err(crate::shortcuts::UNAVAILABLE)
}
pub(crate) fn settings(_: bool) -> bool {
    false
}
pub(crate) fn run(host: Rc<Window>, _: &str) -> Result<(), &'static str> {
    host.post(r#"{"type":"ready"}"#);
    assert!(!host.pump(|_| panic!(), || panic!()));
    Ok(())
}

#[test]
fn launch_check_disposes_after_the_ready_callback() {
    let (_desktop, window) = crate::channel(true, |_| panic!(), |_, _, _, _| panic!());
    window.run("<script></script>").unwrap();
}
