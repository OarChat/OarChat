use nsh_core::prelude::{register_font, spawn};
use std::sync::atomic::{AtomicBool, Ordering};

static FONTS_REGISTERED: AtomicBool = AtomicBool::new(false);

pub fn register_oarchat_fonts() {
    if FONTS_REGISTERED.swap(true, Ordering::SeqCst) {
        return;
    }
    for bytes in [
        include_bytes!("../assets/fonts/Inter-Variable.ttf").as_slice(),
        include_bytes!("../assets/fonts/IBMPlexMono-Regular.ttf").as_slice(),
        include_bytes!("../assets/fonts/IBMPlexMono-Medium.ttf").as_slice(),
        include_bytes!("../assets/fonts/IBMPlexMono-SemiBold.ttf").as_slice(),
    ] {
        spawn(async move {
            let _ = register_font(bytes.to_vec()).await;
        });
    }
}
