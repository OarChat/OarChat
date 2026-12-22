pub struct TideRadius;

impl TideRadius {
    pub const XS: f32 = 6.0;
    pub const SM: f32 = 8.0;
    pub const MD: f32 = 10.0;
    pub const LG: f32 = 14.0;
    pub const FULL: f32 = 999.0;
    pub const ALL_STEPS: [f32; 5] = [Self::XS, Self::SM, Self::MD, Self::LG, Self::FULL];
}
