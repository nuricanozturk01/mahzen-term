//! Adjustments to native windows that the UI toolkit does not make.

use raw_window_handle::RawWindowHandle;

/// Whether every frame repaints the whole window. The software renderer repaints only what changed where it gets its
/// last picture back, which macOS does not do.
pub fn repaints_whole_frames() -> bool {
    crate::is_macos()
}

/// Let the window take the pictures the software renderer hands it as they are.
///
/// On macOS a window has the colour space of its display, and every frame is converted to it on the CPU: about half of
/// the cost of a frame. A window in sRGB leaves that to the window server, which does it on the GPU. Call it on the
/// main thread; elsewhere, and on other systems, it does nothing.
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
pub fn skip_colour_conversion(handle: RawWindowHandle) {
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send, MainThreadMarker};

    let RawWindowHandle::AppKit(handle) = handle else {
        return;
    };
    if MainThreadMarker::new().is_none() {
        return;
    }
    // SAFETY: an AppKit handle holds a valid `NSView`, borrowed only during this call, and this is the main thread, as
    // AppKit wants. The selectors and their types are those of `NSView.window`, `NSColorSpace.sRGBColorSpace` and
    // `NSWindow.colorSpace`.
    unsafe {
        let view: &AnyObject = handle.ns_view.cast().as_ref();
        let window: Option<Retained<AnyObject>> = msg_send![view, window];
        let space: Option<Retained<AnyObject>> = msg_send![class!(NSColorSpace), sRGBColorSpace];
        if let (Some(window), Some(space)) = (window, space) {
            let _: () = msg_send![&*window, setColorSpace: &*space];
        }
    }
}

/// Only macOS converts the colours of every frame.
#[cfg(not(target_os = "macos"))]
pub fn skip_colour_conversion(_handle: RawWindowHandle) {}
