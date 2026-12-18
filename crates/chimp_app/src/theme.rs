//! JetBrains New UI (IntelliJ / Rider Islands Dark) theme & color tokens.

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, Hsla, Rgba, px, rgb};

/// Deep editor canvas (`#1E1F22`).
pub const BG_EDITOR: u32 = 0x1E_1F_22;
/// Main chrome: header bar, tool window rails, sidebar background, status bar (`#2B2D30`).
pub const BG_CHROME: u32 = 0x2B_2D_30;
/// Slightly recessed card / nested container surface (`#232528`).
pub const BG_CARD: u32 = 0x23_25_28;
/// Control / secondary button / pill background (`#393B40`).
pub const BG_CONTROL: u32 = 0x39_3B_40;
/// Control hover background (`#43454A`).
pub const BG_HOVER: u32 = 0x43_45_4A;
/// Active selection / active rail pill (`#2E436E`).
pub const BG_SELECTION: u32 = 0x2E_43_6E;
/// Subtle divider between chrome regions (`#1E1F22`).
pub const BORDER_DARK: u32 = 0x1E_1F_22;
/// Hairline border around cards & sections (`#393B40`).
pub const BORDER_SUBTLE: u32 = 0x39_3B_40;
/// Control / input border (`#4E5157`).
pub const BORDER_CONTROL: u32 = 0x4E_51_57;

/// JetBrains Blue primary accent (`#3574F0`).
pub const ACCENT_BLUE: u32 = 0x35_74_F0;
/// JetBrains Blue hover (`#4682FA`).
pub const ACCENT_BLUE_HOVER: u32 = 0x46_82_FA;
/// JetBrains Run/Build/Pass Green (`#57965C`).
pub const ACCENT_GREEN: u32 = 0x57_96_5C;
/// JetBrains AI Assistant Violet (`#A78BFA`).
pub const ACCENT_AI: u32 = 0xA7_8B_FA;
/// JetBrains Warning/Modified Amber (`#E0A44B`).
pub const ACCENT_AMBER: u32 = 0xE0_A4_4B;
/// Warning yellow alias (`#E0A44B`).
pub const ACCENT_YELLOW: u32 = ACCENT_AMBER;
/// JetBrains Error/Stop Red (`#DB5C5C`).
pub const ACCENT_RED: u32 = 0xDB_5C_5C;
/// JetBrains Danger button fill (`#C94F4F`).
pub const ACCENT_RED_BG: u32 = 0xC9_4F_4F;

/// Subtle callout surface tints (paired with a 3px left accent stripe).
pub const BG_INFO_TINT: u32 = 0x22_29_38;
/// Subtle warning callout tint (`#322A1B`).
pub const BG_WARN_TINT: u32 = 0x32_2A_1B;
/// Subtle error/conflict callout tint (`#352023`).
pub const BG_ERROR_TINT: u32 = 0x35_20_23;

/// Primary bright heading text (`#DFE1E5`).
pub const TEXT_BRIGHT: u32 = 0xDF_E1_E5;
/// Standard body text (`#BCBEC4`).
pub const TEXT_PRIMARY: u32 = 0xBC_BE_C4;
/// Secondary / metadata text (`#868A91`).
pub const TEXT_MUTED: u32 = 0x86_8A_91;
/// Subtle shortcut hints (`#6F737A`).
pub const TEXT_SUBTLE: u32 = 0x6F_73_7A;

fn c(hex: u32) -> Hsla {
    Hsla::from(Rgba::from(rgb(hex)))
}

/// Applies the JetBrains New UI Dark palette globally to `gpui-component` and `gpui-base`.
pub fn apply_jetbrains_dark(cx: &mut App) {
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |theme| {
        theme.radius = px(4.);
        theme.radius_lg = px(6.);
        theme.font_size = px(13.);
        theme.mono_font_size = px(13.);

        let colors = &mut theme.colors;
        colors.background = c(BG_EDITOR);
        colors.foreground = c(TEXT_PRIMARY);
        colors.border = c(BORDER_SUBTLE);
        colors.drag_border = c(ACCENT_BLUE);
        colors.ring = c(ACCENT_BLUE);

        colors.title_bar = c(BG_CHROME);
        colors.title_bar_border = c(BORDER_DARK);
        colors.status_bar = c(BG_CHROME);
        colors.status_bar_border = c(BORDER_DARK);

        colors.sidebar = c(BG_CHROME);
        colors.sidebar_border = c(BORDER_DARK);
        colors.sidebar_foreground = c(TEXT_PRIMARY);
        colors.sidebar_accent = c(BG_SELECTION);
        colors.sidebar_accent_foreground = c(TEXT_BRIGHT);
        colors.sidebar_primary = c(ACCENT_BLUE);
        colors.sidebar_primary_foreground = c(0xFF_FF_FF);

        colors.tab_bar = c(BG_CHROME);
        colors.tab = c(BG_CHROME);
        colors.tab_foreground = c(TEXT_MUTED);
        colors.tab_active = c(BG_EDITOR);
        colors.tab_active_foreground = c(TEXT_BRIGHT);

        colors.list = c(BG_CHROME);
        colors.list_even = c(BG_CHROME);
        colors.list_head = c(BG_CHROME);
        colors.list_hover = c(BG_CONTROL);
        colors.list_active = c(BG_SELECTION);
        colors.list_active_border = c(ACCENT_BLUE);
        colors.list_highlight_foreground = c(ACCENT_BLUE_HOVER);

        colors.popover = c(BG_CHROME);
        colors.popover_foreground = c(TEXT_PRIMARY);
        colors.muted = c(BG_CARD);
        colors.muted_foreground = c(TEXT_MUTED);
        colors.accent = c(BG_CONTROL);
        colors.accent_foreground = c(TEXT_BRIGHT);
        colors.selection = c(BG_SELECTION);

        colors.input = c(BORDER_CONTROL);
        colors.caret = c(TEXT_BRIGHT);

        colors.primary = c(ACCENT_BLUE);
        colors.primary_hover = c(ACCENT_BLUE_HOVER);
        colors.primary_active = c(0x2D_63_CF);
        colors.primary_foreground = c(0xFF_FF_FF);

        colors.secondary = c(BG_CONTROL);
        colors.secondary_hover = c(BG_HOVER);
        colors.secondary_active = c(BORDER_CONTROL);
        colors.secondary_foreground = c(TEXT_BRIGHT);

        colors.button = c(BG_CONTROL);
        colors.button_hover = c(BG_HOVER);
        colors.button_active = c(BORDER_CONTROL);
        colors.button_foreground = c(TEXT_BRIGHT);

        colors.danger = c(ACCENT_RED_BG);
        colors.danger_hover = c(ACCENT_RED);
        colors.danger_foreground = c(0xFF_FF_FF);
        colors.success = c(ACCENT_GREEN);
        colors.success_foreground = c(0xFF_FF_FF);
        colors.warning = c(ACCENT_AMBER);
        colors.warning_foreground = c(BG_EDITOR);
        colors.info = c(ACCENT_BLUE);
        colors.info_foreground = c(0xFF_FF_FF);

        colors.scrollbar = c(BG_EDITOR);
        colors.scrollbar_thumb = c(0x4E_51_57);
        colors.scrollbar_thumb_hover = c(0x6B_6F_77);
    });
}
