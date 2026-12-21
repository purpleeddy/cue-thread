use super::window::FrameWindow;
use crate::{Window, bridge::allow_navigation};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::{cell::Cell, path::Path, rc::Rc, time::Instant};
use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
use windows::{
    Win32::Foundation::E_POINTER,
    core::{HSTRING, Interface, PWSTR, Result, w},
};

pub(super) fn create(
    frame: &FrameWindow,
    profile: &Path,
    deadline: Instant,
) -> Result<ICoreWebView2Controller> {
    let environment = Rc::new(Cell::new(None));
    let result = environment.clone();
    let ready =
        CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |status, env| {
            result.set(Some(
                status.and_then(|()| env.ok_or_else(|| E_POINTER.into())),
            ));
            Ok(())
        }));
    // SAFETY: The private profile and owning HWND outlive the controller.
    // Both completions run on the creating STA while the window pumps messages.
    unsafe {
        let options: ICoreWebView2EnvironmentOptions =
            CoreWebView2EnvironmentOptions::default().into();
        options.SetAdditionalBrowserArguments(w!(
            "--disable-background-networking --disable-sync --no-first-run"
        ))?;
        CreateCoreWebView2EnvironmentWithOptions(None, &HSTRING::from(profile), &options, &ready)?;
        let env = frame
            .wait(&environment, deadline)?
            .cast::<ICoreWebView2Environment10>()?;
        let settings = env.CreateCoreWebView2ControllerOptions()?;
        settings.SetIsInPrivateModeEnabled(true)?;
        let controller = Rc::new(Cell::new(None));
        let result = controller.clone();
        let ready = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
            move |status, control| {
                result.set(Some(
                    status.and_then(|()| control.ok_or_else(|| E_POINTER.into())),
                ));
                Ok(())
            },
        ));
        env.CreateCoreWebView2ControllerWithOptions(frame.hwnd, &settings, &ready)?;
        frame.wait(&controller, deadline)
    }
}

pub(super) fn configure(
    controller: &ICoreWebView2Controller,
    host: Rc<Window>,
    html: &str,
) -> Result<ICoreWebView2> {
    // NavigateToString exposes this encoded URI only during NavigationStarting.
    // Subsequent messages have the in-memory document's about:blank origin.
    let document = format!(
        "data:text/html;charset=utf-8;base64,{}",
        STANDARD.encode(html)
    );
    let mut initial = Some(document.clone());
    // SAFETY: All callbacks are held by the controller and run on the window's
    // STA. We copy COM-owned strings into Rust before freeing their allocations.
    unsafe {
        controller
            .cast::<ICoreWebView2Controller4>()?
            .SetAllowExternalDrop(false)?;
        let view = controller.CoreWebView2()?;
        let settings = view.Settings()?.cast::<ICoreWebView2Settings4>()?;
        settings.SetAreHostObjectsAllowed(false)?;
        settings.SetAreDefaultContextMenusEnabled(false)?;
        settings.SetAreBrowserAcceleratorKeysEnabled(false)?;
        settings.SetAreDevToolsEnabled(false)?;
        settings.SetIsStatusBarEnabled(false)?;
        settings.SetIsBuiltInErrorPageEnabled(false)?;
        settings.SetIsGeneralAutofillEnabled(false)?;
        settings.SetIsPasswordAutosaveEnabled(false)?;
        settings.SetIsWebMessageEnabled(true)?;

        let mut token = 0;
        view.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |_, event| {
                if let Some(event) = event {
                    let mut uri = PWSTR::null();
                    let allowed = event.Uri(&mut uri).is_ok()
                        && allow_navigation(&mut initial, &CoTaskMemPWSTR::from(uri).to_string());
                    event.SetCancel(!allowed)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        view.add_FrameNavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(|_, event| {
                if let Some(event) = event {
                    event.SetCancel(true)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        view.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(|_, event| {
                if let Some(event) = event {
                    event.SetHandled(true)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        view.add_PermissionRequested(
            &PermissionRequestedEventHandler::create(Box::new(|_, event| {
                if let Some(event) = event {
                    event.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        view.cast::<ICoreWebView2_4>()?.add_DownloadStarting(
            &DownloadStartingEventHandler::create(Box::new(|_, event| {
                if let Some(event) = event {
                    event.SetCancel(true)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        for pattern in [w!("http://*"), w!("https://*"), w!("file://*")] {
            view.AddWebResourceRequestedFilter(pattern, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?;
        }
        let environment = view.cast::<ICoreWebView2_2>()?.Environment()?;
        view.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, event| {
                if let Some(event) = event {
                    let response = environment.CreateWebResourceResponse(
                        None,
                        403,
                        w!("Forbidden"),
                        w!(""),
                    )?;
                    event.SetResponse(&response)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        let renderer = host.clone();
        view.add_ProcessFailed(
            &ProcessFailedEventHandler::create(Box::new(move |_, event| {
                // WebView2 can restart a failed GPU or utility process itself.
                // A lost document must release the mic before the next UI tick.
                if let Some(event) = event {
                    let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                    event.ProcessFailedKind(&mut kind)?;
                    if matches!(
                        kind,
                        COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED
                            | COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED
                    ) {
                        renderer.renderer_failed();
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
        view.add_WebMessageReceived(
            &WebMessageReceivedEventHandler::create(Box::new(move |_, event| {
                if let Some(event) = event {
                    let mut origin = PWSTR::null();
                    event.Source(&mut origin)?;
                    let source = CoTaskMemPWSTR::from(origin).to_string();
                    if source == "about:blank" || source == document {
                        let mut raw = PWSTR::null();
                        if event.TryGetWebMessageAsString(&mut raw).is_ok() {
                            host.post(&CoTaskMemPWSTR::from(raw).to_string());
                        }
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
        view.NavigateToString(&HSTRING::from(html))?;
        Ok(view)
    }
}
