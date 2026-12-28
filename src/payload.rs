//! Turns whatever was dragged into URLs that AirDrop and Blip can send.

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use objc2::ClassType;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2_app_kit::*;
use objc2_foundation::*;

pub type Urls = Retained<NSArray<NSURL>>;

pub enum Payload {
    /// Files on disk, or a web link.
    Ready(Urls),
    /// Photos, Mail and browsers write the file only after the drop.
    Promised(Vec<Retained<NSFilePromiseReceiver>>),
}

/// Image formats worth passing on untouched. Anything else is converted to PNG.
const IMAGES: [(&str, &str); 4] = [
    ("public.heic", "heic"),
    ("public.jpeg", "jpg"),
    ("com.compuserve.gif", "gif"),
    ("public.png", "png"),
];

pub fn accepted_types() -> Retained<NSArray<NSString>> {
    let mut types = NSFilePromiseReceiver::readableDraggedTypes().to_vec();
    types.extend(IMAGES.iter().map(|(uti, _)| NSString::from_str(uti)));
    unsafe {
        types.extend(
            [NSPasteboardTypeFileURL, NSPasteboardTypeURL, NSPasteboardTypeTIFF, NSPasteboardTypeString]
                .map(|t| t.copy()),
        );
    }
    NSArray::from_retained_slice(&types)
}

/// Best version first: real files, promised files, image data, links, text.
pub fn read(pasteboard: &NSPasteboard) -> Option<Payload> {
    if let Some(urls) = read_urls(pasteboard, true) {
        return Some(Payload::Ready(urls));
    }
    let promises: Vec<Retained<NSFilePromiseReceiver>> =
        read_objects(pasteboard, NSFilePromiseReceiver::class(), None)
            // SAFETY: only NSFilePromiseReceiver was requested.
            .map(|a| a.iter().map(|o| unsafe { Retained::cast_unchecked(o) }).collect())
            .unwrap_or_default();
    if !promises.is_empty() {
        return Some(Payload::Promised(promises));
    }
    if let Some((data, extension)) = read_image(pasteboard) {
        return save(&format!("Image.{extension}"), &data.to_vec());
    }
    if let Some(urls) = read_urls(pasteboard, false) {
        return Some(Payload::Ready(urls));
    }
    let text = pasteboard.stringForType(unsafe { NSPasteboardTypeString })?.to_string();
    if text.trim().is_empty() { None } else { save("Text.txt", text.as_bytes()) }
}

fn read_objects(
    pasteboard: &NSPasteboard,
    class: &'static AnyClass,
    options: Option<&NSDictionary<NSPasteboardReadingOptionKey, AnyObject>>,
) -> Option<Retained<NSArray>> {
    unsafe { pasteboard.readObjectsForClasses_options(&NSArray::from_slice(&[class]), options) }
}

fn read_urls(pasteboard: &NSPasteboard, files_only: bool) -> Option<Urls> {
    let flag = NSNumber::new_bool(files_only);
    let options = NSDictionary::<NSPasteboardReadingOptionKey, AnyObject>::from_slices(
        &[unsafe { NSPasteboardURLReadingFileURLsOnlyKey }],
        &[flag.as_ref()],
    );
    let urls = read_objects(pasteboard, NSURL::class(), Some(&options))?;
    // SAFETY: only NSURL was requested.
    let urls: Urls = unsafe { Retained::cast_unchecked(urls) };
    // Finder hands over file ID links (file:///.file/id=...). Other apps expect real paths.
    let urls: Vec<Retained<NSURL>> = urls.iter().map(|u| u.filePathURL().unwrap_or(u)).collect();
    (!urls.is_empty()).then(|| NSArray::from_retained_slice(&urls))
}

fn read_image(pasteboard: &NSPasteboard) -> Option<(Retained<NSData>, &'static str)> {
    for (uti, extension) in IMAGES {
        if let Some(data) = pasteboard.dataForType(&NSString::from_str(uti)) {
            return Some((data, extension));
        }
    }
    let tiff = pasteboard.dataForType(unsafe { NSPasteboardTypeTIFF })?;
    let bitmap = NSBitmapImageRep::imageRepWithData(&tiff)?;
    let png = unsafe {
        bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }?;
    Some((png, "png"))
}

fn save(name: &str, bytes: &[u8]) -> Option<Payload> {
    let path = new_inbox()?.join(name);
    fs::write(&path, bytes).ok()?;
    let url = NSURL::fileURLWithPath(&NSString::from_str(path.to_str()?));
    Some(Payload::Ready(NSArray::from_retained_slice(&[url])))
}

/// A fresh folder in the user's private temp folder for one drop.
pub fn new_inbox() -> Option<PathBuf> {
    let root = inbox_root();
    clean(&root);
    let id = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_nanos();
    let folder = root.join(id.to_string());
    fs::create_dir_all(&folder).ok()?;
    Some(folder)
}

fn inbox_root() -> PathBuf {
    std::env::temp_dir().join("io.github.justaido.notchsend")
}

/// Sending happens in other apps, so copies are kept for a day rather than deleted at once.
fn clean(root: &PathBuf) {
    let Ok(entries) = fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|age| age > Duration::from_secs(86_400)));
        if old {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}
