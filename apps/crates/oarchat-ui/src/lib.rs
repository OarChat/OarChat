pub mod avatar;
pub mod chrome;
pub mod color;
pub mod controls;
pub mod dialog;
pub mod fonts;
pub mod icons;
#[cfg(feature = "shader")]
pub mod liquid_glass;
pub mod motion;
pub mod scroll;
pub mod settings_row;
pub mod sheet_menu;
pub mod toast;
pub mod viewport_profile;
pub mod zoomable_viewport;

pub use avatar::{
    MAX_AVATAR_DATA_URI_LEN, MAX_SAFE_RASTER_DATA_URI_LEN, avatar_stack_pill, bundled_avatar_uri,
    detect_safe_raster_image_mime, is_safe_raster_data_uri, is_safe_raster_data_uri_with_limit,
    mobile_avatar_stack, mobile_avatar_stack_views, preset_avatar_svg_view,
    resolve_avatar_shared_src, resolve_avatar_src, tide_avatar, tide_avatar_shared,
    tide_avatar_shared_recoverable, tide_avatar_status, tide_avatar_status_recoverable,
};
pub use chrome::{ChromeBrightness, windows_caption_buttons};
pub use color::{TideAdaptivePalette, adaptive, to_nsh_color};
pub use controls::{
    OarChatButtonVariant, TextSignal, oarchat_action_button, oarchat_badge, oarchat_button,
    oarchat_filter_chip, oarchat_input, oarchat_search_input, oarchat_switch,
    oarchat_switch_visual, oarchat_textarea, oarchat_tooltip, ui_card, ui_col, ui_divider,
    ui_eyebrow, ui_heading, ui_icon_btn, ui_pressable, ui_row, ui_txt,
};
pub use dialog::{
    ContextMenuAction, OarChatDialogBannerTone, OarChatDialogIconTone, oarchat_confirm_dialog,
    oarchat_dialog, oarchat_dialog_banner, oarchat_dialog_dismissible, oarchat_dialog_esc_hint,
    oarchat_dialog_field, oarchat_icon_badge, oarchat_modal_sheet, oarchat_rich_dialog,
    oarchat_rich_dialog_reactive,
};
pub use fonts::register_oarchat_fonts;
pub use icons::{
    TideIcon, google_brand_mark, oarchat_brand_mark, oarchat_dashed_ring, oarchat_loading_spinner,
    oarchat_progress_ring, tide_icon,
};
#[cfg(feature = "shader")]
pub use liquid_glass::oarchat_liquid_glass;
pub use motion::{
    PopoverAnimGuard, ease_out_cubic, ease_out_quint, enter_bar_up, enter_command_palette,
    enter_dialog, enter_floating_pill, enter_hover_bar, enter_left_drawer, enter_lightbox_content,
    enter_modal_sheet, enter_popover, enter_right_drawer, enter_surface_fade, enter_toast,
    fade_backdrop, motion_reduced, skeleton_pulse, spring_control, spring_sheet,
};
pub use scroll::{
    K_COMPACT_VERTICAL_FADE_PT, K_DESKTOP_WHEEL_LINE_HEIGHT, K_VERTICAL_FEED_FADE_PT,
    OarChatScrollExt, bottom_scrollbar_inset, vertical_feed_fade,
};
pub use settings_row::{settings_row, settings_section};
pub use sheet_menu::{
    BottomSheetSpec, ContextMenuGroup, ContextMenuHeader, ContextMenuQuickBtn, ContextMenuRow,
    ContextMenuSpec, ContextMenuSurface, SheetBadgeTone, SheetHeader, SheetQuickTile, SheetRow,
    SheetSurfaceTone, format_shortcut_badge, oarchat_bottom_sheet_overlay,
    oarchat_bottom_sheet_panel, oarchat_context_menu_card, oarchat_sheet_inset_card,
    oarchat_sheet_inset_divider, oarchat_sheet_row_view,
};
pub use toast::{tide_toast_reactive, tide_toast_reactive_for_viewport, tide_toast_view};
pub use viewport_profile::{
    FoldGeometry, FoldPosture, FoldPostureKind, K_COMPACT_OVERLAY_BREAKPOINT,
    K_COMPACT_SHELL_BREAKPOINT, K_DESKTOP_COMPACT_FALLBACK_WIDTH, K_DESKTOP_MIN_WINDOW_HEIGHT,
    K_DESKTOP_MIN_WINDOW_WIDTH, K_DESKTOP_SIDEBAR_DRAWER_BREAKPOINT, K_DESKTOP_TOP_BAR_HEIGHT,
    K_EXPANDED_SHELL_BREAKPOINT, K_FOLDABLE_DUAL_PANE_BREAKPOINT, K_MOBILE_SHELL_BREAKPOINT,
    K_MOBILE_TOP_BAR_HEIGHT, K_PHONE_LANDSCAPE_MAX_HEIGHT, K_THREE_PANE_BREAKPOINT, ShellSizeClass,
    VerticalBarSide, ViewportProfile, WindowChromeInsets, WindowControlsSide,
};
pub use zoomable_viewport::{
    GALLERY_SLIDE_GAP, GallerySwipeAxis, GallerySwipeRelease, GallerySwipeState, ZoomViewportState,
};
