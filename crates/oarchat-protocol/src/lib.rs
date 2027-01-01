macro_rules! dto {
    ($( $(#[$m:meta])* struct $n:ident $([$($d:path),*])? { $( $(#[$fm:meta])* $f:ident : $t:ty ),* $(,)? } )*) => {
        $( #[derive(Debug, Clone, serde::Serialize, serde::Deserialize $(, $($d),*)?)] $(#[$m])*
           pub struct $n { $( $(#[$fm])* pub $f: $t, )* } )*
    };
    (@exact $( #[derive($($d:path),+)] $(#[$m:meta])* struct $n:ident { $( $(#[$fm:meta])* $f:ident : $t:ty ),* $(,)? } )*) => {
        $( #[derive($($d),+)] $(#[$m])* pub struct $n { $( $(#[$fm])* pub $f: $t, )* } )*
    };
}

pub(crate) fn deserialize_double_option<
    'de,
    T: serde::Deserialize<'de>,
    D: serde::Deserializer<'de>,
>(
    d: D,
) -> Result<Option<Option<T>>, D::Error> {
    serde::Deserialize::deserialize(d).map(Some)
}

pub mod analytics;
pub mod billing;
pub mod exports;
pub mod imports;
pub mod integrations;
pub mod issues;
pub mod models;
pub mod monitor;
pub mod notebook;
pub mod ops;
pub mod support;
pub mod utf16;

pub use analytics::*;
pub use billing::*;
pub use exports::*;
pub use imports::*;
pub use integrations::*;
pub use issues::*;
pub use models::*;
pub use monitor::*;
pub use notebook::*;
pub use support::*;
pub use utf16::{Utf16Offset, utf8_byte_to_utf16_offset, utf16_len, utf16_offset_to_utf8_byte};
