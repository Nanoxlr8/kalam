//! The web view inside the main window. Everything here runs on the window's thread; the web view answers through
//! callbacks on the same thread, so nothing needs a lock and nothing may block.
use super::files::{self, ORIGIN};
use super::{Look, OnEvent, WindowEvent};
use crate::log;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::*;
use windows::core::{Interface, Result, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{E_FAIL, HWND, RECT};
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

/// Kalam's page needs none of what these do in the background.
const SWITCHES: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,ElasticOverscroll \
    --disable-background-networking --disable-component-update --disable-domain-reliability --no-pings \
    --renderer-process-limit=1";
/// More crashes than this within a minute, and the window says so instead of trying again.
const MAX_CRASHES: usize = 3;

pub(super) struct Web {
    hwnd: HWND,
    cache: PathBuf,
    on_event: OnEvent,
    view: RefCell<Option<View>>,
    address: RefCell<String>,
    dark: Cell<bool>,
    closed: Cell<bool>,
    crashes: RefCell<Vec<Instant>>,
}

#[derive(Clone)]
struct View {
    controller: ICoreWebView2Controller,
    page: ICoreWebView2,
}

impl Web {
    pub(super) fn new(hwnd: HWND, cache: PathBuf, on_event: OnEvent) -> Rc<Web> {
        Rc::new(Web {
            hwnd,
            cache,
            on_event,
            view: RefCell::new(None),
            address: RefCell::default(),
            dark: Cell::new(false),
            closed: Cell::new(false),
            crashes: RefCell::default(),
        })
    }

    /// Returns at once; the page appears a moment later. Until then the window shows its background colour.
    pub(super) fn start(self: &Rc<Self>, look: &Look) {
        *self.address.borrow_mut() = format!("{ORIGIN}index.html?lang={}&theme={}", look.lang, look.theme);
        self.dark.set(look.dark);
        if let Err(error) = self.create_environment() {
            self.fail(&error);
        }
    }

    fn create_environment(self: &Rc<Self>) -> Result<()> {
        let options = CoreWebView2EnvironmentOptions::default();
        // SAFETY: nobody else has a reference to the options yet.
        unsafe {
            options.set_additional_browser_arguments(SWITCHES.into());
            options.set_enable_tracking_prevention(false);
        }
        let options: ICoreWebView2EnvironmentOptions = options.into();
        let cache = HSTRING::from(self.cache.as_os_str());
        let web = self.clone();
        let done = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |status, environment| {
            match status.and(environment.ok_or_else(|| E_FAIL.into())) {
                Ok(environment) => web.create_view(&environment),
                Err(error) => web.fail(&error),
            }
            Ok(())
        }));
        // SAFETY: the strings live until the call returns, and the callback owns what it needs.
        unsafe { CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &cache, &options, &done) }
    }

    fn create_view(self: &Rc<Self>, environment: &ICoreWebView2Environment) {
        let web = self.clone();
        let for_files = environment.clone();
        let done = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |status, controller| {
            let result = status.and(controller.ok_or_else(|| E_FAIL.into())).and_then(|c| web.adopt(c, &for_files));
            if let Err(error) = result {
                web.fail(&error);
            }
            Ok(())
        }));
        // SAFETY: the window lives as long as this thread's loop.
        if let Err(error) = unsafe { environment.CreateCoreWebView2Controller(self.hwnd, &done) } {
            self.fail(&error);
        }
    }

    /// The view exists: set it up, then load the page.
    fn adopt(self: &Rc<Self>, controller: ICoreWebView2Controller, environment: &ICoreWebView2Environment) -> Result<()> {
        // SAFETY: calls into a live COM object on its own thread.
        unsafe {
            if self.closed.get() {
                return controller.Close();
            }
            let page = controller.CoreWebView2()?;
            configure(&page.Settings()?)?;
            self.listen(&page, environment)?;
            *self.view.borrow_mut() = Some(View { controller: controller.clone(), page: page.clone() });
            self.set_background(self.dark.get());
            controller.SetBounds(self.area())?;
            controller.SetIsVisible(true)?;
            let address = HSTRING::from(self.address.borrow().as_str());
            page.Navigate(&address)?;
            controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC)
        }
    }

    /// # Safety
    /// `page` must belong to this thread.
    unsafe fn listen(self: &Rc<Self>, page: &ICoreWebView2, environment: &ICoreWebView2Environment) -> Result<()> {
        let mut token = 0;
        let everything = HSTRING::from("*");
        let environment = environment.clone();
        let web = self.clone();
        let crashed = self.clone();
        unsafe {
            page.AddWebResourceRequestedFilter(&everything, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?;
            page.add_WebResourceRequested(
                &WebResourceRequestedEventHandler::create(Box::new(move |_, request| {
                    request.map_or(Ok(()), |request| answer(&environment, &request))
                })),
                &mut token,
            )?;
            page.add_WebMessageReceived(
                &WebMessageReceivedEventHandler::create(Box::new(move |_, message| {
                    let Some(message) = message else { return Ok(()) };
                    if text(|out| message.Source(out))?.starts_with(ORIGIN) {
                        (web.on_event)(WindowEvent::Message(text(|out| message.WebMessageAsJson(out))?));
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            page.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(|_, navigation| {
                    let Some(navigation) = navigation else { return Ok(()) };
                    let ours = text(|out| navigation.Uri(out))?.starts_with(ORIGIN);
                    navigation.SetCancel(!ours)
                })),
                &mut token,
            )?;
            page.add_NewWindowRequested(
                &NewWindowRequestedEventHandler::create(Box::new(|_, window| {
                    window.map_or(Ok(()), |window| window.SetHandled(true))
                })),
                &mut token,
            )?;
            page.add_ProcessFailed(
                &ProcessFailedEventHandler::create(Box::new(move |_, failure| {
                    let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                    if let Some(failure) = failure {
                        failure.ProcessFailedKind(&mut kind)?;
                    }
                    crashed.on_crash(kind);
                    Ok(())
                })),
                &mut token,
            )
        }
    }

    fn on_crash(self: &Rc<Self>, kind: COREWEBVIEW2_PROCESS_FAILED_KIND) {
        log!("web view process failed: {}", kind.0);
        let browser_gone = kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED;
        let page_gone = kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED
            || kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE;
        if self.closed.get() || !(browser_gone || page_gone) {
            return;
        }
        let too_many = {
            let mut crashes = self.crashes.borrow_mut();
            crashes.retain(|when| when.elapsed() < Duration::from_secs(60));
            crashes.push(Instant::now());
            crashes.len() > MAX_CRASHES
        };
        let result = if too_many {
            Err(E_FAIL.into())
        } else if browser_gone {
            self.view.borrow_mut().take();
            self.create_environment()
        } else {
            // SAFETY: a live COM object on its own thread.
            self.view().map_or(Ok(()), |view| unsafe { view.page.Reload() })
        };
        if let Err(error) = result {
            self.fail(&error);
        }
    }

    fn fail(&self, error: &windows::core::Error) {
        if !self.closed.get() {
            log!("web view: {error}");
            (self.on_event)(WindowEvent::Failed(error.message()));
        }
    }

    fn view(&self) -> Option<View> {
        self.view.borrow().clone()
    }

    fn area(&self) -> RECT {
        let mut area = RECT::default();
        // SAFETY: our own window.
        let _ = unsafe { GetClientRect(self.hwnd, &mut area) };
        area
    }

    pub(super) fn post(&self, json: &str) {
        if let Some(view) = self.view() {
            // SAFETY: a live COM object on its own thread. Fails only for broken JSON or while closing.
            let _ = unsafe { view.page.PostWebMessageAsJson(&HSTRING::from(json)) };
        }
    }

    pub(super) fn set_background(&self, dark: bool) {
        self.dark.set(dark);
        let (r, g, b) = if dark { (0x1a, 0x1d, 0x1c) } else { (0xf2, 0xf4, 0xf3) };
        if let Some(controller) = self.view().and_then(|view| view.controller.cast::<ICoreWebView2Controller2>().ok()) {
            // SAFETY: a live COM object on its own thread.
            let _ = unsafe { controller.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 255, R: r, G: g, B: b }) };
        }
    }

    pub(super) fn resized(&self, minimized: bool) {
        let Some(view) = self.view() else { return };
        // SAFETY: a live COM object on its own thread.
        unsafe {
            if !minimized {
                let _ = view.controller.SetBounds(self.area());
            }
            let _ = view.controller.SetIsVisible(!minimized);
            if let Ok(page) = view.page.cast::<ICoreWebView2_19>() {
                let _ = page.SetMemoryUsageTargetLevel(if minimized {
                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
                } else {
                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
                });
            }
        }
    }

    pub(super) fn moved(&self) {
        if let Some(view) = self.view() {
            // SAFETY: a live COM object on its own thread.
            let _ = unsafe { view.controller.NotifyParentWindowPositionChanged() };
        }
    }

    pub(super) fn focus(&self) {
        if let Some(view) = self.view() {
            // SAFETY: a live COM object on its own thread.
            let _ = unsafe { view.controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC) };
        }
    }

    pub(super) fn close(&self) {
        self.closed.set(true);
        let view = self.view.borrow_mut().take();
        if let Some(view) = view {
            // SAFETY: a live COM object on its own thread. This ends the web view's processes.
            let _ = unsafe { view.controller.Close() };
        }
    }
}

/// # Safety
/// `settings` must belong to this thread.
unsafe fn configure(settings: &ICoreWebView2Settings) -> Result<()> {
    unsafe {
        settings.SetAreDefaultContextMenusEnabled(cfg!(debug_assertions))?;
        settings.SetAreDevToolsEnabled(cfg!(debug_assertions))?;
        settings.SetAreHostObjectsAllowed(false)?;
        settings.SetAreDefaultScriptDialogsEnabled(false)?;
        settings.SetIsStatusBarEnabled(false)?;
        settings.SetIsBuiltInErrorPageEnabled(false)?;
        // These came later than the first web view; without them everything still works.
        if let Ok(settings) = settings.cast::<ICoreWebView2Settings3>() {
            settings.SetAreBrowserAcceleratorKeysEnabled(false)?;
        }
        if let Ok(settings) = settings.cast::<ICoreWebView2Settings4>() {
            settings.SetIsPasswordAutosaveEnabled(false)?;
            settings.SetIsGeneralAutofillEnabled(false)?;
        }
        if let Ok(settings) = settings.cast::<ICoreWebView2Settings6>() {
            settings.SetIsSwipeNavigationEnabled(false)?;
        }
        if let Ok(settings) = settings.cast::<ICoreWebView2Settings8>() {
            settings.SetIsReputationCheckingRequired(false)?;
        }
    }
    Ok(())
}

/// Answers every request of the page from the files inside the exe.
fn answer(environment: &ICoreWebView2Environment, request: &ICoreWebView2WebResourceRequestedEventArgs) -> Result<()> {
    // SAFETY: live COM objects on their own thread.
    unsafe {
        let uri = request.Request()?;
        let uri = text(|out| uri.Uri(out))?;
        // Audio from the history is played from memory inside the page.
        if uri.starts_with("blob:") || uri.starts_with("data:") {
            return Ok(());
        }
        let file = files::serve(&uri);
        let headers = HSTRING::from(format!(
            "Content-Type: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff",
            file.mime
        ));
        let reason = HSTRING::from(if file.status == 200 { "OK" } else { "Not Found" });
        let body = SHCreateMemStream(Some(file.body));
        let response = environment.CreateWebResourceResponse(body.as_ref(), file.status, &reason, &headers)?;
        request.SetResponse(&response)
    }
}

/// Reads a string that the web view allocates.
fn text(read: impl FnOnce(*mut PWSTR) -> Result<()>) -> Result<String> {
    let mut value = PWSTR::null();
    read(&mut value)?;
    Ok(take_pwstr(value))
}
