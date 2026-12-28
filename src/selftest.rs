//! `NOTCH_TARGET=airdrop|blip NOTCH_FILE=... NOTCH_OUT=dir` drives a fake drag through the
//! real drag handlers, saves pictures of the layers and prints the window frames.
use super::*;
use objc2_core_graphics::*;

struct Fake {
    at: Cell<NSPoint>,
    pasteboard: Retained<NSPasteboard>,
}

define_class!(
    // SAFETY: plain NSObject subclass without Drop.
    #[unsafe(super(NSObject))]
    #[name = "NotchSendFakeDrag"]
    #[ivars = Fake]
    struct FakeDrag;

    impl FakeDrag {
        #[unsafe(method(draggingLocation))]
        fn location(&self) -> NSPoint {
            self.ivars().at.get()
        }
        #[unsafe(method(draggingSourceOperationMask))]
        fn mask(&self) -> NSDragOperation {
            NSDragOperation::Copy | NSDragOperation::Move
        }
        #[unsafe(method_id(draggingPasteboard))]
        fn pasteboard(&self) -> Retained<NSPasteboard> {
            self.ivars().pasteboard.clone()
        }
    }
);

fn wait(seconds: f64) {
    NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(seconds));
}

fn picture(view: &NotchView, name: &str) {
    let Some(root) = view.layer() else { return };
    let size = view.bounds().size;
    let (w, h) = ((size.width * 2.0) as usize, (size.height * 2.0) as usize);
    let space = CGColorSpace::new_device_rgb();
    let ctx = unsafe {
        CGBitmapContextCreate(std::ptr::null_mut(), w, h, 8, 0, space.as_deref(), CGImageAlphaInfo::PremultipliedLast.0)
    }
    .expect("context");
    CGContext::scale_ctm(Some(&ctx), 2.0, 2.0);
    let shown = unsafe { root.presentationLayer() }.unwrap_or(root);
    shown.renderInContext(&ctx);
    let mut image = CGBitmapContextCreateImage(Some(&ctx)).expect("image");
    // Prefer what WindowServer really shows, when macOS lets us read our own window.
    #[allow(deprecated)]
    let real = CGWindowListCreateImage(
        unsafe { CGRectNull },
        CGWindowListOption::OptionIncludingWindow,
        view.window().unwrap().windowNumber() as u32,
        CGWindowImageOption::BoundsIgnoreFraming,
    );
    println!("{name}: on-screen capture {}", real.is_some());
    if let Some(real) = real { image = real; }
    let rep = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &image);
    let png = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) };
    let dir = std::env::var("NOTCH_OUT").expect("NOTCH_OUT");
    png.expect("png").writeToFile_atomically(&NSString::from_str(&format!("{dir}/{name}.png")), true);
    println!("{name}: window {:?}", view.window().unwrap().frame());
}

define_class!(
    // SAFETY: plain NSObject subclass without Drop.
    #[unsafe(super(NSObject))]
    #[name = "NotchSendPromiser"]
    struct Promiser;

    unsafe impl NSObjectProtocol for Promiser {}

    unsafe impl NSFilePromiseProviderDelegate for Promiser {
        #[unsafe(method_id(filePromiseProvider:fileNameForType:))]
        fn name(&self, _p: &NSFilePromiseProvider, _t: &NSString) -> Retained<NSString> {
            NSString::from_str("promised.txt")
        }
        #[unsafe(method(filePromiseProvider:writePromiseToURL:completionHandler:))]
        fn write(&self, _p: &NSFilePromiseProvider, url: &NSURL, done: &block2::DynBlock<dyn Fn(*mut NSError)>) {
            std::thread::sleep(std::time::Duration::from_millis(900));
            std::fs::write(url.path().unwrap().to_string(), "promised").unwrap();
            done.call((std::ptr::null_mut(),));
        }
        #[unsafe(method_id(operationQueueForFilePromiseProvider:))]
        fn queue(&self, _p: &NSFilePromiseProvider) -> Retained<NSOperationQueue> {
            NSOperationQueue::new()
        }
    }
);

/// Drops one of each kind of content. Run with NOTCH_DRY=1 so nothing opens.
fn kinds(view: &NotchView, target_x: f64) {
    let promiser: Retained<Promiser> = unsafe { msg_send![Promiser::alloc(), init] };
    let provider = NSFilePromiseProvider::initWithFileType_delegate(
        NSFilePromiseProvider::alloc(),
        ns_string!("public.plain-text"),
        ProtocolObject::from_ref(&*promiser),
    );
    let link = NSURL::URLWithString(ns_string!("https://example.com/page")).unwrap();
    let text = NSString::from_str("Сәлем, notch");
    let image = NSImage::imageNamed(ns_string!("NSCaution")).unwrap();
    let all: [(&str, Retained<ProtocolObject<dyn NSPasteboardWriting>>); 4] = [
        ("link", ProtocolObject::from_retained(link)),
        ("text", ProtocolObject::from_retained(text)),
        ("image", ProtocolObject::from_retained(image)),
        ("promise", ProtocolObject::from_retained(provider)),
    ];
    for (name, item) in all {
        println!("-- {name}");
        // Promises are only honoured on the real drag pasteboard.
        let pasteboard = if name == "promise" {
            NSPasteboard::pasteboardWithName(unsafe { NSPasteboardNameDrag })
        } else {
            NSPasteboard::pasteboardWithUniqueName()
        };
        pasteboard.clearContents();
        pasteboard.writeObjects(&NSArray::from_retained_slice(&[item]));
        let fake = FakeDrag::alloc().set_ivars(Fake { at: Cell::new(NSPoint::new(target_x, 50.0)), pasteboard });
        let fake: Retained<FakeDrag> = unsafe { msg_send![super(fake), init] };
        unsafe {
            let _: NSDragOperation = msg_send![view, draggingEntered: &*fake];
            let ok: bool = msg_send![view, performDragOperation: &*fake];
            let _: () = msg_send![view, draggingEnded: &*fake];
            println!("accepted {ok}");
        }
        wait(0.6);
        if name == "promise" {
            picture(view, "7-preparing");
        }
        wait(1.2);
    }
}

/// Records the panel through one whole drag for the README. Frame names hold the time,
/// the pointer position (points from the top center of the screen) and whether a file is held.
pub fn record(view: &NotchView, dir: &str) {
    const FPS: f64 = 50.0;
    // Time, x, y from the top center.
    let path = [
        (0.0, 30.0, 215.0), (0.35, 30.0, 215.0), (0.95, -60.0, 82.0), (1.65, -72.0, 86.0),
        (2.1, 78.0, 86.0), (2.9, 80.0, 88.0), (3.9, 80.0, 88.0),
    ];
    let pasteboard = NSPasteboard::pasteboardWithUniqueName();
    pasteboard.clearContents();
    let url = NSURL::fileURLWithPath(ns_string!("/etc/hosts"));
    pasteboard.writeObjects(&NSArray::from_slice(&[ProtocolObject::from_ref(&*url)]));
    let fake = FakeDrag::alloc().set_ivars(Fake { at: Cell::new(NSPoint::ZERO), pasteboard });
    let fake: Retained<FakeDrag> = unsafe { msg_send![super(fake), init] };
    wait(0.5);

    let start = std::time::Instant::now();
    let (mut inside, mut dropped) = (false, false);
    let mut frames = Vec::new();
    for i in 0..(3.9 * FPS) as usize {
        let due = i as f64 / FPS - start.elapsed().as_secs_f64();
        if due > 0.0 {
            wait(due);
        }
        let t = start.elapsed().as_secs_f64();
        let k = path.windows(2).position(|p| t <= p[1].0).unwrap_or(path.len() - 2);
        let (a, b) = (path[k], path[k + 1]);
        let u = ((t - a.0) / (b.0 - a.0)).clamp(0.0, 1.0);
        let u = u * u * (3.0 - 2.0 * u);
        let (x, y) = (a.1 + (b.1 - a.1) * u, a.2 + (b.2 - a.2) * u);
        fake.ivars().at.set(NSPoint::new(160.0 + x, 138.0 - y));
        unsafe {
            if !inside && y < 100.0 {
                inside = true;
                let _: NSDragOperation = msg_send![view, draggingEntered: &*fake];
            } else if inside && !dropped && t < 2.75 {
                let _: NSDragOperation = msg_send![view, draggingUpdated: &*fake];
            } else if !dropped && t >= 2.75 {
                dropped = true;
                let _: bool = msg_send![view, performDragOperation: &*fake];
                let _: () = msg_send![view, draggingEnded: &*fake];
            }
        }
        #[allow(deprecated)]
        let shot = CGWindowListCreateImage(
            unsafe { CGRectNull },
            CGWindowListOption::OptionIncludingWindow,
            view.window().unwrap().windowNumber() as u32,
            CGWindowImageOption::BoundsIgnoreFraming,
        );
        frames.push((t, x, y, !dropped, shot));
    }
    for (i, (t, x, y, held, shot)) in frames.into_iter().enumerate() {
        let Some(shot) = shot else { continue };
        let rep = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &shot);
        let png = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) };
        let name = format!("{dir}/{i:04}_{t:.3}_{x:.1}_{y:.1}_{}.png", held as u8);
        png.expect("png").writeToFile_atomically(&NSString::from_str(&name), true);
    }
    std::process::exit(0);
}

pub fn run(view: &NotchView) {
    let file = std::env::var("NOTCH_FILE").expect("NOTCH_FILE");
    let target = std::env::var("NOTCH_TARGET").unwrap_or_default();
    let pasteboard = NSPasteboard::pasteboardWithUniqueName();
    pasteboard.clearContents();
    let url = NSURL::fileURLWithPath(&NSString::from_str(&file));
    pasteboard.writeObjects(&NSArray::from_slice(&[ProtocolObject::from_ref(&*url)]));
    let fake = FakeDrag::alloc().set_ivars(Fake { at: Cell::new(NSPoint::new(110.0, 20.0)), pasteboard });
    let fake: Retained<FakeDrag> = unsafe { msg_send![super(fake), init] };

    wait(0.5);
    picture(view, "0-idle");
    let op: NSDragOperation = unsafe { msg_send![view, draggingEntered: &*fake] };
    println!("entered: {op:?}");
    wait(0.09);
    picture(view, "1-opening");
    wait(0.8);
    fake.ivars().at.set(NSPoint::new(80.0, 50.0));
    let _: NSDragOperation = unsafe { msg_send![view, draggingUpdated: &*fake] };
    wait(0.4);
    picture(view, "2-airdrop");
    fake.ivars().at.set(NSPoint::new(240.0, 50.0));
    let _: NSDragOperation = unsafe { msg_send![view, draggingUpdated: &*fake] };
    wait(0.4);
    picture(view, "3-blip");
    // Leave, come back halfway through closing, then leave for good.
    unsafe {
        let _: () = msg_send![view, draggingExited: &*fake];
        wait(0.1);
        picture(view, "4-closing");
        let _: NSDragOperation = msg_send![view, draggingEntered: &*fake];
        wait(0.9);
        picture(view, "5-reopened");
        let _: () = msg_send![view, draggingExited: &*fake];
        wait(0.9);
        picture(view, "6-closed");
    }
    if std::env::var_os("NOTCH_DRY").is_some() {
        kinds(view, 80.0);
    }
    if target.is_empty() {
        std::process::exit(0);
    }
    let _: NSDragOperation = unsafe { msg_send![view, draggingEntered: &*fake] };
    wait(0.5);
    fake.ivars().at.set(NSPoint::new(if target == "blip" { 240.0 } else { 80.0 }, 50.0));
    let ok: bool = unsafe { msg_send![view, performDragOperation: &*fake] };
    let _: () = unsafe { msg_send![view, draggingEnded: &*fake] };
    println!("dropped on {target}: accepted {ok}");
    wait(5.0);
    let app = NSApplication::sharedApplication(view.mtm());
    for window in app.windows().iter() {
        let id = window.windowNumber() as u32;
        println!("window {id} {} visible {} {:?} title {:?}", window.class().name().to_string_lossy(), window.isVisible(), window.frame().size, window.title().to_string());
        #[allow(deprecated)]
        let shot = CGWindowListCreateImage(unsafe { CGRectNull }, CGWindowListOption::OptionIncludingWindow, id, CGWindowImageOption::BoundsIgnoreFraming);
        if let (true, Some(shot)) = (window.isVisible(), shot) {
            let rep = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &shot);
            let png = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) };
            let dir = std::env::var("NOTCH_OUT").unwrap();
            png.unwrap().writeToFile_atomically(&NSString::from_str(&format!("{dir}/win-{id}.png")), true);
        }
    }
}
