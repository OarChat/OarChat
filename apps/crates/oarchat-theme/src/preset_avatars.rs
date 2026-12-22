//! Curated Quiet Precision v5.0 Direction B ("暖陶极简人物") pure-vector portrait
//! presets — 1:1 parity with Flutter's `preset_avatars.dart` (`100×100` coordinate space).

use std::fmt::Write as _;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresetAvatarHair {
    SidePart,
    WavyShoulder,
    ShortCurly,
    BobBangs,
    ShortUnderHat,
    HighPonytail,
    AfroCurly,
    MidWavy,
    BuzzCut,
    HighBun,
    LongStraight,
    SilverParted,
    PixieShort,
    TwinBraids,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresetAvatarOutfit {
    CrewSweater,
    ScarfKnit,
    Turtleneck,
    StripedTop,
    Overshirt,
    VestShirt,
    Cardigan,
    MockNeck,
    CollaredShirt,
    Blazer,
    CollarSweater,
    CrewTee,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresetAvatarEyewear {
    None,
    RoundWire,
    RectFrame,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresetAvatarHeadwear {
    None,
    Headphones,
    Beret,
    Beanie,
    BucketHat,
    BaseballCap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresetAvatarFacial {
    None,
    Beard,
    SmileLines,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresetAvatarEarrings {
    None,
    GoldStuds,
    SilverHoop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PresetAvatar {
    pub id: &'static str,
    pub index: usize,
    pub file_name: &'static str,
    pub bg_color: &'static str,
    pub skin_color: &'static str,
    pub skin_shadow: &'static str,
    pub hair_color: &'static str,
    pub outfit_primary: &'static str,
    pub outfit_secondary: &'static str,
    pub hair: PresetAvatarHair,
    pub outfit: PresetAvatarOutfit,
    pub eyewear: PresetAvatarEyewear,
    pub headwear: PresetAvatarHeadwear,
    pub headwear_color: &'static str,
    pub facial: PresetAvatarFacial,
    pub earrings: PresetAvatarEarrings,
}

const INK: &str = "#23262A";

// Quiet Precision v5.0 muted mineral pastel tile backdrops.
const BG_MIST_BLUE: &str = "#E4EDF5";
const BG_WARM_SAND: &str = "#F1ECE3";
const BG_SAGE_MIST: &str = "#E5EFE9";
const BG_BLUSH_CLAY: &str = "#F3E7E4";
const BG_WARM_STONE: &str = "#EAEAE5";
const BG_PALE_APRICOT: &str = "#F5ECE0";

// Natural editorial skin tones & soft neck shadows.
const SKIN_FAIR: &str = "#FADCC6";
const SKIN_FAIR_SHADOW: &str = "#E8BFA2";
const SKIN_WARM: &str = "#F3CFAF";
const SKIN_WARM_SHADOW: &str = "#DFB28E";
const SKIN_TAN: &str = "#D59D72";
const SKIN_TAN_SHADOW: &str = "#BD8359";
const SKIN_DEEP: &str = "#B37953";
const SKIN_DEEP_SHADOW: &str = "#98603D";

// Hair & wardrobe mineral palette anchored by Tide Slate (#27577E).
const HAIR_INK: &str = "#2E3136";
const HAIR_ESPRESSO: &str = "#473B35";
const HAIR_CHESTNUT: &str = "#5D463A";
const HAIR_SILVER: &str = "#C5C9CE";

const SLATE: &str = "#27577E";
const SLATE_LIGHT: &str = "#8FA7BD";
const TERRACOTTA: &str = "#C6775B";
const ROSE_CLAY: &str = "#D4A39B";
const SAGE: &str = "#93B39F";
const OCHRE: &str = "#C9914A";
const CAMEL: &str = "#CEA87D";
const CREAM: &str = "#F6F2EA";
const OAT: &str = "#E2D6C3";
const STONE: &str = "#C9C6BE";
const CHARCOAL: &str = "#3E4248";

pub const PRESET_AVATARS: [PresetAvatar; 16] = [
    PresetAvatar {
        id: "preset_01",
        index: 1,
        file_name: "oarchat-avatar-01.png",
        bg_color: BG_MIST_BLUE,
        skin_color: SKIN_FAIR,
        skin_shadow: SKIN_FAIR_SHADOW,
        hair_color: HAIR_INK,
        outfit_primary: SLATE,
        outfit_secondary: CREAM,
        hair: PresetAvatarHair::SidePart,
        outfit: PresetAvatarOutfit::CrewSweater,
        eyewear: PresetAvatarEyewear::RoundWire,
        headwear: PresetAvatarHeadwear::None,
        headwear_color: SLATE,
        facial: PresetAvatarFacial::None,
        earrings: PresetAvatarEarrings::None,
    },
    PresetAvatar {
        id: "preset_02",
        index: 2,
        file_name: "oarchat-avatar-02.png",
        bg_color: BG_WARM_SAND,
        skin_color: SKIN_FAIR,
        skin_shadow: SKIN_FAIR_SHADOW,
        hair_color: HAIR_ESPRESSO,
        outfit_primary: OAT,
        outfit_secondary: OCHRE,
        hair: PresetAvatarHair::WavyShoulder,
        outfit: PresetAvatarOutfit::ScarfKnit,
        eyewear: PresetAvatarEyewear::None,
        headwear: PresetAvatarHeadwear::None,
        headwear_color: SLATE,
        facial: PresetAvatarFacial::None,
        earrings: PresetAvatarEarrings::None,
    },
    PresetAvatar {
        id: "preset_03",
        index: 3,
        file_name: "oarchat-avatar-03.png",
        bg_color: BG_SAGE_MIST,
        skin_color: SKIN_TAN,
        skin_shadow: SKIN_TAN_SHADOW,
        hair_color: HAIR_INK,
        outfit_primary: CREAM,
        outfit_secondary: STONE,
        hair: PresetAvatarHair::ShortCurly,
        outfit: PresetAvatarOutfit::Turtleneck,
        eyewear: PresetAvatarEyewear::None,
        headwear: PresetAvatarHeadwear::Headphones,
        headwear_color: STONE,
        facial: PresetAvatarFacial::None,
        earrings: PresetAvatarEarrings::None,
    },
    PresetAvatar {
        id: "preset_04",
        index: 4,
        file_name: "oarchat-avatar-04.png",
        bg_color: BG_BLUSH_CLAY,
        skin_color: SKIN_FAIR,
        skin_shadow: SKIN_FAIR_SHADOW,
        hair_color: HAIR_INK,
        outfit_primary: CREAM,
        outfit_secondary: SLATE_LIGHT,
        hair: PresetAvatarHair::BobBangs,
        outfit: PresetAvatarOutfit::StripedTop,
        eyewear: PresetAvatarEyewear::None,
        headwear: PresetAvatarHeadwear::Beret,
        headwear_color: SLATE,
        facial: PresetAvatarFacial::None,
        earrings: PresetAvatarEarrings::None,
    },
    PresetAvatar {
        id: "preset_05",
        index: 5,
        file_name: "oarchat-avatar-05.png",
        bg_color: BG_SAGE_MIST,
        skin_color: SKIN_WARM,
        skin_shadow: SKIN_WARM_SHADOW,
        hair_color: HAIR_ESPRESSO,
        outfit_primary: SAGE,
        outfit_secondary: CREAM,
        hair: PresetAvatarHair::ShortUnderHat,
        outfit: PresetAvatarOutfit::Overshirt,
        eyewear: PresetAvatarEyewear::None,
        headwear: PresetAvatarHeadwear::Beanie,
        headwear_color: TERRACOTTA,
        facial: PresetAvatarFacial::Beard,
        earrings: PresetAvatarEarrings::None,
    },
    PresetAvatar {
        id: "preset_06",
        index: 6,
        file_name: "oarchat-avatar-06.png",
        bg_color: BG_WARM_STONE,
        skin_color: SKIN_FAIR,
        skin_shadow: SKIN_FAIR_SHADOW,
        hair_color: HAIR_INK,
        outfit_primary: TERRACOTTA,
        outfit_secondary: CREAM,
        hair: PresetAvatarHair::HighPonytail,
        outfit: PresetAvatarOutfit::VestShirt,
        eyewear: PresetAvatarEyewear::None,
        headwear: PresetAvatarHeadwear::None,
        headwear_color: SLATE,
        facial: PresetAvatarFacial::None,
        earrings: PresetAvatarEarrings::None,
    },
    PresetAvatar {
        id: "preset_07",
        index: 7,
        file_name: "oarchat-avatar-07.png",
        bg_color: BG_PALE_APRICOT,
        skin_color: SKIN_FAIR,
        skin_shadow: SKIN_FAIR_SHADOW,
        hair_color: HAIR_ESPRESSO,
        outfit_primary: OAT,
        outfit_secondary: CREAM,
        hair: PresetAvatarHair::ShortUnderHat,
        outfit: PresetAvatarOutfit::Cardigan,
        eyewear: PresetAvatarEyewear::None,
        headwear: PresetAvatarHeadwear::BucketHat,
        headwear_color: SAGE,
        facial: PresetAvatarFacial::None,
        earrings: PresetAvatarEarrings::None,
    },
    PresetAvatar {
        id: "preset_08",
        index: 8,
        file_name: "oarchat-avatar-08.png",
        bg_color: BG_MIST_BLUE,
        skin_color: SKIN_DEEP,
        skin_shadow: SKIN_DEEP_SHADOW,
        hair_color: HAIR_INK,
        outfit_primary: SLATE,
        outfit_secondary: OCHRE,
        hair: PresetAvatarHair::AfroCurly,
        outfit: PresetAvatarOutfit::MockNeck,
        eyewear: PresetAvatarEyewear::None,
        headwear: PresetAvatarHeadwear::None,
        headwear_color: SLATE,
        facial: PresetAvatarFacial::None,
        earrings: PresetAvatarEarrings::GoldStuds,
    },
    PresetAvatar {
        id: "preset_09",
        index: 9,
        file_name: "oarchat-avatar-09.png",
        bg_color: BG_BLUSH_CLAY,
        skin_color: SKIN_FAIR,
        skin_shadow: SKIN_FAIR_SHADOW,
        hair_color: HAIR_INK,
        outfit_primary: SAGE,
        outfit_secondary: CHARCOAL,
        hair: PresetAvatarHair::MidWavy,
        outfit: PresetAvatarOutfit::Overshirt,
        eyewear: PresetAvatarEyewear::RectFrame,
        headwear: PresetAvatarHeadwear::None,
        headwear_color: SLATE,
        facial: PresetAvatarFacial::None,
        earrings: PresetAvatarEarrings::None,
    },
    PresetAvatar {
        id: "preset_10",
        index: 10,
        file_name: "oarchat-avatar-10.png",
        bg_color: BG_WARM_SAND,
        skin_color: SKIN_TAN,
        skin_shadow: SKIN_TAN_SHADOW,
        hair_color: HAIR_CHESTNUT,
        outfit_primary: SLATE,
        outfit_secondary: CREAM,
        hair: PresetAvatarHair::BuzzCut,
        outfit: PresetAvatarOutfit::CollaredShirt,
        eyewear: PresetAvatarEyewear::None,
        headwear: PresetAvatarHeadwear::None,
        headwear_color: SLATE,
        facial: PresetAvatarFacial::None,
        earrings: PresetAvatarEarrings::SilverHoop,
    },
    PresetAvatar {
        id: "preset_11",
        index: 11,
        file_name: "oarchat-avatar-11.png",
        bg_color: BG_SAGE_MIST,
        skin_color: SKIN_FAIR,
        skin_shadow: SKIN_FAIR_SHADOW,
        hair_color: HAIR_INK,
        outfit_primary: TERRACOTTA,
        outfit_secondary: CREAM,
        hair: PresetAvatarHair::HighBun,
        outfit: PresetAvatarOutfit::Turtleneck,
        eyewear: PresetAvatarEyewear::None,
        headwear: PresetAvatarHeadwear::None,
        headwear_color: SLATE,
        facial: PresetAvatarFacial::None,
        earrings: PresetAvatarEarrings::None,
    },
    PresetAvatar {
        id: "preset_12",
        index: 12,
        file_name: "oarchat-avatar-12.png",
        bg_color: BG_PALE_APRICOT,
        skin_color: SKIN_WARM,
        skin_shadow: SKIN_WARM_SHADOW,
        hair_color: HAIR_INK,
        outfit_primary: CREAM,
        outfit_secondary: STONE,
        hair: PresetAvatarHair::ShortUnderHat,
        outfit: PresetAvatarOutfit::CrewTee,
        eyewear: PresetAvatarEyewear::None,
        headwear: PresetAvatarHeadwear::BaseballCap,
        headwear_color: SLATE,
        facial: PresetAvatarFacial::None,
        earrings: PresetAvatarEarrings::None,
    },
    PresetAvatar {
        id: "preset_13",
        index: 13,
        file_name: "oarchat-avatar-13.png",
        bg_color: BG_WARM_STONE,
        skin_color: SKIN_FAIR,
        skin_shadow: SKIN_FAIR_SHADOW,
        hair_color: HAIR_INK,
        outfit_primary: STONE,
        outfit_secondary: CREAM,
        hair: PresetAvatarHair::LongStraight,
        outfit: PresetAvatarOutfit::Blazer,
        eyewear: PresetAvatarEyewear::RoundWire,
        headwear: PresetAvatarHeadwear::None,
        headwear_color: SLATE,
        facial: PresetAvatarFacial::None,
        earrings: PresetAvatarEarrings::None,
    },
    PresetAvatar {
        id: "preset_14",
        index: 14,
        file_name: "oarchat-avatar-14.png",
        bg_color: BG_PALE_APRICOT,
        skin_color: SKIN_WARM,
        skin_shadow: SKIN_WARM_SHADOW,
        hair_color: HAIR_SILVER,
        outfit_primary: CAMEL,
        outfit_secondary: CREAM,
        hair: PresetAvatarHair::SilverParted,
        outfit: PresetAvatarOutfit::CollarSweater,
        eyewear: PresetAvatarEyewear::RoundWire,
        headwear: PresetAvatarHeadwear::None,
        headwear_color: SLATE,
        facial: PresetAvatarFacial::SmileLines,
        earrings: PresetAvatarEarrings::None,
    },
    PresetAvatar {
        id: "preset_15",
        index: 15,
        file_name: "oarchat-avatar-15.png",
        bg_color: BG_BLUSH_CLAY,
        skin_color: SKIN_FAIR,
        skin_shadow: SKIN_FAIR_SHADOW,
        hair_color: HAIR_CHESTNUT,
        outfit_primary: ROSE_CLAY,
        outfit_secondary: CREAM,
        hair: PresetAvatarHair::PixieShort,
        outfit: PresetAvatarOutfit::CrewSweater,
        eyewear: PresetAvatarEyewear::RoundWire,
        headwear: PresetAvatarHeadwear::None,
        headwear_color: SLATE,
        facial: PresetAvatarFacial::None,
        earrings: PresetAvatarEarrings::None,
    },
    PresetAvatar {
        id: "preset_16",
        index: 16,
        file_name: "oarchat-avatar-16.png",
        bg_color: BG_MIST_BLUE,
        skin_color: SKIN_TAN,
        skin_shadow: SKIN_TAN_SHADOW,
        hair_color: HAIR_INK,
        outfit_primary: CREAM,
        outfit_secondary: SLATE_LIGHT,
        hair: PresetAvatarHair::TwinBraids,
        outfit: PresetAvatarOutfit::CrewSweater,
        eyewear: PresetAvatarEyewear::None,
        headwear: PresetAvatarHeadwear::None,
        headwear_color: SLATE,
        facial: PresetAvatarFacial::None,
        earrings: PresetAvatarEarrings::None,
    },
];

pub fn preset_avatar_by_id(id: &str) -> Option<&'static PresetAvatar> {
    let key = id.strip_prefix("preset:").unwrap_or(id);
    PRESET_AVATARS.iter().find(|p| p.id == key)
}

impl PresetAvatar {
    pub fn svg_markup(&self) -> &'static str {
        static CACHE: [OnceLock<String>; 16] = [const { OnceLock::new() }; 16];
        CACHE[(self.index - 1).min(15)]
            .get_or_init(|| render_preset_svg(self))
            .as_str()
    }
}

fn push_path_fs(s: &mut String, d: &str, fill: &str, stroke: &str, sw: f32) {
    let _ = write!(
        s,
        r#"<path d="{d}" fill="{fill}" stroke="{stroke}" stroke-width="{sw}" stroke-linecap="round" stroke-linejoin="round"/>"#
    );
}

fn push_path_s(s: &mut String, d: &str, stroke: &str, sw: f32, opacity: f32) {
    if opacity < 0.999 {
        let _ = write!(
            s,
            r#"<path d="{d}" fill="none" stroke="{stroke}" stroke-width="{sw}" stroke-opacity="{opacity:.2}" stroke-linecap="round" stroke-linejoin="round"/>"#
        );
    } else {
        let _ = write!(
            s,
            r#"<path d="{d}" fill="none" stroke="{stroke}" stroke-width="{sw}" stroke-linecap="round" stroke-linejoin="round"/>"#
        );
    }
}

fn push_path_f(s: &mut String, d: &str, fill: &str) {
    let _ = write!(s, r#"<path d="{d}" fill="{fill}"/>"#);
}

#[allow(clippy::too_many_arguments)]
fn push_line(s: &mut String, x1: f32, y1: f32, x2: f32, y2: f32, stroke: &str, sw: f32, op: f32) {
    if op < 0.999 {
        let _ = write!(
            s,
            r#"<line x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}" stroke="{stroke}" stroke-width="{sw}" stroke-opacity="{op:.2}" stroke-linecap="round"/>"#
        );
    } else {
        let _ = write!(
            s,
            r#"<line x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}" stroke="{stroke}" stroke-width="{sw}" stroke-linecap="round"/>"#
        );
    }
}

fn render_preset_svg(p: &PresetAvatar) -> String {
    let mut s = String::with_capacity(4096);
    let _ = write!(
        s,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" width="100" height="100">"#
    );
    let _ = write!(
        s,
        r#"<defs><clipPath id="sh-{id}"><path d="{SHOULDERS}"/></clipPath></defs>"#,
        id = p.id
    );
    let _ = write!(
        s,
        r#"<rect x="0" y="0" width="100" height="100" fill="{}"/>"#,
        p.bg_color
    );

    draw_back_hair(&mut s, p);
    draw_outfit(&mut s, p);
    draw_neck(&mut s, p);
    draw_neckwear(&mut s, p);
    draw_ears(&mut s, p);
    draw_face(&mut s, p);
    draw_facial(&mut s, p);
    draw_front_hair(&mut s, p);
    draw_eyewear(&mut s, p);
    draw_headwear(&mut s, p);

    s.push_str("</svg>");
    s
}

const SHOULDERS: &str = "M14 102 C15 85 22 79 36 76 L42 73.5 L58 73.5 L64 76 C78 79 85 85 86 102 Z";

fn draw_back_hair(s: &mut String, p: &PresetAvatar) {
    let hc = p.hair_color;
    match p.hair {
        PresetAvatarHair::WavyShoulder => push_path_fs(
            s,
            "M27 45 C24 58 22 66 26 74 C22 81 24 90 32 92 L68 92 C76 90 78 81 74 74 C78 66 76 58 73 45 C73 24 62 16 50 16 C38 16 27 24 27 45 Z",
            hc,
            INK,
            2.0,
        ),
        PresetAvatarHair::BobBangs => push_path_fs(
            s,
            "M29 44 C28 58 25 67 30 72 C34 75 40 74 43 72 L57 72 C60 74 66 75 70 72 C75 67 72 58 71 44 C71 25 62 18 50 18 C38 18 29 25 29 44 Z",
            hc,
            INK,
            2.0,
        ),
        PresetAvatarHair::HighPonytail => {
            push_path_fs(
                s,
                "M57 17 C68 18 74 29 73 43 C73 56 78 66 73 75 C68 77 63 72 64 63 C65 52 65 36 55 24 Z",
                hc,
                INK,
                2.0,
            );
            let _ = write!(
                s,
                r#"<ellipse cx="53" cy="18" rx="8.5" ry="5.5" fill="{hc}" stroke="{INK}" stroke-width="2"/>"#
            );
        }
        PresetAvatarHair::AfroCurly => push_path_fs(
            s,
            "M23 50 C17 44 18 33 25 29 C25 20 34 15 42 17 C47 12 56 12 61 17 C69 15 76 21 76 30 C83 34 83 45 77 51 C81 59 76 68 67 68 L33 68 C24 68 19 59 23 50 Z",
            hc,
            INK,
            2.0,
        ),
        PresetAvatarHair::MidWavy => push_path_fs(
            s,
            "M28 42 C24 52 27 61 23 68 C27 73 33 74 38 71 L62 71 C67 74 73 73 77 68 C73 61 76 52 72 42 C72 23 62 16 50 16 C38 16 28 23 28 42 Z",
            hc,
            INK,
            2.0,
        ),
        PresetAvatarHair::HighBun => {
            let _ = write!(
                s,
                r#"<ellipse cx="50" cy="16.5" rx="9.5" ry="7.5" fill="{hc}" stroke="{INK}" stroke-width="2"/>"#
            );
            push_path_s(s, "M43.5 19.2 Q50 22.8 56.5 19.2", "#4A4E56", 1.4, 1.0);
        }
        PresetAvatarHair::LongStraight => push_path_fs(
            s,
            "M31 38 C30 56 26 74 24 96 L76 96 C74 74 70 56 69 38 C69 22 60 16 50 16 C40 16 31 22 31 38 Z",
            hc,
            INK,
            2.0,
        ),
        PresetAvatarHair::ShortCurly => push_path_fs(
            s,
            "M30 44 C27 36 29 26 36 22 C41 17 50 16 55 18 C63 18 70 24 71 32 C73 37 72 42 70 46 L30 46 Z",
            hc,
            INK,
            2.0,
        ),
        PresetAvatarHair::TwinBraids => push_path_fs(
            s,
            "M31 44 C31 25 39 18 50 18 C61 18 69 25 69 44 L69 64 L31 64 Z",
            hc,
            INK,
            2.0,
        ),
        PresetAvatarHair::SidePart
        | PresetAvatarHair::ShortUnderHat
        | PresetAvatarHair::BuzzCut
        | PresetAvatarHair::SilverParted
        | PresetAvatarHair::PixieShort => {}
    }
}

fn draw_outfit(s: &mut String, p: &PresetAvatar) {
    let (op, os) = (p.outfit_primary, p.outfit_secondary);
    match p.outfit {
        PresetAvatarOutfit::CrewSweater | PresetAvatarOutfit::CrewTee => {
            push_path_fs(s, SHOULDERS, op, INK, 2.0);
            push_path_s(s, "M39.5 74 Q50 84.5 60.5 74", INK, 1.8, 1.0);
            let (col, alpha) = if p.outfit == PresetAvatarOutfit::CrewTee {
                (INK, 1.0)
            } else {
                (os, 0.45)
            };
            push_path_s(s, "M41.5 73.5 Q50 81.2 58.5 73.5", col, 1.5, alpha);
        }
        PresetAvatarOutfit::MockNeck | PresetAvatarOutfit::Turtleneck => {
            push_path_fs(s, SHOULDERS, op, INK, 2.0);
        }
        PresetAvatarOutfit::ScarfKnit => {
            push_path_fs(s, SHOULDERS, op, INK, 2.0);
            push_path_fs(s, "M57 79 L66 79 L68 102 L56 102 Z", os, INK, 2.0);
        }
        PresetAvatarOutfit::StripedTop => {
            let _ = write!(s, r#"<g clip-path="url(#sh-{})">"#, p.id);
            push_path_f(s, SHOULDERS, op);
            for idx in 0..4 {
                let y = 78.0 + (idx as f32) * 5.5;
                let _ = write!(
                    s,
                    r#"<rect x="12" y="{y}" width="76" height="2.2" fill="{os}"/>"#
                );
            }
            s.push_str("</g>");
            push_path_s(s, SHOULDERS, INK, 2.0, 1.0);
            push_path_s(s, "M40 74 Q50 82 60 74", INK, 1.8, 1.0);
        }
        PresetAvatarOutfit::Overshirt => {
            push_path_f(s, SHOULDERS, op);
            push_path_fs(s, "M41 73.5 L59 73.5 L56.5 102 L43.5 102 Z", os, INK, 2.0);
            push_path_fs(s, "M41 73.5 L34 78 L39.5 86.5 L43.5 83 Z", op, INK, 2.0);
            push_path_fs(s, "M59 73.5 L66 78 L60.5 86.5 L56.5 83 Z", op, INK, 2.0);
            push_path_s(s, SHOULDERS, INK, 2.0, 1.0);
        }
        PresetAvatarOutfit::VestShirt => {
            push_path_f(s, SHOULDERS, os);
            push_path_fs(
                s,
                "M27 78.5 L41 74 L50 87 L59 74 L73 78.5 L70 102 L30 102 Z",
                op,
                INK,
                2.0,
            );
            push_path_fs(s, "M42 72 L38 79 L47.5 83.5 L50 77.5 Z", os, INK, 2.0);
            push_path_fs(s, "M58 72 L62 79 L52.5 83.5 L50 77.5 Z", os, INK, 2.0);
            push_path_s(s, SHOULDERS, INK, 2.0, 1.0);
        }
        PresetAvatarOutfit::Cardigan => {
            push_path_f(s, SHOULDERS, op);
            push_path_fs(s, "M41 74 L59 74 L55 102 L45 102 Z", os, INK, 2.0);
            push_line(s, 37.0, 76.0, 42.0, 102.0, INK, 1.6, 1.0);
            push_line(s, 63.0, 76.0, 58.0, 102.0, INK, 1.6, 1.0);
            push_path_s(s, "M42.5 76.5 Q50 83 57.5 76.5", INK, 1.6, 1.0);
            push_path_s(s, SHOULDERS, INK, 2.0, 1.0);
        }
        PresetAvatarOutfit::CollaredShirt => {
            push_path_fs(s, SHOULDERS, op, INK, 2.0);
            push_path_fs(s, "M41.5 72.5 L37 79.5 L47 84.5 L50 78.5 Z", op, INK, 2.0);
            push_path_fs(s, "M58.5 72.5 L63 79.5 L53 84.5 L50 78.5 Z", op, INK, 2.0);
            push_line(s, 50.0, 81.0, 50.0, 102.0, INK, 1.6, 1.0);
            let _ = write!(s, r#"<circle cx="50" cy="90" r="1.2" fill="{INK}"/>"#);
        }
        PresetAvatarOutfit::Blazer => {
            push_path_f(s, SHOULDERS, op);
            push_path_fs(s, "M41 74 L59 74 L56.5 102 L43.5 102 Z", os, INK, 2.0);
            push_path_fs(
                s,
                "M40.5 74 L33.5 81 L37.5 84 L35.5 87 L43.5 100 Z",
                op,
                INK,
                2.0,
            );
            push_path_fs(
                s,
                "M59.5 74 L66.5 81 L62.5 84 L64.5 87 L56.5 100 Z",
                op,
                INK,
                2.0,
            );
            push_path_s(s, SHOULDERS, INK, 2.0, 1.0);
        }
        PresetAvatarOutfit::CollarSweater => {
            push_path_fs(s, SHOULDERS, op, INK, 2.0);
            push_path_fs(s, "M42 71.5 L39 77.5 L48 80.5 L50 76 Z", os, INK, 2.0);
            push_path_fs(s, "M58 71.5 L61 77.5 L52 80.5 L50 76 Z", os, INK, 2.0);
        }
    }
}

fn draw_neck(s: &mut String, p: &PresetAvatar) {
    push_path_f(
        s,
        "M43.2 62 L42.5 74.2 Q50 79.2 57.5 74.2 L56.8 62 Z",
        p.skin_color,
    );
    push_path_f(
        s,
        "M43.2 64 Q50 71.5 56.8 64 L56.8 62 L43.2 62 Z",
        p.skin_shadow,
    );
    push_line(s, 43.2, 63.5, 42.5, 74.2, INK, 2.0, 1.0);
    push_line(s, 56.8, 63.5, 57.5, 74.2, INK, 2.0, 1.0);
}

fn draw_neckwear(s: &mut String, p: &PresetAvatar) {
    match p.outfit {
        PresetAvatarOutfit::MockNeck => push_path_fs(
            s,
            "M41.5 70.5 L41.2 77.2 Q50 81.5 58.8 77.2 L58.5 70.5 Q50 72.8 41.5 70.5 Z",
            p.outfit_primary,
            INK,
            2.0,
        ),
        PresetAvatarOutfit::Turtleneck => {
            push_path_fs(
                s,
                "M40.8 69.2 C40.2 74.2 39.8 77.2 40.8 79.4 Q50 83.2 59.2 79.4 C60.2 77.2 59.8 74.2 59.2 69.2 Q50 71.8 40.8 69.2 Z",
                p.outfit_primary,
                INK,
                2.0,
            );
            push_path_s(s, "M41.6 74.8 Q50 77.2 58.4 74.8", INK, 1.3, 0.4);
        }
        PresetAvatarOutfit::ScarfKnit => {
            push_path_fs(
                s,
                "M35 72.5 C34.2 82.8 41 87.8 51 87.8 C61 87.8 65.8 82 65 72.5 C60.5 71 55.8 72.2 50 73.2 C44.2 72.2 39.5 71 35 72.5 Z",
                p.outfit_secondary,
                INK,
                2.0,
            );
            push_path_s(s, "M39 79.5 Q50 83.5 61 78.5", INK, 1.5, 1.0);
        }
        _ => {}
    }
}

fn draw_ears(s: &mut String, p: &PresetAvatar) {
    let sc = p.skin_color;
    let _ = write!(
        s,
        r#"<ellipse cx="33.2" cy="49.5" rx="3.1" ry="5" fill="{sc}" stroke="{INK}" stroke-width="2"/>"#
    );
    let _ = write!(
        s,
        r#"<ellipse cx="66.8" cy="49.5" rx="3.1" ry="5" fill="{sc}" stroke="{INK}" stroke-width="2"/>"#
    );
    match p.earrings {
        PresetAvatarEarrings::GoldStuds => {
            let _ = write!(
                s,
                r##"<circle cx="33.2" cy="54" r="1.6" fill="#E4BE6B" stroke="{INK}" stroke-width="1.2"/>"##
            );
            let _ = write!(
                s,
                r##"<circle cx="66.8" cy="54" r="1.6" fill="#E4BE6B" stroke="{INK}" stroke-width="1.2"/>"##
            );
        }
        PresetAvatarEarrings::SilverHoop => {
            let _ = write!(
                s,
                r##"<circle cx="66.8" cy="55.2" r="1.7" fill="none" stroke="#DDE2E8" stroke-width="1.4"/>"##
            );
            let _ = write!(
                s,
                r#"<circle cx="66.8" cy="55.2" r="1.7" fill="none" stroke="{INK}" stroke-width="0.9"/>"#
            );
        }
        PresetAvatarEarrings::None => {}
    }
}

fn draw_face(s: &mut String, p: &PresetAvatar) {
    push_path_fs(
        s,
        "M34.2 45 C34.2 31.5 40.5 26.5 50 26.5 C59.5 26.5 65.8 31.5 65.8 45 C65.8 56.8 59.5 66.2 50 66.2 C40.5 66.2 34.2 56.8 34.2 45 Z",
        p.skin_color,
        INK,
        2.0,
    );
}

fn draw_facial(s: &mut String, p: &PresetAvatar) {
    let brow = if p.hair == PresetAvatarHair::SilverParted {
        "#9EA3AA"
    } else {
        p.hair_color
    };
    push_path_s(s, "M39.6 42.3 Q42.5 40.9 45.4 42", brow, 2.0, 1.0);
    push_path_s(s, "M54.6 42 Q57.5 40.9 60.4 42.3", brow, 2.0, 1.0);
    let _ = write!(
        s,
        r#"<circle cx="42.6" cy="47.6" r="1.85" fill="{INK}"/><circle cx="57.4" cy="47.6" r="1.85" fill="{INK}"/>"#
    );
    push_path_s(s, "M50 48 L49.2 53.2 Q49.2 54.4 51.4 54", INK, 1.7, 1.0);
    match p.facial {
        PresetAvatarFacial::Beard => {
            push_path_fs(
                s,
                "M35 51.2 C36 61.5 42.2 66.8 50 66.8 C57.8 66.8 64 61.5 65 51.2 C62.8 54.8 59.6 56.2 56.2 56 C54.2 55.2 52 54.8 50 55.2 C48 54.8 45.8 55.2 43.8 56 C40.4 56.2 37.2 54.8 35 51.2 Z",
                p.hair_color,
                INK,
                1.8,
            );
            let _ = write!(
                s,
                r#"<ellipse cx="50" cy="59.5" rx="5.25" ry="2.25" fill="{}"/>"#,
                p.skin_color
            );
            push_path_s(s, "M46.5 59 Q50 61.2 53.5 59", INK, 1.7, 1.0);
        }
        PresetAvatarFacial::SmileLines => {
            push_path_s(s, "M41.2 55 Q39.8 57.5 41 59.5", p.skin_shadow, 1.1, 0.9);
            push_path_s(s, "M58.8 55 Q60.2 57.5 59 59.5", p.skin_shadow, 1.1, 0.9);
            push_path_s(s, "M45.5 58.2 Q50 60.8 54.5 58.2", INK, 1.8, 1.0);
        }
        PresetAvatarFacial::None => {
            push_path_s(s, "M45.5 58.2 Q50 60.8 54.5 58.2", INK, 1.8, 1.0);
        }
    }
}

fn draw_front_hair(s: &mut String, p: &PresetAvatar) {
    let hc = p.hair_color;
    match p.hair {
        PresetAvatarHair::SidePart => {
            push_path_fs(
                s,
                "M33.5 43.5 C31.5 34 33.5 22 43.5 19 C51 16.5 62 18.5 66.5 27 C68.2 32 67.5 39 66 44 C65 38 63.8 33 61.2 31.2 C55.5 33.2 46.5 32.5 41.2 29.5 C38 33 35.8 37.5 34.5 43.5 Z",
                hc,
                INK,
                2.0,
            );
            push_path_s(s, "M43 24.5 Q51 22.5 58 25.5", "#4F545C", 1.3, 1.0);
        }
        PresetAvatarHair::WavyShoulder => push_path_fs(
            s,
            "M33.5 44.5 C33 31 40 22 50 22 C60 22 67 31 66.5 44.5 C64.5 36.5 59 31.5 52 29.5 C45 31.5 36.5 36 33.5 44.5 Z",
            hc,
            INK,
            2.0,
        ),
        PresetAvatarHair::ShortCurly => push_path_fs(
            s,
            "M33.5 42 C34 35 39 31 44 32 C47 29.5 53 29.5 56 32 C61 31 66 35 66.5 42 C67.5 33 62 25 50 24 C38 25 32.5 33 33.5 42 Z",
            hc,
            INK,
            2.0,
        ),
        PresetAvatarHair::BobBangs => push_path_fs(
            s,
            "M33.5 44 C33 32 39 24 50 24 C61 24 67 32 66.5 44 C62 36 56 33 47 31 C42 34 37 38 33.5 44 Z",
            hc,
            INK,
            2.0,
        ),
        PresetAvatarHair::ShortUnderHat => {
            push_path_f(s, "M33.2 36 L36.2 36 L35 44.5 L33.4 44.5 Z", hc);
            push_path_f(s, "M66.8 36 L63.8 36 L65 44.5 L66.6 44.5 Z", hc);
        }
        PresetAvatarHair::HighPonytail => push_path_fs(
            s,
            "M33.5 44.5 C32.5 31 39.5 22 50 22 C60.5 22 67.5 31 66.5 44.5 C64.5 36 58 31.5 52 30 C45 32 37 35.5 33.5 44.5 Z",
            hc,
            INK,
            2.0,
        ),
        PresetAvatarHair::AfroCurly => push_path_fs(
            s,
            "M34 41 C36 33 42 30 50 30 C58 30 64 33 66 41 C66 30 59 24 50 24 C41 24 34 30 34 41 Z",
            hc,
            INK,
            2.0,
        ),
        PresetAvatarHair::MidWavy => push_path_fs(
            s,
            "M33.5 44 C32.5 31 39.5 22 50 22 C60.5 22 67.5 31 66.5 44 C64 36 58 31 50 30.5 C42 31 36 36 33.5 44 Z",
            hc,
            INK,
            2.0,
        ),
        PresetAvatarHair::BuzzCut => push_path_fs(
            s,
            "M34 43 C33.2 30.5 39.5 21.5 50 21.5 C60.5 21.5 66.8 30.5 66 43 C64.5 36.5 62.5 32 59.5 31.5 Q50 30.8 40.5 31.5 C37.5 32 35.5 36.5 34 43 Z",
            hc,
            INK,
            2.0,
        ),
        PresetAvatarHair::HighBun => {
            push_path_fs(
                s,
                "M33.5 44.5 C32.8 31 39.5 22 50 22 C60.5 22 67.2 31 66.5 44.5 C64.5 35.5 58 30.5 50 30.5 C42 30.5 35.5 35.5 33.5 44.5 Z",
                hc,
                INK,
                2.0,
            );
            push_path_s(s, "M32.8 52.5 Q30.8 58 32.5 63", INK, 1.5, 1.0);
            push_path_s(s, "M67.2 52.5 Q69.2 58 67.5 63", INK, 1.5, 1.0);
        }
        PresetAvatarHair::LongStraight => {
            push_path_fs(
                s,
                "M33.5 44 C33 30 40 22 50 22 C60 22 67 30 66.5 44 C64 36 57 31 50 29.5 C43 31 36 36 33.5 44 Z",
                hc,
                INK,
                2.0,
            );
            push_line(s, 50.0, 22.0, 50.0, 29.5, p.skin_color, 1.4, 1.0);
        }
        PresetAvatarHair::SilverParted => {
            push_path_fs(
                s,
                "M33.6 43.5 C32 33.5 34.5 21.5 44.5 19.5 C52.5 18 62.5 20 66.2 28.5 C67.8 33.5 67.2 39.5 66.2 43.5 C64.8 37 63 32.5 59.5 31.2 C53 32.2 45 32 40.5 30.2 C37.2 33 35.5 37.5 34.2 43.5 Z",
                hc,
                INK,
                2.0,
            );
            push_path_s(s, "M44 24.8 Q52 23.2 59 26.2", "#9EA4AC", 1.3, 1.0);
        }
        PresetAvatarHair::PixieShort => push_path_fs(
            s,
            "M33.5 44 C31.8 33 35.5 20.5 48 19.8 C60 19.2 67.8 28.5 66.5 44 C64.2 37 60.5 34 56.5 33.2 L52 36.2 L50.5 32.5 L44.5 36 C40 34 36.5 37 33.5 44 Z",
            hc,
            INK,
            2.0,
        ),
        PresetAvatarHair::TwinBraids => {
            push_path_fs(
                s,
                "M33.5 44.5 C33 31 40 22 50 22 C60 22 67 31 66.5 44.5 C64 35.5 57 30.5 50 29 C43 30.5 36 35.5 33.5 44.5 Z",
                hc,
                INK,
                2.0,
            );
            for side in [-1.0f32, 1.0] {
                let cx = 50.0 + side * 16.5;
                for seg in 0..4 {
                    let cy = 62.5 + (seg as f32) * 7.2;
                    let rx = (7.4 - (seg as f32) * 0.4) * 0.5;
                    let _ = write!(
                        s,
                        r#"<ellipse cx="{cx}" cy="{cy}" rx="{rx:.2}" ry="4.1" fill="{hc}" stroke="{INK}" stroke-width="1.7"/>"#
                    );
                }
                let _ = write!(
                    s,
                    r#"<rect x="{x:.2}" y="87.3" width="6.2" height="2.4" rx="1.2" fill="{SLATE}"/>"#,
                    x = cx - 3.1
                );
                let _ = write!(
                    s,
                    r#"<path d="M{l:.2} 89.6 Q{cx:.2} 96.5 {r:.2} 89.6 Z" fill="{hc}" stroke="{INK}" stroke-width="1.6" stroke-linejoin="round"/>"#,
                    l = cx - 2.6,
                    r = cx + 2.6
                );
            }
        }
    }
}

fn draw_eyewear(s: &mut String, p: &PresetAvatar) {
    match p.eyewear {
        PresetAvatarEyewear::None => {}
        PresetAvatarEyewear::RoundWire => {
            for cx in [42.4f32, 57.6] {
                let _ = write!(
                    s,
                    r##"<circle cx="{cx}" cy="47.6" r="5.4" fill="#FFFFFF" fill-opacity="0.09" stroke="{INK}" stroke-width="1.8"/>"##
                );
            }
            push_path_s(s, "M47.8 47.2 Q50 45.8 52.2 47.2", INK, 1.8, 1.0);
            push_line(s, 34.2, 46.8, 37.0, 47.2, INK, 1.8, 1.0);
            push_line(s, 63.0, 47.2, 65.8, 46.8, INK, 1.8, 1.0);
        }
        PresetAvatarEyewear::RectFrame => {
            for x in [36.5f32, 52.1] {
                let _ = write!(
                    s,
                    r##"<rect x="{x}" y="43.3" width="11.4" height="8.6" rx="2.6" fill="#FFFFFF" fill-opacity="0.09" stroke="{INK}" stroke-width="2"/>"##
                );
            }
            push_line(s, 47.9, 46.8, 52.1, 46.8, INK, 2.0, 1.0);
            push_line(s, 34.2, 46.6, 36.5, 46.8, INK, 1.9, 1.0);
            push_line(s, 63.5, 46.8, 65.8, 46.6, INK, 1.9, 1.0);
        }
    }
}

fn draw_headwear(s: &mut String, p: &PresetAvatar) {
    let hw = p.headwear_color;
    match p.headwear {
        PresetAvatarHeadwear::None => {}
        PresetAvatarHeadwear::Headphones => {
            let band = "M31.2 43 C30.5 22 40 17.5 50 17.5 C60 17.5 69.5 22 68.8 43";
            push_path_s(s, band, INK, 4.6, 1.0);
            push_path_s(s, band, "#E7E8E6", 2.4, 1.0);
            for cx in [31.0f32, 69.0] {
                let _ = write!(
                    s,
                    r#"<rect x="{x:.2}" y="41.5" width="6.4" height="15" rx="3.2" fill="{hw}" stroke="{INK}" stroke-width="2"/>"#,
                    x = cx - 3.2
                );
            }
        }
        PresetAvatarHeadwear::Beret => {
            push_line(s, 55.5, 17.5, 57.2, 14.2, INK, 2.2, 1.0);
            push_path_fs(
                s,
                "M29.5 34 C26.5 22 40.5 14.5 56 16.5 C68.5 18.2 74.2 26.2 69.5 35.8 C59 29.8 42 29.2 29.5 34 Z",
                hw,
                INK,
                2.0,
            );
        }
        PresetAvatarHeadwear::Beanie => {
            push_path_fs(
                s,
                "M32.5 36.2 C32.5 20.5 41 16 50 16 C59 16 67.5 20.5 67.5 36.2 Z",
                hw,
                INK,
                2.0,
            );
            let _ = write!(
                s,
                r#"<rect x="31" y="30.2" width="38" height="9" rx="4.4" fill="{hw}" stroke="{INK}" stroke-width="2"/>"#
            );
            for idx in 0..5 {
                let x = 37.0 + (idx as f32) * 6.5;
                push_line(s, x, 31.5, x, 37.9, INK, 1.3, 0.45);
            }
        }
        PresetAvatarHeadwear::BucketHat => {
            push_path_fs(
                s,
                "M35 32 C36 19 41.5 16.5 50 16.5 C58.5 16.5 64 19 65 32 Z",
                hw,
                INK,
                2.0,
            );
            push_path_fs(
                s,
                "M25 39 C27.5 32 34 30 50 30 C66 30 72.5 32 75 39 C65.5 36 58 35.2 50 35.2 C42 35.2 34.5 36 25 39 Z",
                hw,
                INK,
                2.0,
            );
        }
        PresetAvatarHeadwear::BaseballCap => {
            push_path_fs(
                s,
                "M32.5 36.2 C32.5 21.5 40.5 17 50 17 C59.5 17 67.5 21.5 67.5 36.2 Z",
                hw,
                INK,
                2.0,
            );
            let _ = write!(
                s,
                r#"<circle cx="50" cy="16.7" r="1.7" fill="{hw}" stroke="{INK}" stroke-width="1.5"/>"#
            );
            push_line(s, 50.0, 18.5, 50.0, 30.5, INK, 1.2, 0.35);
            push_path_fs(
                s,
                "M31.2 37.2 Q50 30 68.8 37.2 Q50 34.4 31.2 37.2 Z",
                "#1E4666",
                INK,
                2.0,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_valid_svg_for_all_16_warm_ceramic_presets() {
        assert_eq!(PRESET_AVATARS.len(), 16);
        for (i, p) in PRESET_AVATARS.iter().enumerate() {
            assert_eq!(p.index, i + 1);
            let svg = p.svg_markup();
            assert!(svg.starts_with("<svg "), "preset {} svg header", p.id);
            assert!(svg.ends_with("</svg>"), "preset {} svg footer", p.id);
            assert_eq!(preset_avatar_by_id(p.id), Some(p));
            assert_eq!(preset_avatar_by_id(&format!("preset:{}", p.id)), Some(p));
        }
    }
}
