pub mod memory;
#[cfg(not(target_arch = "wasm32"))]
pub mod sqlite;

pub use memory::MemoryLocalStore;
#[cfg(not(target_arch = "wasm32"))]
pub use sqlite::SqliteLocalStore;
