use gpui::{Hsla, hsla, rgb};
use theme::{Appearance, SyntaxPalette, Theme};

pub struct ThemeDef {
    pub name: &'static str,
    pub appearance: Appearance,
    pub build: fn() -> Theme,
}

pub fn all() -> &'static [ThemeDef] {
    &ALL
}

static ALL: [ThemeDef; 29] = [
    ThemeDef { name: "DBDelve Black", appearance: Appearance::Dark, build: dbdelve_black },
    ThemeDef { name: "DBDelve Dark", appearance: Appearance::Dark, build: dbdelve_dark },
    ThemeDef { name: "DBDelve Dark Glass", appearance: Appearance::Dark, build: dbdelve_dark_glass },
    ThemeDef { name: "Gruvbox Dark", appearance: Appearance::Dark, build: gruvbox_dark },
    ThemeDef { name: "Gruvbox Dark Glass", appearance: Appearance::Dark, build: gruvbox_dark_glass },
    ThemeDef { name: "Catppuccin Mocha", appearance: Appearance::Dark, build: catppuccin_mocha },
    ThemeDef { name: "Catppuccin Mocha Glass", appearance: Appearance::Dark, build: catppuccin_mocha_glass },
    ThemeDef { name: "GitHub Dark", appearance: Appearance::Dark, build: github_dark },
    ThemeDef { name: "GitHub Dark Glass", appearance: Appearance::Dark, build: github_dark_glass },
    ThemeDef { name: "Tokyo Night", appearance: Appearance::Dark, build: tokyo_night },
    ThemeDef { name: "Tokyo Night Glass", appearance: Appearance::Dark, build: tokyo_night_glass },
    ThemeDef { name: "Dracula", appearance: Appearance::Dark, build: dracula },
    ThemeDef { name: "Dracula Glass", appearance: Appearance::Dark, build: dracula_glass },
    ThemeDef { name: "One Dark", appearance: Appearance::Dark, build: one_dark },
    ThemeDef { name: "One Dark Glass", appearance: Appearance::Dark, build: one_dark_glass },
    ThemeDef { name: "DBDelve Light", appearance: Appearance::Light, build: dbdelve_light },
    ThemeDef { name: "DBDelve Light Glass", appearance: Appearance::Light, build: dbdelve_light_glass },
    ThemeDef { name: "Gruvbox Light", appearance: Appearance::Light, build: gruvbox_light },
    ThemeDef { name: "Gruvbox Light Glass", appearance: Appearance::Light, build: gruvbox_light_glass },
    ThemeDef { name: "Catppuccin Latte", appearance: Appearance::Light, build: catppuccin_latte },
    ThemeDef { name: "Catppuccin Latte Glass", appearance: Appearance::Light, build: catppuccin_latte_glass },
    ThemeDef { name: "GitHub Light", appearance: Appearance::Light, build: github_light },
    ThemeDef { name: "GitHub Light Glass", appearance: Appearance::Light, build: github_light_glass },
    ThemeDef { name: "Tokyo Night Day", appearance: Appearance::Light, build: tokyo_night_day },
    ThemeDef { name: "Tokyo Night Day Glass", appearance: Appearance::Light, build: tokyo_night_day_glass },
    ThemeDef { name: "Dracula Light", appearance: Appearance::Light, build: dracula_light },
    ThemeDef { name: "Dracula Light Glass", appearance: Appearance::Light, build: dracula_light_glass },
    ThemeDef { name: "One Light", appearance: Appearance::Light, build: one_light },
    ThemeDef { name: "One Light Glass", appearance: Appearance::Light, build: one_light_glass },
];

fn n(l: f32) -> Hsla { theme::neutral(l) }
fn o(l: f32, c: f32, h: f32) -> Hsla { theme::oklch(l, c, h) }
fn white(a: f32) -> Hsla { hsla(0.0, 0.0, 1.0, a) }
fn black(a: f32) -> Hsla { hsla(0.0, 0.0, 0.0, a) }

#[derive(Clone, Copy)]
struct P {
    is_dark: bool,
    glass: bool,
    bg: Hsla,
    panel: Hsla,
    surface: Hsla,
    overlay: Hsla,
    control: Hsla,
    text: Hsla,
    text_muted: Hsla,
    text_faint: Hsla,
    accent: Hsla,
    on_accent: Hsla,
    selection: Hsla,
    cursor: Hsla,
    danger: Hsla,
    success: Hsla,
    border: Hsla,
    border_strong: Hsla,
    element_hover: Hsla,
    element_active: Hsla,
    syntax_comment: Hsla,
    syntax_keyword: Hsla,
    syntax_string: Hsla,
    syntax_number: Hsla,
    syntax_function: Hsla,
    syntax_type: Hsla,
    syntax_variable: Hsla,
    syntax_operator: Hsla,
}

fn apply(mut t: Theme, name: &'static str, p: P) -> Theme {
    t.family = Some(name.into());
    t.bg = p.panel;           // content/editor plane
    t.surface = p.surface;    // chrome/sidebar
    t.surface_raised = p.control;
    t.surface_card = mix(p.panel, p.overlay, 0.35);
    t.surface_dialog = p.overlay;
    t.surface_overlay = p.overlay;
    t.element_hover = p.element_hover;
    t.element_active = p.element_active;
    t.border = p.border;
    t.border_faint = fade(p.border, 0.75);
    t.border_strong = p.border_strong;
    t.canvas_grid = p.border;
    t.text = p.text;
    t.text_muted = p.text_muted;
    t.text_faint = p.text_faint;
    t.text_dim = mix(p.text_muted, p.text_faint, 0.5);
    t.solid = p.text;
    t.on_solid = p.bg;
    t.accent = p.accent;
    t.accent_strong = p.text;
    t.on_accent = p.on_accent;
    t.danger = p.danger;
    t.danger_muted = mix(p.danger, p.text_muted, 0.35);
    t.success = p.success;
    t.success_muted = mix(p.success, p.text_muted, 0.35);
    t.warning = o(0.78, 0.16, 80.0);
    t.warning_muted = o(0.72, 0.12, 80.0);
    t.busy = p.accent;
    t.surface_raised_hover = mix(p.control, p.text, 0.08);
    t.input_bg = mix(p.panel, p.bg, 0.5);
    t.selection = p.selection;
    t.cursor = p.cursor;
    t.caret = p.accent;
    t.ring = fade(p.accent, 0.55);
    t.drop_line = fade(p.accent, 0.55);
    t.drop_target = fade(p.accent, 0.12);
    t.danger_strong = p.danger;
    t.code_text = p.text;
    t.code_wash = if p.is_dark { white(0.08) } else { black(0.06) };
    // Real glass: Bezel's vibrancy model (glass.rs) drives window/sidebar/content
    // backgrounds and window transparency.
    t.vibrancy = p.glass;
    t.glass = p.glass;
    if p.glass {
        let alpha = if p.is_dark { 0.62 } else { 0.74 };
        t.vibrancy_tone = p.surface;
        t.vibrancy_alpha = alpha;
        t.content_background = p.panel;
        t.content_opacity = if p.is_dark { 0.58 } else { 0.72 };
        // Keep chrome/content bases as tones; window_bg/sidebar_bg/content_bg
        // apply translucency from the fields above.
        t.bg = p.panel;
        t.surface = p.surface;
        t.surface_raised = p.control.opacity(if p.is_dark { 0.55 } else { 0.78 });
        t.surface_card = mix(p.panel, p.overlay, 0.35).opacity(if p.is_dark { 0.62 } else { 0.80 });
        t.surface_dialog = p.overlay.opacity(if p.is_dark { 0.82 } else { 0.90 });
        t.surface_overlay = p.overlay.opacity(if p.is_dark { 0.82 } else { 0.90 });
        t.input_bg = mix(p.panel, p.bg, 0.5).opacity(if p.is_dark { 0.45 } else { 0.66 });
    } else {
        t.vibrancy = false;
        t.glass = false;
        t.vibrancy_alpha = 1.0;
        t.content_background = p.panel;
        t.content_opacity = 1.0;
    }
    t.syntax = SyntaxPalette {
        comment: p.syntax_comment,
        keyword: p.syntax_keyword,
        string: p.syntax_string,
        string_special: mix(p.syntax_string, p.syntax_number, 0.4),
        escape: mix(p.syntax_string, p.syntax_keyword, 0.4),
        number: p.syntax_number,
        boolean: p.syntax_number,
        type_name: p.syntax_type,
        type_builtin: mix(p.syntax_type, p.syntax_keyword, 0.3),
        constructor: p.syntax_type,
        function: p.syntax_function,
        function_builtin: mix(p.syntax_function, p.syntax_keyword, 0.3),
        macro_name: p.syntax_keyword,
        property: p.syntax_function,
        constant: mix(p.syntax_variable, p.syntax_number, 0.3),
        variable: p.syntax_variable,
        variable_special: mix(p.syntax_variable, p.syntax_keyword, 0.3),
        parameter: p.syntax_variable,
        operator: p.syntax_operator,
        punctuation: p.syntax_operator,
        tag: p.syntax_keyword,
        attribute: p.syntax_function,
        label: p.syntax_type,
        invalid: p.danger,
    };
    t.diff_add = p.success;
    t.diff_del = p.danger;
    t.diff_hunk_bg = if p.is_dark { hsla(0.6, 0.35, 0.6, 0.05) } else { hsla(0.6, 0.35, 0.35, 0.07) };
    t.terminal_bg = mix(p.bg, p.panel, 0.5);
    t
}

fn mix(a: Hsla, b: Hsla, t: f32) -> Hsla {
    Hsla { h: a.h, s: a.s, l: a.l + (b.l - a.l) * t, a: a.a + (b.a - a.a) * t }
}
fn fade(c: Hsla, a: f32) -> Hsla { Hsla { a: a * c.a.max(1.0), ..c } }
fn with_a(c: Hsla, a: f32) -> Hsla { Hsla { a, ..c } }

fn base_light_p() -> P {
    P {
        is_dark: false,
        glass: false,
        bg: n(0.985), panel: n(0.972), surface: n(0.940), overlay: white(1.0), control: n(0.920),
        text: n(0.26), text_muted: n(0.45), text_faint: n(0.58),
        accent: o(0.52, 0.17, 250.0), on_accent: white(1.0),
        selection: with_a(o(0.52, 0.17, 250.0), 0.20),
        cursor: o(0.48, 0.18, 250.0),
        danger: o(0.52, 0.20, 25.0), success: o(0.52, 0.15, 150.0),
        border: black(0.08), border_strong: black(0.20),
        element_hover: black(0.04), element_active: black(0.08),
        syntax_comment: n(0.46),
        syntax_keyword: o(0.48, 0.16, 300.0),
        syntax_string: o(0.44, 0.14, 150.0),
        syntax_number: o(0.48, 0.15, 65.0),
        syntax_function: o(0.46, 0.16, 250.0),
        syntax_type: o(0.44, 0.12, 205.0),
        syntax_variable: n(0.28),
        syntax_operator: n(0.40),
    }
}
fn dbdelve_dark_p() -> P {
    P {
        is_dark: true,
        glass: false,
        bg: n(0.300), panel: n(0.260), surface: n(0.220), overlay: n(0.350), control: n(0.380),
        text: n(0.93), text_muted: n(0.76), text_faint: n(0.62),
        accent: o(0.70, 0.15, 250.0), on_accent: n(0.14),
        selection: Hsla { a: 0.28, ..o(0.68, 0.15, 250.0) },
        cursor: o(0.72, 0.14, 250.0),
        danger: o(0.70, 0.19, 25.0), success: o(0.72, 0.15, 150.0),
        border: white(0.08), border_strong: white(0.16),
        element_hover: white(0.05), element_active: white(0.09),
        syntax_comment: n(0.68),
        syntax_keyword: o(0.78, 0.13, 300.0),
        syntax_string: o(0.78, 0.13, 150.0),
        syntax_number: o(0.82, 0.12, 75.0),
        syntax_function: o(0.78, 0.12, 250.0),
        syntax_type: o(0.80, 0.10, 205.0),
        syntax_variable: n(0.90),
        syntax_operator: n(0.74),
    }
}

fn dbdelve_dark() -> Theme { apply(Theme::dark(), "DBDelve Dark", dbdelve_dark_p()) }

fn dbdelve_black() -> Theme {
    let mut p = dbdelve_dark_p();
    p.bg = n(0.155); p.panel = n(0.148); p.surface = n(0.140); p.overlay = n(0.200); p.control = n(0.300);
    apply(Theme::dark(), "DBDelve Black", p)
}

fn glass_tones(p: P) -> P {
    let mut p = p;
    p.glass = true;
    if p.is_dark {
        p.bg = tone(p.bg, 0.275); p.panel = tone(p.panel, 0.215); p.surface = tone(p.surface, 0.130);
        p.overlay = tone(p.overlay, 0.165); p.control = tone(p.control, 0.340);
    } else {
        p.bg = tone(p.bg, 0.985); p.panel = tone(p.panel, 0.970); p.surface = tone(p.surface, 0.950);
        p.overlay = tone(p.overlay, 0.985); p.control = tone(p.control, 0.900);
    }
    p
}

fn tone(c: Hsla, lightness: f32) -> Hsla {
    // Keep hue/sat, set lightness (approximation of dbdelve's Oklch tone())
    Hsla { l: lightness, ..c }
}

fn dbdelve_dark_glass() -> Theme { apply(Theme::dark(), "DBDelve Dark Glass", glass_tones(dbdelve_dark_p())) }
fn dbdelve_light_p() -> P {
    let mut p = base_light_p();
    p.bg = white(1.0);
    p.panel = n(0.972f32);
    p.surface = n(0.940f32);
    p.overlay = white(1.0);
    p.element_hover = black(0.04f32);
    p.element_active = black(0.08f32);
    p.control = n(0.920f32);
    p.border = black(0.08f32);
    p.border_strong = black(0.20f32);
    p.text = n(0.26f32);
    p.text_muted = n(0.45f32);
    p.text_faint = n(0.58f32);
    p.accent = o(0.52f32,0.17f32,250.0f32);
    p.on_accent = white(1.0);
    p.selection = with_a(o(0.52f32,0.17f32,250.0f32), 0.20f32);
    p.cursor = o(0.48f32,0.18f32,250.0f32);
    p.danger = o(0.52f32,0.20f32,25.0f32);
    p.success = o(0.52f32,0.15f32,150.0f32);
    p.syntax_comment = n(0.46f32);
    p.syntax_keyword = o(0.48f32,0.16f32,300.0f32);
    p.syntax_string = o(0.44f32,0.14f32,150.0f32);
    p.syntax_number = o(0.48f32,0.15f32,65.0f32);
    p.syntax_function = o(0.46f32,0.16f32,250.0f32);
    p.syntax_type = o(0.44f32,0.12f32,205.0f32);
    p.syntax_variable = n(0.28f32);
    p.syntax_operator = n(0.40f32);
    p
}
fn dbdelve_light() -> Theme { apply(Theme::light(), "DBDelve Light", dbdelve_light_p()) }
fn dbdelve_light_glass() -> Theme { apply(Theme::light(), "DBDelve Light Glass", glass_tones(dbdelve_light_p())) }

fn gruvbox_dark_p() -> P {
    let mut p = dbdelve_dark_p();
    p.bg = rgb(0x32302f).into();
    p.panel = rgb(0x282828).into();
    p.surface = rgb(0x1d2021).into();
    p.overlay = rgb(0x3c3836).into();
    p.control = rgb(0x504945).into();
    p.text = rgb(0xfbf1c7).into();
    p.text_muted = rgb(0xd5c4a1).into();
    p.text_faint = rgb(0x928374).into();
    p.accent = rgb(0x83a598).into();
    p.on_accent = rgb(0x1d2021).into();
    p.selection = with_a(rgb(0x83a598).into(), 0.28f32);
    p.cursor = rgb(0xebdbb2).into();
    p.danger = rgb(0xff674f).into();
    p.success = rgb(0xb8bb26).into();
    p.syntax_comment = rgb(0x9c8d7d).into();
    p.syntax_keyword = rgb(0xff513b).into();
    p.syntax_string = rgb(0xb8bb26).into();
    p.syntax_number = rgb(0xd3869b).into();
    p.syntax_function = rgb(0xb8bb26).into();
    p.syntax_type = rgb(0xfabd2f).into();
    p.syntax_variable = rgb(0xebdbb2).into();
    p.syntax_operator = rgb(0xfe8019).into();
    p
}
fn gruvbox_dark() -> Theme { apply(Theme::dark(), "Gruvbox Dark", gruvbox_dark_p()) }
fn gruvbox_dark_glass() -> Theme { apply(Theme::dark(), "Gruvbox Dark Glass", glass_tones(gruvbox_dark_p())) }

fn gruvbox_light_p() -> P {
    let mut p = dbdelve_light_p();
    p.bg = rgb(0xfbf1c7).into();
    p.panel = rgb(0xf2e5bc).into();
    p.surface = rgb(0xebdbb2).into();
    p.overlay = rgb(0xf9f5d7).into();
    p.control = rgb(0xd5c4a1).into();
    p.text = rgb(0x282828).into();
    p.text_muted = rgb(0x504945).into();
    p.text_faint = rgb(0x928374).into();
    p.accent = rgb(0x076678).into();
    p.on_accent = rgb(0xf9f5d7).into();
    p.selection = with_a(rgb(0x076678).into(), 0.28f32);
    p.cursor = rgb(0x3c3836).into();
    p.danger = rgb(0x9d0006).into();
    p.success = rgb(0x79740e).into();
    p.syntax_comment = rgb(0x726456).into();
    p.syntax_keyword = rgb(0x9d0006).into();
    p.syntax_string = rgb(0x6f6900).into();
    p.syntax_number = rgb(0x8f3f71).into();
    p.syntax_function = rgb(0x6f6900).into();
    p.syntax_type = rgb(0x955800).into();
    p.syntax_variable = rgb(0x3c3836).into();
    p.syntax_operator = rgb(0xaf3a03).into();
    p
}
fn gruvbox_light() -> Theme { apply(Theme::light(), "Gruvbox Light", gruvbox_light_p()) }
fn gruvbox_light_glass() -> Theme { apply(Theme::light(), "Gruvbox Light Glass", glass_tones(gruvbox_light_p())) }

fn catppuccin_mocha_p() -> P {
    let mut p = dbdelve_dark_p();
    p.bg = rgb(0x1f1f30).into();
    p.panel = rgb(0x181825).into();
    p.surface = rgb(0x10101a).into();
    p.overlay = rgb(0x313244).into();
    p.control = rgb(0x45475a).into();
    p.text = rgb(0xcdd6f4).into();
    p.text_muted = rgb(0xbac2de).into();
    p.text_faint = rgb(0x9399b2).into();
    p.accent = rgb(0xb4befe).into();
    p.on_accent = rgb(0x11111b).into();
    p.selection = with_a(rgb(0xb4befe).into(), 0.28f32);
    p.cursor = rgb(0xf5e0dc).into();
    p.danger = rgb(0xf38ba8).into();
    p.success = rgb(0xa6e3a1).into();
    p.syntax_comment = rgb(0x9399b2).into();
    p.syntax_keyword = rgb(0xcba6f7).into();
    p.syntax_string = rgb(0xa6e3a1).into();
    p.syntax_number = rgb(0xfab387).into();
    p.syntax_function = rgb(0x89b4fa).into();
    p.syntax_type = rgb(0xf9e2af).into();
    p.syntax_variable = rgb(0xcdd6f4).into();
    p.syntax_operator = rgb(0x89dceb).into();
    p
}
fn catppuccin_mocha() -> Theme { apply(Theme::dark(), "Catppuccin Mocha", catppuccin_mocha_p()) }
fn catppuccin_mocha_glass() -> Theme { apply(Theme::dark(), "Catppuccin Mocha Glass", glass_tones(catppuccin_mocha_p())) }

fn catppuccin_latte_p() -> P {
    let mut p = dbdelve_light_p();
    p.bg = rgb(0xf0f2f6).into();
    p.panel = rgb(0xe6e9ef).into();
    p.surface = rgb(0xdce0e8).into();
    p.overlay = rgb(0xf0f2f6).into();
    p.control = rgb(0xbcc0cc).into();
    p.text = rgb(0x34364f).into();
    p.text_muted = rgb(0x5c5f77).into();
    p.text_faint = rgb(0x7c7f93).into();
    p.accent = rgb(0x6174e8).into();
    p.on_accent = rgb(0xdce0e8).into();
    p.selection = with_a(rgb(0x7287fd).into(), 0.28f32);
    p.cursor = rgb(0xdc8a78).into();
    p.danger = rgb(0xd10d38).into();
    p.success = rgb(0x319218).into();
    p.syntax_comment = rgb(0x65687c).into();
    p.syntax_keyword = rgb(0x8738ee).into();
    p.syntax_string = rgb(0x0e7a00).into();
    p.syntax_number = rgb(0xc72d00).into();
    p.syntax_function = rgb(0x155dec).into();
    p.syntax_type = rgb(0xa15500).into();
    p.syntax_variable = rgb(0x4c4f69).into();
    p.syntax_operator = rgb(0x006eab).into();
    p
}
fn catppuccin_latte() -> Theme { apply(Theme::light(), "Catppuccin Latte", catppuccin_latte_p()) }
fn catppuccin_latte_glass() -> Theme { apply(Theme::light(), "Catppuccin Latte Glass", glass_tones(catppuccin_latte_p())) }

fn github_dark_p() -> P {
    let mut p = dbdelve_dark_p();
    p.bg = rgb(0x161b22).into();
    p.panel = rgb(0x0d1117).into();
    p.surface = rgb(0x010409).into();
    p.overlay = rgb(0x161b22).into();
    p.control = rgb(0x21262d).into();
    p.text = rgb(0xe6edf3).into();
    p.text_muted = rgb(0x9198a1).into();
    p.text_faint = rgb(0x6e7681).into();
    p.accent = rgb(0x4493f8).into();
    p.on_accent = white(1.0);
    p.selection = with_a(rgb(0x4493f8).into(), 0.28f32);
    p.cursor = rgb(0x4493f8).into();
    p.danger = rgb(0xfa534b).into();
    p.success = rgb(0x3fb950).into();
    p.syntax_comment = rgb(0x8b949e).into();
    p.syntax_keyword = rgb(0xff7b72).into();
    p.syntax_string = rgb(0xa5d6ff).into();
    p.syntax_number = rgb(0x79c0ff).into();
    p.syntax_function = rgb(0xd2a8ff).into();
    p.syntax_type = rgb(0xffa657).into();
    p.syntax_variable = rgb(0xe6edf3).into();
    p.syntax_operator = rgb(0xff7b72).into();
    p
}
fn github_dark() -> Theme { apply(Theme::dark(), "GitHub Dark", github_dark_p()) }
fn github_dark_glass() -> Theme { apply(Theme::dark(), "GitHub Dark Glass", glass_tones(github_dark_p())) }

fn github_light_p() -> P {
    let mut p = dbdelve_light_p();
    p.bg = white(1.0);
    p.panel = rgb(0xf4f6f8).into();
    p.surface = rgb(0xe6eaef).into();
    p.overlay = white(1.0);
    p.control = rgb(0xf6f8fa).into();
    p.text = rgb(0x1f2328).into();
    p.text_muted = rgb(0x59636e).into();
    p.text_faint = rgb(0x818b98).into();
    p.accent = rgb(0x0969da).into();
    p.on_accent = white(1.0);
    p.selection = with_a(rgb(0x0969da).into(), 0.28f32);
    p.cursor = rgb(0x0969da).into();
    p.danger = rgb(0xd1242f).into();
    p.success = rgb(0x1a7f37).into();
    p.syntax_comment = rgb(0x59636e).into();
    p.syntax_keyword = rgb(0xcf222e).into();
    p.syntax_string = rgb(0x0a3069).into();
    p.syntax_number = rgb(0x0550ae).into();
    p.syntax_function = rgb(0x6639ba).into();
    p.syntax_type = rgb(0x953800).into();
    p.syntax_variable = rgb(0x1f2328).into();
    p.syntax_operator = rgb(0xcf222e).into();
    p
}
fn github_light() -> Theme { apply(Theme::light(), "GitHub Light", github_light_p()) }
fn github_light_glass() -> Theme { apply(Theme::light(), "GitHub Light Glass", glass_tones(github_light_p())) }

fn tokyo_night_p() -> P {
    let mut p = dbdelve_dark_p();
    p.bg = rgb(0x1f2335).into();
    p.panel = rgb(0x1a1b26).into();
    p.surface = rgb(0x0c0e14).into();
    p.overlay = rgb(0x292e42).into();
    p.control = rgb(0x3b4261).into();
    p.text = rgb(0xc7d2fd).into();
    p.text_muted = rgb(0xa9b1d6).into();
    p.text_faint = rgb(0x737aa2).into();
    p.accent = rgb(0x7aa2f7).into();
    p.on_accent = rgb(0x1a1b26).into();
    p.selection = with_a(rgb(0x7aa2f7).into(), 0.28f32);
    p.cursor = rgb(0xc0caf5).into();
    p.danger = rgb(0xf7768e).into();
    p.success = rgb(0x9ece6a).into();
    p.syntax_comment = rgb(0x7882ae).into();
    p.syntax_keyword = rgb(0xbb9af7).into();
    p.syntax_string = rgb(0x9ece6a).into();
    p.syntax_number = rgb(0xff9e64).into();
    p.syntax_function = rgb(0x7aa2f7).into();
    p.syntax_type = rgb(0x2ac3de).into();
    p.syntax_variable = rgb(0xc0caf5).into();
    p.syntax_operator = rgb(0x89ddff).into();
    p
}
fn tokyo_night() -> Theme { apply(Theme::dark(), "Tokyo Night", tokyo_night_p()) }
fn tokyo_night_glass() -> Theme { apply(Theme::dark(), "Tokyo Night Glass", glass_tones(tokyo_night_p())) }

fn tokyo_night_day_p() -> P {
    let mut p = dbdelve_light_p();
    p.bg = rgb(0xe1e2e7).into();
    p.panel = rgb(0xd0d5e3).into();
    p.surface = rgb(0xc1c9df).into();
    p.overlay = rgb(0xe1e2e7).into();
    p.control = rgb(0xa8aecb).into();
    p.text = rgb(0x031f7b).into();
    p.text_muted = rgb(0x42518c).into();
    p.text_faint = rgb(0x68709a).into();
    p.accent = rgb(0x2272dd).into();
    p.on_accent = rgb(0xe1e2e7).into();
    p.selection = with_a(rgb(0x2e7de9).into(), 0.28f32);
    p.cursor = rgb(0x3760bf).into();
    p.danger = rgb(0xbb003a).into();
    p.success = rgb(0x587539).into();
    p.syntax_comment = rgb(0x535a80).into();
    p.syntax_keyword = rgb(0x7b30ce).into();
    p.syntax_string = rgb(0x496529).into();
    p.syntax_number = rgb(0x974500).into();
    p.syntax_function = rgb(0x0058c1).into();
    p.syntax_type = rgb(0x006678).into();
    p.syntax_variable = rgb(0x2f57b6).into();
    p.syntax_operator = rgb(0x00657e).into();
    p
}
fn tokyo_night_day() -> Theme { apply(Theme::light(), "Tokyo Night Day", tokyo_night_day_p()) }
fn tokyo_night_day_glass() -> Theme { apply(Theme::light(), "Tokyo Night Day Glass", glass_tones(tokyo_night_day_p())) }

fn dracula_p() -> P {
    let mut p = dbdelve_dark_p();
    p.bg = rgb(0x343746).into();
    p.panel = rgb(0x282a36).into();
    p.surface = rgb(0x1f202a).into();
    p.overlay = rgb(0x343746).into();
    p.control = rgb(0x44475a).into();
    p.text = rgb(0xf8f8f2).into();
    p.text_muted = rgb(0x8ea0d5).into();
    p.text_faint = rgb(0x7f91c5).into();
    p.accent = rgb(0xbd93f9).into();
    p.on_accent = rgb(0x282a36).into();
    p.selection = with_a(rgb(0xbd93f9).into(), 0.28f32);
    p.cursor = rgb(0xf8f8f2).into();
    p.danger = rgb(0xff7773).into();
    p.success = rgb(0x50fa7b).into();
    p.syntax_comment = rgb(0x7f91c5).into();
    p.syntax_keyword = rgb(0xff79c6).into();
    p.syntax_string = rgb(0xf1fa8c).into();
    p.syntax_number = rgb(0xbd93f9).into();
    p.syntax_function = rgb(0x50fa7b).into();
    p.syntax_type = rgb(0x8be9fd).into();
    p.syntax_variable = rgb(0xf8f8f2).into();
    p.syntax_operator = rgb(0xff79c6).into();
    p
}
fn dracula() -> Theme { apply(Theme::dark(), "Dracula", dracula_p()) }
fn dracula_glass() -> Theme { apply(Theme::dark(), "Dracula Glass", glass_tones(dracula_p())) }

fn dracula_light_p() -> P {
    let mut p = dbdelve_light_p();
    p.bg = rgb(0xfffbeb).into();
    p.panel = rgb(0xece9df).into();
    p.surface = rgb(0xdedccf).into();
    p.overlay = rgb(0xfffbeb).into();
    p.control = rgb(0xcfcfde).into();
    p.text = rgb(0x1f1f1f).into();
    p.text_muted = rgb(0x676147).into();
    p.text_faint = rgb(0x6c664b).into();
    p.accent = rgb(0x644ac9).into();
    p.on_accent = rgb(0xfffbeb).into();
    p.selection = with_a(rgb(0x644ac9).into(), 0.28f32);
    p.cursor = rgb(0x1f1f1f).into();
    p.danger = rgb(0xc33223).into();
    p.success = rgb(0x14710a).into();
    p.syntax_comment = rgb(0x6c664b).into();
    p.syntax_keyword = rgb(0xa3144d).into();
    p.syntax_string = rgb(0x7d6707).into();
    p.syntax_number = rgb(0x644ac9).into();
    p.syntax_function = rgb(0x14710a).into();
    p.syntax_type = rgb(0x036a96).into();
    p.syntax_variable = rgb(0x1f1f1f).into();
    p.syntax_operator = rgb(0xa3144d).into();
    p
}
fn dracula_light() -> Theme { apply(Theme::light(), "Dracula Light", dracula_light_p()) }
fn dracula_light_glass() -> Theme { apply(Theme::light(), "Dracula Light Glass", glass_tones(dracula_light_p())) }

fn one_dark_p() -> P {
    let mut p = dbdelve_dark_p();
    p.bg = rgb(0x282c34).into();
    p.panel = rgb(0x20242a).into();
    p.surface = rgb(0x181a1f).into();
    p.overlay = rgb(0x2c313a).into();
    p.control = rgb(0x3e4451).into();
    p.text = rgb(0xd7dae0).into();
    p.text_muted = rgb(0xabb2bf).into();
    p.text_faint = rgb(0x7f848e).into();
    p.accent = rgb(0x61afef).into();
    p.on_accent = rgb(0x282c34).into();
    p.selection = with_a(rgb(0x61afef).into(), 0.28f32);
    p.cursor = rgb(0x528bff).into();
    p.danger = rgb(0xe46f78).into();
    p.success = rgb(0x98c379).into();
    p.syntax_comment = rgb(0x868b95).into();
    p.syntax_keyword = rgb(0xc678dd).into();
    p.syntax_string = rgb(0x98c379).into();
    p.syntax_number = rgb(0xd19a66).into();
    p.syntax_function = rgb(0x61afef).into();
    p.syntax_type = rgb(0xe5c07b).into();
    p.syntax_variable = rgb(0xabb2bf).into();
    p.syntax_operator = rgb(0x56b6c2).into();
    p
}
fn one_dark() -> Theme { apply(Theme::dark(), "One Dark", one_dark_p()) }
fn one_dark_glass() -> Theme { apply(Theme::dark(), "One Dark Glass", glass_tones(one_dark_p())) }

fn one_light_p() -> P {
    let mut p = dbdelve_light_p();
    p.bg = rgb(0xfafafa).into();
    p.panel = rgb(0xeaeaeb).into();
    p.surface = rgb(0xdbdbdc).into();
    p.overlay = rgb(0xfafafa).into();
    p.control = rgb(0xe5e5e6).into();
    p.text = rgb(0x33353d).into();
    p.text_muted = rgb(0x5d606b).into();
    p.text_faint = rgb(0x84858b).into();
    p.accent = rgb(0x4078f2).into();
    p.on_accent = rgb(0xfafafa).into();
    p.selection = with_a(rgb(0x4078f2).into(), 0.28f32);
    p.cursor = rgb(0x526fff).into();
    p.danger = rgb(0xc2352c).into();
    p.success = rgb(0x3b8c3b).into();
    p.syntax_comment = rgb(0x68696f).into();
    p.syntax_keyword = rgb(0xa626a4).into();
    p.syntax_string = rgb(0x257927).into();
    p.syntax_number = rgb(0x906000).into();
    p.syntax_function = rgb(0x2d62da).into();
    p.syntax_type = rgb(0x975d00).into();
    p.syntax_variable = rgb(0x383a42).into();
    p.syntax_operator = rgb(0x0070a7).into();
    p
}
fn one_light() -> Theme { apply(Theme::light(), "One Light", one_light_p()) }
fn one_light_glass() -> Theme { apply(Theme::light(), "One Light Glass", glass_tones(one_light_p())) }