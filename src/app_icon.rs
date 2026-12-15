// objc 0.2's macros use the obsolete `cargo-clippy` cfg internally.
#![allow(unexpected_cfgs)]

use objc::{class, msg_send, runtime::Object, sel, sel_impl};

const ICON: &[u8] = include_bytes!("../assets/app/macos/AppIcon.icns");

pub fn set() {
    // GPUI invokes the application callback on the main thread, as AppKit requires.
    // NSData copies the embedded bytes and NSImage retains its own image data.
    unsafe {
        let data: *mut Object =
            msg_send![class!(NSData), dataWithBytes: ICON.as_ptr() length: ICON.len()];
        let image: *mut Object = msg_send![class!(NSImage), alloc];
        let image: *mut Object = msg_send![image, initWithData: data];
        if image.is_null() {
            eprintln!("Could not load the application icon");
            return;
        }
        let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        let _: () = msg_send![app, setApplicationIconImage: image];
        let _: () = msg_send![image, release];
    }
}
