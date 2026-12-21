use crate::{Window, preferences::frame};
use gtk::{gdk::prelude::MonitorExt, gio, glib, prelude::*};
use std::{rc::Rc, time::Duration};
use webkit2gtk::{
    NavigationPolicyDecision, NavigationPolicyDecisionExt, PermissionRequestExt, PolicyDecisionExt,
    PolicyDecisionType, SettingsExt, URIRequestExt, UserContentManager, UserContentManagerExt,
    WebContext, WebView, WebViewExt,
};

fn folder(owner: &gtk::Window) -> Option<String> {
    use gtk::{FileChooserAction, FileChooserDialog, ResponseType};
    let dialog = FileChooserDialog::with_buttons(
        Some("모델 폴더 선택"),
        Some(owner),
        FileChooserAction::SelectFolder,
        &[
            ("취소", ResponseType::Cancel),
            ("선택", ResponseType::Accept),
        ],
    );
    dialog.set_local_only(true);
    let result = (dialog.run() == ResponseType::Accept)
        .then(|| dialog.filename())
        .flatten();
    dialog.close();
    result?.into_os_string().into_string().ok()
}

fn restore(window: &gtk::Window, host: Rc<Window>) {
    let display = window.display();
    let primary = display.primary_monitor();
    let mut monitors: Vec<_> = (0..display.n_monitors())
        .filter_map(|i| display.monitor(i))
        .collect();
    monitors.sort_by_key(|m| Some(m) != primary.as_ref());
    let areas: Vec<_> = monitors
        .iter()
        .map(|m| {
            let area = m.workarea();
            [area.x(), area.y(), area.width(), area.height()]
        })
        .collect();
    let saved = host.preferences.saved();
    let [x, y, w, h] = frame(&areas, saved, 1.);
    window.set_size_request(520, 560);
    window.set_default_size(w, h);
    if saved.is_some() {
        window.move_(x, y);
    } else {
        window.set_position(gtk::WindowPosition::Center);
    }
    window.connect_delete_event(move |window, _| {
        if !window.is_maximized() {
            let (x, y) = window.position();
            let (w, h) = window.size();
            host.save_frame([x, y, w, h]);
        }
        glib::Propagation::Proceed
    });
}

pub(crate) fn run(host: Rc<Window>, html: &str) -> Result<(), &'static str> {
    gtk::init().map_err(|_| "데스크톱 화면에 연결할 수 없습니다.")?;
    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.set_title("CueThread");
    restore(&window, host.clone());
    let messages = UserContentManager::new();
    let bridge = host.clone();
    messages.connect_script_message_received(Some("cue"), move |_, result| {
        if let Some(value) = result.js_value() {
            bridge.post(&value.to_string());
        }
    });
    if !messages.register_script_message_handler("cue") {
        return Err("앱 화면에 연결하지 못했습니다.");
    }
    let context = WebContext::new_ephemeral();
    let view = WebView::builder()
        .web_context(&context)
        .user_content_manager(&messages)
        .build();
    let settings = WebViewExt::settings(&view).ok_or("WebKitGTK 설정을 읽지 못했습니다.")?;
    settings.set_allow_file_access_from_file_urls(false);
    settings.set_allow_universal_access_from_file_urls(false);
    settings.set_enable_developer_extras(false);
    settings.set_javascript_can_open_windows_automatically(false);
    view.drag_dest_unset();
    view.connect_context_menu(|_, _, _, _| true);
    view.connect_permission_request(|_, request| {
        request.deny();
        true
    });
    view.connect_decide_policy(|_, decision, kind| {
        if kind == PolicyDecisionType::Response {
            return false;
        }
        let allowed = kind == PolicyDecisionType::NavigationAction
            && decision
                .downcast_ref::<NavigationPolicyDecision>()
                .and_then(|d| d.navigation_action())
                .and_then(|action| action.request())
                .and_then(|request| request.uri())
                .as_deref()
                == Some("about:blank");
        if !allowed {
            decision.ignore();
        }
        !allowed
    });
    let focus = host.clone();
    window.connect_focus_out_event(move |_, _| {
        focus.release();
        glib::Propagation::Proceed
    });
    let minimize = host.clone();
    window.connect_window_state_event(move |_, event| {
        if event
            .new_window_state()
            .contains(gtk::gdk::WindowState::ICONIFIED)
        {
            minimize.release();
        }
        glib::Propagation::Proceed
    });
    window.connect_destroy(|_| gtk::main_quit());
    let renderer = host.clone();
    view.connect_web_process_terminated(move |_, _| renderer.renderer_failed());
    window.add(&view);
    view.load_html(html, Some("about:blank"));
    window.show_all();
    let timer = glib::timeout_add_local(Duration::from_millis(16), move || {
        if !host.pump(
            |script| view.evaluate_javascript(script, None, None, gio::Cancellable::NONE, |_| {}),
            || folder(&window),
        ) {
            window.close();
        }
        glib::ControlFlow::Continue
    });
    gtk::main();
    timer.remove();
    Ok(())
}
