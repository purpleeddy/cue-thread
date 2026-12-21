use crate::shortcuts::{Binding, CONFLICT, Physical};
use std::time::SystemTime;
use windows::Win32::UI::{
    Input::KeyboardAndMouse::*,
    WindowsAndMessaging::{MSG, PM_REMOVE, PeekMessageW, WM_HOTKEY},
};

fn name(code: u32, fallback: &str) -> String {
    let mut text = [0u16; 64];
    // SAFETY: Input is a virtual key and a stack-owned output buffer. Bit 25
    // requests a common name for both Shift keys.
    let len = unsafe {
        let scan = MapVirtualKeyW(code, MAPVK_VK_TO_VSC);
        if scan == 0 {
            0
        } else {
            GetKeyNameTextW(((scan << 16) | (1 << 25)) as i32, &mut text)
        }
    };
    if len <= 0 {
        return fallback.into();
    }
    String::from_utf16_lossy(&text[..len as usize])
        .trim()
        .to_owned()
}

fn down(code: u32) -> bool {
    // SAFETY: GetAsyncKeyState accepts a virtual key. A desktop switch returns
    // zero and ends the hold even if WM_KEYUP was lost.
    unsafe { GetAsyncKeyState(code as i32) < 0 }
}

pub(crate) fn shortcut(binding: &Binding) -> Result<(), &'static str> {
    let key = binding.key();
    let code = u32::from(VK_F1.0) + u32::from(key.number) - 1;
    let shift = u32::from(VK_SHIFT.0);
    let mut modifiers = MOD_NOREPEAT;
    let mut label = name(code, &format!("F{}", key.number));
    if key.shift {
        modifiers |= MOD_SHIFT;
        label = format!("{}+{label}", name(shift, "Shift"));
    }
    // SAFETY: This dedicated worker owns both the registration and message
    // queue. No HWND is shared with the WebView thread.
    if unsafe { RegisterHotKey(None, 1, modifiers, code) }.is_err() {
        binding.report(&label, CONFLICT);
        return Ok(());
    }
    binding.report(&label, "");
    let mut last = SystemTime::now();
    let mut state = Physical::default();
    while let Some(blocked) = binding.tick(&mut last) {
        let mut message = MSG::default();
        let mut pressed = false;
        // SAFETY: Only WM_HOTKEY messages for this thread are consumed.
        while unsafe { PeekMessageW(&mut message, None, WM_HOTKEY, WM_HOTKEY, PM_REMOVE) }.as_bool()
        {
            pressed |= message.wParam.0 == 1;
        }
        if pressed || state.polling() {
            let allowed = !blocked
                && down(shift) == key.shift
                && ![VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN]
                    .iter()
                    .any(|c| down(u32::from(c.0)));
            if let Some(held) = state.update(pressed, down(code), allowed) {
                binding.edge(held);
            }
        }
    }
    // SAFETY: This is the same registration and owning thread.
    let _ = unsafe { UnregisterHotKey(None, 1) };
    Ok(())
}
