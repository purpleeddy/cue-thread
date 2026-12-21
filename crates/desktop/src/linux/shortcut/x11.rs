use super::Watches;
use crate::shortcuts::{Binding, CONFLICT, Physical, UNAVAILABLE};
use std::{collections::HashMap, time::SystemTime};
use x11rb::{
    CURRENT_TIME,
    connection::Connection,
    protocol::{
        Event,
        xproto::{ConnectionExt, GrabMode, Mapping, ModMask},
    },
};

fn keycodes(connection: &impl Connection) -> Result<HashMap<u32, u8>, &'static str> {
    let setup = connection.setup();
    let first = setup.min_keycode;
    let count = setup
        .max_keycode
        .checked_sub(first)
        .and_then(|n| n.checked_add(1))
        .ok_or(UNAVAILABLE)?;
    let map = connection
        .get_keyboard_mapping(first, count)
        .map_err(|_| UNAVAILABLE)?
        .reply()
        .map_err(|_| UNAVAILABLE)?;
    if map.keysyms_per_keycode == 0 {
        return Err(UNAVAILABLE);
    }
    Ok(map
        .keysyms
        .chunks_exact(map.keysyms_per_keycode as usize)
        .zip(first..=setup.max_keycode)
        .rev()
        .map(|(symbols, code)| (symbols[0], code))
        .collect())
}

pub(super) fn run(binding: &Binding, watches: &Watches) -> Result<(), &'static str> {
    // Checked requests on a private connection leave GTK's Xlib error
    // handler untouched. Closing the connection releases every partial grab.
    let (connection, screen) = x11rb::connect(None).map_err(|_| UNAVAILABLE)?;
    let root = connection
        .setup()
        .roots
        .get(screen)
        .ok_or(UNAVAILABLE)?
        .root;
    let key = binding.key();
    let symbol = 0xffbe + u32::from(key.number) - 1; // XK_F1
    let mut codes = keycodes(&connection)?;
    let code = *codes
        .get(&symbol)
        .ok_or("이 키보드에서 해당 기능 키를 찾지 못했습니다. 다른 키를 선택하세요.")?;
    for lock in [0, 2, 16, 18] {
        // Caps Lock, Num Lock
        let mask = ModMask::from(lock | u16::from(key.shift));
        connection
            .grab_key(false, root, mask, code, GrabMode::ASYNC, GrabMode::ASYNC)
            .map_err(|_| UNAVAILABLE)?
            .check()
            .map_err(|_| CONFLICT)?;
    }
    binding.report("", "");
    let mut state = Physical::default();
    let mut last = SystemTime::now();
    while let Some(blocked) = watches.tick(binding, &mut last) {
        let mut pressed = false;
        while let Some(event) = connection.poll_for_event().map_err(|_| UNAVAILABLE)? {
            match event {
                Event::KeyPress(event) if event.detail == code => {
                    // Do not capture unrelated keys for the duration of a hold.
                    connection
                        .ungrab_keyboard(CURRENT_TIME)
                        .map_err(|_| UNAVAILABLE)?;
                    pressed = true;
                }
                Event::MappingNotify(event) if event.request != Mapping::POINTER => {
                    codes = keycodes(&connection)?;
                    if codes.get(&symbol) != Some(&code) {
                        return Err("키보드 설정이 바뀌었습니다. 단축키 등록을 다시 시도하세요.");
                    }
                }
                _ => {}
            }
        }
        if !state.polling() && !pressed {
            continue;
        }
        let keys = connection
            .query_keymap()
            .map_err(|_| UNAVAILABLE)?
            .reply()
            .map_err(|_| UNAVAILABLE)?
            .keys;
        let down = |code: u8| keys[code as usize / 8] & (1 << (code % 8)) != 0;
        let any = |symbols: &[u32]| {
            symbols
                .iter()
                .any(|s| codes.get(s).is_some_and(|&code| down(code)))
        };
        let shifted = any(&[0xffe1, 0xffe2]);
        let other = any(&[0xffe3, 0xffe4, 0xffe9, 0xffea, 0xffeb, 0xffec]);
        let allowed = !blocked && shifted == key.shift && !other;
        if let Some(held) = state.update(pressed, down(code), allowed) {
            binding.edge(held);
        }
    }
    Ok(())
}
