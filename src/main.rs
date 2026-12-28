//! NotchSend: drag things onto the MacBook notch, drop them on AirDrop or Blip.
//!
//! One borderless panel sits exactly over the notch, fully transparent until the
//! pointer or a drag reaches it. There are no idle timers; the one event monitor
//! only wakes the app while a mouse button is held and moving. All animation is
//! Core Animation, so it runs in WindowServer.

/// Prints what happens in the developer test build, compiles to nothing otherwise.
macro_rules! trace {
    ($($arg:tt)*) => { if cfg!(feature = "selftest") { eprintln!($($arg)*) } };
}

mod payload;

#[cfg(feature = "selftest")]
mod selftest;

use std::cell::{Cell, OnceCell, RefCell};
use std::ptr::NonNull;

use block2::RcBlock;
use payload::{Payload, Urls};

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{
    AnyThread, ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class,
    msg_send, sel,
};
use objc2_app_kit::*;
use objc2_core_foundation::{CGFloat, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGAssociateMouseAndMouseCursorPosition, CGWarpMouseCursorPosition};
use objc2_foundation::*;
use objc2_quartz_core::*;
use objc2_service_management::{SMAppService, SMAppServiceStatus};

const BLIP_BUNDLE_ID: &str = "net.blip.macos";
/// The entry Blip adds to the macOS Services menu (see NSServices in its Info.plist).
const BLIP_SERVICE: &str = "Blip…";
const BLIP_SHARE_EXTENSION: &str = "net.blip.macos.share";
const HAPTICS_OFF_KEY: &str = "hapticsOff";

// Layout, in points. Zone radius = PANEL_RADIUS - PAD keeps the corners concentric.
const PANEL_W: CGFloat = 320.0;
const PAD: CGFloat = 12.0;
const GAP: CGFloat = 8.0;
const ZONE_H: CGFloat = 88.0;
const ICON: CGFloat = 40.0;
const LABEL_H: CGFloat = 16.0;
const PANEL_RADIUS: CGFloat = 24.0;
const NOTCH_RADIUS: CGFloat = 10.0;

/// How much the notch grows when the pointer rests on it.
const PEEK: CGSize = CGSize::new(16.0, 8.0);
const PEEK_RADIUS: CGFloat = 14.0;
/// Room around the peek shape for its small bounce.
const PEEK_SLACK: CGFloat = 6.0;
/// During a drag the panel also opens this far below and beside the notch, so nobody
/// has to push against the top edge, which is what opens Mission Control.
const CATCH: CGSize = CGSize::new(20.0, 24.0);
/// While over the panel, the pointer is kept this far from the top edge.
const EDGE: CGFloat = 4.0;

const PEEK_TIME: f64 = 0.3;
const OPEN_TIME: f64 = 0.35;
const CLOSE_TIME: f64 = 0.25;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Target {
    AirDrop,
    Blip,
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
enum Mode {
    #[default]
    Closed,
    /// Slightly larger: the pointer is on the notch.
    Peek,
    /// Both drop areas are showing.
    Open,
}

#[derive(Clone, Copy)]
enum Tap {
    Light,
    Strong,
}

/// A drop whose files are still being written by the source app.
struct Loading {
    target: Target,
    folder: Retained<NSURL>,
    expected: usize,
    answered: usize,
    files: Vec<Retained<NSURL>>,
}

struct Zone {
    target: Target,
    back: Retained<CALayer>,
    icon: Retained<CALayer>,
    text: Retained<CATextLayer>,
    enabled: bool,
}

/// Layers are created on the first drag, not at launch.
struct Ui {
    shape: Retained<CALayer>,
    content: Retained<CALayer>,
    zones: [Zone; 2],
}

#[derive(Default)]
struct State {
    /// Notch rectangle in screen coordinates.
    notch: Cell<NSRect>,
    ui: OnceCell<Ui>,
    mode: Cell<Mode>,
    hot: Cell<Option<Target>>,
    pending: RefCell<Option<(Target, Urls)>>,
    loading: RefCell<Option<Loading>>,
    /// Drag pasteboard version when the last mouse press ended. A different
    /// version means something is being dragged right now.
    drag_seen: Cell<NSInteger>,
    /// Kept alive while the AirDrop window is on screen.
    sharing: RefCell<Option<Retained<NSSharingService>>>,
}

define_class!(
    // SAFETY: NSView has no subclassing requirements we break; no Drop impl.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "NotchSendView"]
    #[ivars = State]
    struct NotchView;

    unsafe impl NSObjectProtocol for NotchView {}

    unsafe impl NSDraggingDestination for NotchView {
        #[unsafe(method(draggingEntered:))]
        fn dragging_entered(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            if self.ivars().loading.borrow().is_some() {
                return NSDragOperation::None;
            }
            self.expand();
            self.track(info)
        }

        #[unsafe(method(draggingUpdated:))]
        fn dragging_updated(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            if self.ivars().loading.borrow().is_some() {
                return NSDragOperation::None;
            }
            self.keep_off_top_edge();
            self.track(info)
        }

        #[unsafe(method(draggingExited:))]
        fn dragging_exited(&self, _info: Option<&ProtocolObject<dyn NSDraggingInfo>>) {
            self.close();
        }

        #[unsafe(method(draggingEnded:))]
        fn dragging_ended(&self, _info: &ProtocolObject<dyn NSDraggingInfo>) {
            self.close();
        }

        #[unsafe(method(performDragOperation:))]
        fn perform_drag(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> Bool {
            let Some(target) = self.target_at(info.draggingLocation()) else { return Bool::NO };
            let accepted = match payload::read(&info.draggingPasteboard()) {
                Some(Payload::Ready(urls)) => {
                    self.ivars().pending.replace(Some((target, urls)));
                    // Let the source app finish its drag before a sharing window opens.
                    self.after(0.0, sel!(sendPending));
                    true
                }
                Some(Payload::Promised(promises)) => self.receive(target, &promises),
                None => false,
            };
            if accepted {
                self.tap(Tap::Strong);
            }
            Bool::new(accepted)
        }
    }

    unsafe impl NSSharingServiceDelegate for NotchView {
        #[unsafe(method(sharingService:didShareItems:))]
        fn did_share(&self, _service: &NSSharingService, _items: &NSArray) {
            self.sharing_done();
        }

        #[unsafe(method(sharingService:didFailToShareItems:error:))]
        fn did_fail(&self, _service: &NSSharingService, _items: &NSArray, _error: &NSError) {
            // Also called when the person cancels. AirDrop shows its own errors.
            self.sharing_done();
        }
    }

    impl NotchView {
        #[unsafe(method(sendPending))]
        fn send_pending(&self) {
            let pending = self.ivars().pending.take();
            if let Some((target, urls)) = pending {
                self.send(target, &urls);
            }
        }

        #[unsafe(method(shrinkWindow))]
        fn shrink_window(&self) {
            if self.ivars().mode.get() == Mode::Closed {
                self.set_window_frame(self.ivars().notch.get());
            }
        }

        // ---- Pointer without a drag ----

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            // A short wait ignores a pointer that is only crossing the menu bar.
            if self.ivars().mode.get() == Mode::Closed {
                self.after(0.05, sel!(peek));
            }
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.check_peek();
        }

        #[unsafe(method(peek))]
        fn peek_action(&self) {
            self.peek();
        }

        /// Resizing the window can swallow an exit event, so look again while grown.
        #[unsafe(method(checkPeek))]
        fn check_peek_action(&self) {
            self.check_peek();
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        /// Opens the menu under the notch, where it isn't hidden by the cutout.
        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, _event: &NSEvent) {
            let menu = self.build_menu();
            let width = self.bounds().size.width;
            let at = NSPoint::new((width - menu.size().width) / 2.0, -4.0);
            menu.popUpMenuPositioningItem_atLocation_inView(None, at, Some(self));
            self.check_peek();
        }

        // ---- Promised files ----

        /// Main thread. The argument is a finished file, or the drop folder for a failure.
        #[unsafe(method(promiseAnswered:))]
        fn promise_answered(&self, url: &NSURL) {
            self.promise_done(url);
        }

        #[unsafe(method(showPreparing))]
        fn show_preparing(&self) {
            let target = self.ivars().loading.borrow().as_ref().map(|l| l.target);
            if target.is_some() {
                self.set_preparing(target);
            }
        }

        #[unsafe(method(giveUpLoading))]
        fn give_up_loading(&self) {
            self.finish_loading();
        }

        #[unsafe(method(screensChanged:))]
        fn screens_changed(&self, _note: &NSNotification) {
            self.place_on_notch();
        }

        // Control-click, the other way to right-click.
        #[unsafe(method_id(menuForEvent:))]
        fn menu_for_event(&self, _event: &NSEvent) -> Option<Retained<NSMenu>> {
            Some(self.build_menu())
        }

        #[unsafe(method(toggleHaptics:))]
        fn toggle_haptics(&self, _sender: Option<&AnyObject>) {
            let defaults = NSUserDefaults::standardUserDefaults();
            let key = NSString::from_str(HAPTICS_OFF_KEY);
            defaults.setBool_forKey(!defaults.boolForKey(&key), &key);
            self.tap(Tap::Strong);
        }

        #[unsafe(method(toggleLogin:))]
        fn toggle_login(&self, _sender: Option<&AnyObject>) {
            let service = unsafe { SMAppService::mainAppService() };
            let result = if unsafe { service.status() } == SMAppServiceStatus::Enabled {
                unsafe { service.unregisterAndReturnError() }
            } else {
                unsafe { service.registerAndReturnError() }
            };
            if let Err(error) = result {
                self.alert("Couldn’t change the login setting", &error.localizedDescription().to_string());
            }
        }
    }
);

impl NotchView {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(State::default());
        unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] }
    }

    // ---- Window ------------------------------------------------------------

    fn place_on_notch(&self) {
        let Some(window) = self.window() else { return };
        match find_notch(self.mtm()) {
            Some(notch) => {
                self.ivars().notch.set(notch);
                self.ivars().mode.set(Mode::Closed);
                self.set_window_frame(notch);
                window.orderFrontRegardless();
            }
            // Lid closed or no notched display: nothing to attach to.
            None => window.orderOut(None),
        }
    }

    fn set_window_frame(&self, frame: NSRect) {
        let Some(window) = self.window() else { return };
        window.setFrame_display(frame, true);
        if let Some(ui) = self.ivars().ui.get() {
            // The shape hangs from the top center of the window at any size.
            without_actions(|| {
                let top = CGPoint::new(frame.size.width / 2.0, frame.size.height);
                ui.shape.setPosition(top);
            });
        }
    }

    fn open_frame(&self) -> NSRect {
        self.hanging_frame(panel_size(self.ivars().notch.get().size))
    }

    /// A frame of this size, centered on the notch and touching the top of the screen.
    fn hanging_frame(&self, size: CGSize) -> NSRect {
        let notch = self.ivars().notch.get();
        let x = notch.origin.x + (notch.size.width - size.width) / 2.0;
        let y = notch.origin.y + notch.size.height - size.height;
        NSRect::new(NSPoint::new(x, y), size)
    }

    // ---- Expand and collapse -------------------------------------------------

    fn expand(&self) {
        if self.ivars().mode.replace(Mode::Open) == Mode::Open {
            return;
        }
        trace!("open");
        self.cancel(sel!(shrinkWindow));
        self.cancel(sel!(peek));
        self.cancel(sel!(checkPeek));
        let ui = self.ivars().ui.get_or_init(|| self.build_ui());
        let frame = self.open_frame();
        self.set_window_frame(frame);
        self.animate(ui, frame.size, PANEL_RADIUS, (1.0, 1.0), (OPEN_TIME, 0.0));
        self.tap(Tap::Strong);
    }

    fn peek(&self) {
        // With a button held this is a drag, which opens the full panel instead.
        let dragging = NSEvent::pressedMouseButtons() != 0;
        if dragging || self.ivars().mode.get() != Mode::Closed || !self.pointer_inside() {
            return;
        }
        trace!("peek");
        self.ivars().mode.set(Mode::Peek);
        self.cancel(sel!(shrinkWindow));
        let ui = self.ivars().ui.get_or_init(|| self.build_ui());
        let notch = self.ivars().notch.get().size;
        self.set_window_frame(self.hanging_frame(CGSize::new(
            notch.width + PEEK.width + 2.0 * PEEK_SLACK,
            notch.height + PEEK.height + PEEK_SLACK,
        )));
        let size = CGSize::new(notch.width + PEEK.width, notch.height + PEEK.height);
        self.animate(ui, size, PEEK_RADIUS, (1.0, 0.0), (PEEK_TIME, 0.3));
        self.tap(Tap::Light);
        self.after(0.5, sel!(checkPeek));
    }

    fn check_peek(&self) {
        self.cancel(sel!(checkPeek));
        if self.pointer_inside() {
            if self.ivars().mode.get() == Mode::Peek {
                self.after(0.5, sel!(checkPeek));
            }
            return;
        }
        self.cancel(sel!(peek));
        if self.ivars().mode.get() == Mode::Peek {
            self.collapse();
        }
    }

    /// Ends a drag. Stays open while the source app is still writing files.
    fn close(&self) {
        if self.ivars().loading.borrow().is_none() {
            self.collapse();
        }
    }

    fn collapse(&self) {
        if self.ivars().mode.replace(Mode::Closed) == Mode::Closed {
            return;
        }
        trace!("closed");
        self.set_hot(None);
        if let Some(ui) = self.ivars().ui.get() {
            let notch = self.ivars().notch.get().size;
            self.animate(ui, notch, NOTCH_RADIUS, (0.0, 0.0), (CLOSE_TIME, 0.0));
        }
        // Keep the larger window until the animation has settled.
        self.after(CLOSE_TIME * 1.6, sel!(shrinkWindow));
    }

    // ---- Pointer and drags elsewhere on screen --------------------------------

    /// Unlike NSPointInRect this includes the very top row of the screen.
    fn pointer_inside(&self) -> bool {
        let Some(window) = self.window() else { return false };
        contains(window.frame(), NSEvent::mouseLocation())
    }

    /// Runs for every mouse drag in other apps, so it does the cheap test first.
    fn drag_moved(&self) {
        if self.ivars().mode.get() == Mode::Open {
            return;
        }
        let notch = self.ivars().notch.get();
        let catch = self.hanging_frame(CGSize::new(
            notch.size.width + 2.0 * CATCH.width,
            notch.size.height + CATCH.height,
        ));
        // Get ready a little before the pointer arrives.
        let near = NSRect::new(
            NSPoint::new(catch.origin.x - 80.0, catch.origin.y - 80.0),
            NSSize::new(catch.size.width + 160.0, catch.size.height + 80.0),
        );
        let Some(window) = self.window() else { return };
        let waiting = window.frame().size == catch.size;
        if contains(near, NSEvent::mouseLocation()) {
            // Moving a window or selecting text leaves the drag pasteboard alone.
            if !waiting && drag_version() != self.ivars().drag_seen.get() {
                trace!("catch area ready");
                self.cancel(sel!(shrinkWindow));
                self.set_window_frame(catch);
            }
        } else if waiting {
            self.set_window_frame(notch);
        }
    }

    fn drag_finished(&self) {
        self.ivars().drag_seen.set(drag_version());
        if self.ivars().mode.get() == Mode::Closed {
            self.after(CLOSE_TIME * 1.6, sel!(shrinkWindow));
        }
    }

    /// Mission Control opens when the pointer pushes against the top of the screen.
    fn keep_off_top_edge(&self) {
        let notch = self.ivars().notch.get();
        let pointer = NSEvent::mouseLocation();
        if notch.origin.y + notch.size.height - pointer.y >= EDGE {
            return;
        }
        // Quartz counts down from the top left of the first screen.
        let first = NSScreen::screens(self.mtm()).firstObject().map_or(0.0, |s| s.frame().size.height);
        let top = first - (notch.origin.y + notch.size.height);
        CGWarpMouseCursorPosition(CGPoint::new(pointer.x, top + EDGE));
        // Without this the pointer would freeze for a moment after the jump.
        CGAssociateMouseAndMouseCursorPosition(true);
        trace!("kept off the top edge");
    }

    /// The trackpad only plays these while a finger is on it.
    fn tap(&self, tap: Tap) {
        if NSUserDefaults::standardUserDefaults().boolForKey(&NSString::from_str(HAPTICS_OFF_KEY)) {
            return;
        }
        let pattern = match tap {
            Tap::Light => NSHapticFeedbackPattern::Alignment,
            Tap::Strong => NSHapticFeedbackPattern::LevelChange,
        };
        trace!("haptic {pattern:?}");
        NSHapticFeedbackManager::defaultPerformer()
            .performFeedbackPattern_performanceTime(pattern, NSHapticFeedbackPerformanceTime::Now);
    }

    /// Animates from whatever is on screen now, so it can be interrupted midway.
    fn animate(
        &self,
        ui: &Ui,
        size: CGSize,
        radius: CGFloat,
        (alpha, content_alpha): (f32, f32),
        (time, bounce): (f64, f64),
    ) {
        let reduce = NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
        let shown = unsafe { ui.shape.presentationLayer() }.unwrap_or_else(|| ui.shape.clone());
        let content = unsafe { ui.content.presentationLayer() }.unwrap_or_else(|| ui.content.clone());
        let from_bounds = shown.bounds();
        let from_radius = shown.cornerRadius();
        let from_shape_alpha = shown.opacity();
        let from_alpha = content.opacity();
        let to_bounds = CGRect::new(CGPoint::ZERO, size);

        without_actions(|| {
            ui.shape.setBounds(to_bounds);
            ui.shape.setCornerRadius(radius);
            ui.shape.setOpacity(alpha);
            ui.content.setOpacity(content_alpha);
            // Content stays centered under the notch while the shape grows.
            ui.content.setPosition(CGPoint::new(size.width / 2.0, size.height));
        });

        if reduce {
            // Fade only: hold the shape still at its final size, or its last one when closing.
            let full = if alpha > 0.0 { to_bounds } else { from_bounds };
            without_actions(|| {
                ui.shape.removeAllAnimations();
                ui.content.removeAllAnimations();
                ui.shape.setBounds(full);
                ui.shape.setCornerRadius(if alpha > 0.0 { radius } else { from_radius });
                ui.content.setOpacity(if alpha > 0.0 { content_alpha } else { from_alpha });
                ui.content.setPosition(CGPoint::new(full.size.width / 2.0, full.size.height));
            });
            fade(&ui.shape, from_shape_alpha, 0.2, false);
            return;
        }

        spring(&ui.shape, "bounds", &*unsafe { NSValue::valueWithRect(from_bounds) }, time, bounce);
        spring(&ui.shape, "cornerRadius", &NSNumber::new_f64(from_radius), time, bounce);
        let from_x = NSNumber::new_f64(from_bounds.size.width / 2.0);
        let from_y = NSNumber::new_f64(from_bounds.size.height);
        spring(&ui.content, "position.x", &from_x, time, bounce);
        spring(&ui.content, "position.y", &from_y, time, bounce);
        fade(&ui.content, from_alpha, if content_alpha > 0.0 { 0.2 } else { 0.12 }, false);
        // When closing, stay solid black until the shape is back inside the notch.
        fade(&ui.shape, if alpha > 0.0 { 1.0 } else { from_shape_alpha }, time * 1.4, true);
    }

    // ---- Layers ----------------------------------------------------------------

    fn build_ui(&self) -> Ui {
        let notch = self.ivars().notch.get().size;
        let size = panel_size(notch);
        let scale = self.window().map_or(2.0, |w| w.backingScaleFactor());

        let shape = CALayer::new();
        let content = CALayer::new();
        let mut zones = [Target::AirDrop, Target::Blip].map(|t| build_zone(t, scale));

        without_actions(|| {
            shape.setAnchorPoint(CGPoint::new(0.5, 1.0));
            shape.setBounds(CGRect::new(CGPoint::ZERO, notch));
            shape.setBackgroundColor(Some(&NSColor::blackColor().CGColor()));
            shape.setCornerRadius(NOTCH_RADIUS);
            shape.setCornerCurve(unsafe { kCACornerCurveContinuous });
            shape.setMaskedCorners(
                CACornerMask::LayerMinXMinYCorner | CACornerMask::LayerMaxXMinYCorner,
            );
            shape.setMasksToBounds(true);
            shape.setOpacity(0.0);

            content.setAnchorPoint(CGPoint::new(0.5, 1.0));
            content.setBounds(CGRect::new(CGPoint::ZERO, size));
            content.setPosition(CGPoint::new(notch.width / 2.0, notch.height));
            content.setOpacity(0.0);

            let w = zone_width();
            for (i, zone) in zones.iter_mut().enumerate() {
                let x = PAD + i as CGFloat * (w + GAP);
                zone.back.setFrame(CGRect::new(CGPoint::new(x, PAD), CGSize::new(w, ZONE_H)));
                content.addSublayer(&zone.back);
            }
            shape.addSublayer(&content);
            if let Some(root) = self.layer() {
                root.addSublayer(&shape);
            }
        });
        Ui { shape, content, zones }
    }

    // ---- Tracking ----------------------------------------------------------------

    fn target_at(&self, point: NSPoint) -> Option<Target> {
        let ui = self.ivars().ui.get()?;
        let width = self.open_frame().size.width;
        let zone = &ui.zones[usize::from(point.x >= width / 2.0)];
        zone.enabled.then_some(zone.target)
    }

    fn track(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
        let target = self.target_at(info.draggingLocation());
        self.set_hot(target);
        if target.is_none() {
            return NSDragOperation::None;
        }
        let allowed = info.draggingSourceOperationMask();
        [NSDragOperation::Copy, NSDragOperation::Generic, NSDragOperation::Link]
            .into_iter()
            .find(|op| allowed.contains(*op))
            .unwrap_or(NSDragOperation::None)
    }

    fn set_hot(&self, target: Option<Target>) {
        let before = self.ivars().hot.replace(target);
        if before == target {
            return;
        }
        // Opening has its own tap, so only a move between areas gets this one.
        if before.is_some() && target.is_some() {
            self.tap(Tap::Light);
        }
        let Some(ui) = self.ivars().ui.get() else { return };
        let reduce = NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
        CATransaction::begin();
        CATransaction::setAnimationDuration(0.15);
        for zone in &ui.zones {
            let hot = target == Some(zone.target);
            zone.back.setBackgroundColor(Some(&zone_color(hot).CGColor()));
            let s = if hot && !reduce { 1.08 } else { 1.0 };
            zone.icon.setTransform(CATransform3D::new_scale(s, s, 1.0));
        }
        CATransaction::commit();
    }

    // ---- Promised files ---------------------------------------------------------------

    fn receive(&self, target: Target, promises: &[Retained<NSFilePromiseReceiver>]) -> bool {
        let Some(folder) = payload::new_inbox().and_then(|f| f.to_str().map(NSString::from_str)) else {
            return false;
        };
        let folder = NSURL::fileURLWithPath_isDirectory(&folder, true);
        // Apple asks for a background queue, so the wait never blocks the interface.
        let queue = NSOperationQueue::new();
        let view: *const NotchView = self;
        let failed = folder.clone();
        let reader = RcBlock::new(move |url: NonNull<NSURL>, error: *mut NSError| {
            let answer: &NSURL = if error.is_null() { unsafe { url.as_ref() } } else { &failed };
            // SAFETY: the view lives as long as the app, and this only messages the main thread.
            let _: () = unsafe {
                msg_send![view, performSelectorOnMainThread: sel!(promiseAnswered:), withObject: answer, waitUntilDone: false]
            };
        });
        let mut expected = 0;
        for promise in promises {
            unsafe {
                promise.receivePromisedFilesAtDestination_options_operationQueue_reader(
                    &folder,
                    &NSDictionary::new(),
                    &queue,
                    &reader,
                );
            }
            // Old-style promises may list each file type once, however many files there are.
            expected += promise.fileNames().len().max(promise.fileTypes().len()).max(1);
        }
        trace!("waiting for {expected} promised file(s)");
        let loading = Loading { target, folder, expected, answered: 0, files: Vec::new() };
        self.ivars().loading.replace(Some(loading));
        // Most files arrive at once. Photos kept in iCloud need a download first.
        self.after(0.3, sel!(showPreparing));
        self.after(180.0, sel!(giveUpLoading));
        true
    }

    fn promise_done(&self, url: &NSURL) {
        let mut slot = self.ivars().loading.borrow_mut();
        let Some(loading) = slot.as_mut() else { return };
        let path = url.path().map(|p| p.to_string()).unwrap_or_default();
        let folder = loading.folder.path().map(|p| p.to_string()).unwrap_or_default();
        if !path.contains(folder.trim_start_matches("/private")) {
            return; // A late answer for an earlier drop.
        }
        loading.answered += 1;
        if path.trim_end_matches('/').ends_with(folder.trim_end_matches('/')) {
            trace!("a promised file failed");
        } else {
            trace!("received {path}");
            loading.files.push(url.retain());
        }
        let done = loading.answered >= loading.expected;
        drop(slot);
        if done {
            self.finish_loading();
        }
    }

    fn finish_loading(&self) {
        self.cancel(sel!(showPreparing));
        self.cancel(sel!(giveUpLoading));
        let Some(loading) = self.ivars().loading.take() else { return };
        self.set_preparing(None);
        self.collapse();
        let missing = loading.expected.saturating_sub(loading.files.len());
        if loading.files.is_empty() {
            self.alert(
                "Couldn’t get the file",
                "The app you dragged from didn’t hand it over. Save it to a folder first, then drag it from there.",
            );
            return;
        }
        if missing > 0 {
            self.alert(
                "Some files are missing",
                &format!("{missing} of {} couldn’t be loaded. The rest are ready to send.", loading.expected),
            );
        }
        self.send(loading.target, &NSArray::from_retained_slice(&loading.files));
    }

    fn set_preparing(&self, target: Option<Target>) {
        let Some(ui) = self.ivars().ui.get() else { return };
        without_actions(|| {
            for zone in &ui.zones {
                let label = if target == Some(zone.target) { "Preparing…" } else { zone_label(zone.target, zone.enabled) };
                unsafe { zone.text.setString(Some(&NSString::from_str(label))) };
                zone.back.setOpacity(if target.is_some_and(|t| t != zone.target) { 0.4 } else { 1.0 });
            }
        });
    }

    // ---- Sending -------------------------------------------------------------------

    fn send(&self, target: Target, urls: &NSArray<NSURL>) {
        trace!("send to {target:?}: {:?}", urls.iter().map(|u| u.absoluteString().unwrap().to_string()).collect::<Vec<_>>());
        if cfg!(feature = "selftest") && std::env::var_os("NOTCH_DRY").is_some() {
            return;
        }
        match target {
            Target::AirDrop => {
                let name = unsafe { NSSharingServiceNameSendViaAirDrop };
                if !self.share(name, urls) {
                    self.alert(
                        "AirDrop isn’t available",
                        "Turn on Wi-Fi and Bluetooth, then drop the file again.",
                    );
                }
            }
            Target::Blip => {
                // Blip's own Services entry opens its device picker with the files.
                // Its share extension does the same job if the service is turned off.
                if !blip_service(urls) && !self.share(&NSString::from_str(BLIP_SHARE_EXTENSION), urls) {
                    self.alert(
                        "Blip didn’t accept the file",
                        "Open Blip, check that you’re signed in, then drop the file again.",
                    );
                }
            }
        }
    }

    fn share(&self, name: &NSSharingServiceName, urls: &NSArray<NSURL>) -> bool {
        let Some(service) = NSSharingService::sharingServiceNamed(name) else { return false };
        // SAFETY: NSURL is a valid sharing item.
        let items: &NSArray = unsafe { &*(urls as *const NSArray<NSURL>).cast() };
        if !unsafe { service.canPerformWithItems(Some(items)) } {
            return false;
        }
        activate(self.mtm());
        service.setDelegate(Some(ProtocolObject::from_ref(self)));
        unsafe { service.performWithItems(items) };
        self.ivars().sharing.replace(Some(service));
        true
    }

    fn sharing_done(&self) {
        self.ivars().sharing.replace(None);
        // Give focus back to the app the file came from. The panel itself can't hide.
        NSApplication::sharedApplication(self.mtm()).hide(None);
    }

    // ---- Menu and helpers -------------------------------------------------------------

    fn build_menu(&self) -> Retained<NSMenu> {
        let mtm = self.mtm();
        let menu = NSMenu::new(mtm);
        let add = |title: &str, action: Sel, target: Option<&AnyObject>| {
            let item = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(mtm),
                    &NSString::from_str(title),
                    Some(action),
                    ns_string!(""),
                )
            };
            unsafe { item.setTarget(target) };
            menu.addItem(&item);
            item
        };
        let haptics = add("Haptic feedback", sel!(toggleHaptics:), Some(self));
        if !NSUserDefaults::standardUserDefaults().boolForKey(&NSString::from_str(HAPTICS_OFF_KEY)) {
            haptics.setState(NSControlStateValueOn);
        }
        let login = add("Open at login", sel!(toggleLogin:), Some(self));
        if unsafe { SMAppService::mainAppService().status() } == SMAppServiceStatus::Enabled {
            login.setState(NSControlStateValueOn);
        }
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        add("Quit NotchSend", sel!(terminate:), None);
        menu
    }

    fn alert(&self, title: &str, text: &str) {
        let mtm = self.mtm();
        activate(mtm);
        let alert = NSAlert::new(mtm);
        alert.setMessageText(&NSString::from_str(title));
        alert.setInformativeText(&NSString::from_str(text));
        alert.runModal();
        NSApplication::sharedApplication(mtm).hide(None);
    }

    fn after(&self, delay: f64, action: Sel) {
        // SAFETY: every selector passed here is a no-argument method defined above.
        unsafe {
            let _: () = msg_send![self, performSelector: action, withObject: None::<&AnyObject>, afterDelay: delay];
        }
    }

    fn cancel(&self, action: Sel) {
        // SAFETY: matches the arguments used in `after`.
        unsafe {
            let _: () = msg_send![NSObject::class(), cancelPreviousPerformRequestsWithTarget: self, selector: action, object: None::<&AnyObject>];
        }
    }
}

fn contains(rect: NSRect, point: NSPoint) -> bool {
    (rect.origin.x..=rect.origin.x + rect.size.width).contains(&point.x)
        && (rect.origin.y..=rect.origin.y + rect.size.height).contains(&point.y)
}

fn drag_version() -> NSInteger {
    NSPasteboard::pasteboardWithName(unsafe { NSPasteboardNameDrag }).changeCount()
}

fn zone_label(target: Target, enabled: bool) -> &'static str {
    match target {
        Target::AirDrop => "AirDrop",
        Target::Blip if enabled => "Blip",
        Target::Blip => "Blip not installed",
    }
}

fn panel_size(notch: NSSize) -> CGSize {
    CGSize::new(PANEL_W.max(notch.width), notch.height + ZONE_H + PAD)
}

fn zone_width() -> CGFloat {
    (PANEL_W - 2.0 * PAD - GAP) / 2.0
}

fn zone_color(hot: bool) -> Retained<NSColor> {
    NSColor::colorWithWhite_alpha(1.0, if hot { 0.26 } else { 0.1 })
}

fn build_zone(target: Target, scale: CGFloat) -> Zone {
    let workspace = NSWorkspace::sharedWorkspace();
    // Both are the system's own artwork: AirDrop as the Share menu shows it, and Blip's app icon.
    let image = match target {
        Target::AirDrop => NSSharingService::sharingServiceNamed(unsafe { NSSharingServiceNameSendViaAirDrop })
            .map(|service| service.image()),
        Target::Blip => workspace
            .URLForApplicationWithBundleIdentifier(&NSString::from_str(BLIP_BUNDLE_ID))
            .and_then(|url| url.path())
            .map(|path| workspace.iconForFile(&path)),
    };
    let enabled = target == Target::AirDrop || image.is_some();
    let label = zone_label(target, enabled);

    let back = CALayer::new();
    let icon = CALayer::new();
    let text = CATextLayer::new();
    let w = zone_width();
    // Icon, 8 pt gap and label, centered as one group.
    let bottom = (ZONE_H - ICON - 8.0 - LABEL_H) / 2.0;

    without_actions(|| {
        back.setCornerRadius(PANEL_RADIUS - PAD);
        back.setCornerCurve(unsafe { kCACornerCurveContinuous });
        back.setBackgroundColor(Some(&zone_color(false).CGColor()));

        icon.setFrame(CGRect::new(
            CGPoint::new((w - ICON) / 2.0, bottom + LABEL_H + 8.0),
            CGSize::new(ICON, ICON),
        ));
        icon.setContentsScale(scale);
        if let Some(image) = image {
            // One bitmap at the size we draw, instead of every size in the icon file.
            let mut rect = NSRect::new(NSPoint::ZERO, NSSize::new(ICON * scale, ICON * scale));
            let bitmap = unsafe { image.CGImageForProposedRect_context_hints(&mut rect, None, None) };
            if let Some(bitmap) = bitmap {
                unsafe { icon.setContents(Some(bitmap.as_ref())) };
            }
        }

        text.setFrame(CGRect::new(CGPoint::new(0.0, bottom), CGSize::new(w, LABEL_H)));
        text.setContentsScale(scale);
        text.setAlignmentMode(unsafe { kCAAlignmentCenter });
        text.setFontSize(12.0);
        unsafe {
            let font = NSFont::systemFontOfSize_weight(12.0, NSFontWeightMedium);
            let _: () = msg_send![&text, setFont: &*font];
            text.setString(Some(&NSString::from_str(label)));
        }
        text.setForegroundColor(Some(&NSColor::whiteColor().CGColor()));
        if !enabled {
            text.setOpacity(0.6);
        }
        back.addSublayer(&icon);
        back.addSublayer(&text);
    });
    Zone { target, back, icon, text, enabled }
}

/// The notch is the gap between the two menu bar areas beside it.
fn find_notch(mtm: MainThreadMarker) -> Option<NSRect> {
    NSScreen::screens(mtm).iter().find_map(|screen| {
        let height = screen.safeAreaInsets().top;
        if height <= 0.0 {
            return None;
        }
        let frame = screen.frame();
        let left = screen.auxiliaryTopLeftArea().size.width;
        let right = screen.auxiliaryTopRightArea().size.width;
        let origin = NSPoint::new(frame.origin.x + left, frame.origin.y + frame.size.height - height);
        Some(NSRect::new(origin, NSSize::new(frame.size.width - left - right, height)))
    })
}

fn blip_service(urls: &NSArray<NSURL>) -> bool {
    let pasteboard = NSPasteboard::pasteboardWithUniqueName();
    pasteboard.clearContents();
    // SAFETY: NSURL conforms to NSPasteboardWriting.
    let items: &NSArray<ProtocolObject<dyn NSPasteboardWriting>> =
        unsafe { &*(urls as *const NSArray<NSURL>).cast() };
    let ok = pasteboard.writeObjects(items)
        && NSPerformService(&NSString::from_str(BLIP_SERVICE), Some(&pasteboard));
    let _: () = unsafe { msg_send![&pasteboard, releaseGlobally] };
    ok
}

fn activate(mtm: MainThreadMarker) {
    #[allow(deprecated)]
    NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
}

fn without_actions(work: impl FnOnce()) {
    CATransaction::begin();
    CATransaction::setDisableActions(true);
    work();
    CATransaction::commit();
}

fn spring(layer: &CALayer, key: &str, from: &AnyObject, time: f64, bounce: f64) {
    let key = NSString::from_str(key);
    let anim = CASpringAnimation::initWithPerceptualDuration_bounce(CASpringAnimation::alloc(), time, bounce);
    anim.setKeyPath(Some(&key));
    unsafe { anim.setFromValue(Some(from)) };
    anim.setDuration(anim.settlingDuration());
    layer.addAnimation_forKey(&anim, Some(&key));
}

/// Fades from `from` to the layer's current opacity. `late` holds the start value for most of it.
fn fade(layer: &CALayer, from: f32, time: f64, late: bool) {
    let key = ns_string!("opacity");
    let anim = CABasicAnimation::new();
    anim.setKeyPath(Some(key));
    unsafe { anim.setFromValue(Some(&NSNumber::new_f32(from))) };
    anim.setDuration(time);
    if late {
        let curve = CAMediaTimingFunction::functionWithControlPoints(0.9, 0.0, 1.0, 0.1);
        anim.setTimingFunction(Some(&curve));
    }
    layer.addAnimation_forKey(&anim, Some(key));
}

fn main() {
    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    // The test build shows in the Dock so that screen-control tools can find it.
    app.setActivationPolicy(if cfg!(feature = "selftest") {
        NSApplicationActivationPolicy::Regular
    } else {
        NSApplicationActivationPolicy::Accessory
    });

    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        NSRect::ZERO,
        NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
        NSBackingStoreType::Buffered,
        false,
    );
    unsafe { panel.setReleasedWhenClosed(false) };
    panel.setOpaque(false);
    panel.setBackgroundColor(Some(&NSColor::clearColor()));
    panel.setHasShadow(false);
    panel.setHidesOnDeactivate(false);
    panel.setCanHide(false);
    // Clear pixels normally let events through; the idle panel is all clear.
    panel.setIgnoresMouseEvents(false);
    panel.setLevel(NSStatusWindowLevel + 2);
    panel.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::IgnoresCycle,
    );

    let view = NotchView::new(mtm);
    view.setWantsLayer(true);
    view.registerForDraggedTypes(&payload::accepted_types());
    let tracking = unsafe {
        NSTrackingArea::initWithRect_options_owner_userInfo(
            NSTrackingArea::alloc(),
            NSRect::ZERO,
            NSTrackingAreaOptions::MouseEnteredAndExited
                | NSTrackingAreaOptions::ActiveAlways
                | NSTrackingAreaOptions::InVisibleRect,
            Some(&view),
            None,
        )
    };
    view.addTrackingArea(&tracking);
    view.ivars().drag_seen.set(drag_version());
    panel.setContentView(Some(&view));
    view.place_on_notch();

    unsafe {
        NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
            &view,
            sel!(screensChanged:),
            Some(NSApplicationDidChangeScreenParametersNotification),
            None,
        );
    }
    let watcher = view.clone();
    let handler = RcBlock::new(move |event: NonNull<NSEvent>| {
        if unsafe { event.as_ref() }.r#type() == NSEventType::LeftMouseUp {
            watcher.drag_finished();
        } else {
            watcher.drag_moved();
        }
    });
    // Mouse events need no Accessibility permission. Kept for the life of the app.
    let _monitor = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(
        NSEventMask::LeftMouseDragged | NSEventMask::LeftMouseUp,
        &handler,
    );
    #[cfg(feature = "selftest")]
    if let Ok(dir) = std::env::var("NOTCH_RECORD") {
        selftest::record(&view, &dir);
    }
    #[cfg(feature = "selftest")]
    if std::env::var_os("NOTCH_FILE").is_some() {
        selftest::run(&view);
    }
    app.run();
}
