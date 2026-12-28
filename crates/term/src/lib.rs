//! Terminal engine: PTY session, VT state (via `alacritty_terminal`), keyboard encoding.
//!
//! UI-independent: the renderer consumes [`Snapshot`]s and never touches the VT internals.

mod blocks;
mod compact;
pub mod gfx;
mod governor;
mod integration;
pub mod keys;
pub mod kitty;
pub mod mouse;
pub mod osc133;
pub mod palette;
pub mod session;
pub mod sixel;

pub use keys::{encode_key, Key, Mods};
pub use kitty::{encode_kitty, KeyAction, KeyInput, KittyFlags};
pub use mouse::{encode_mouse, MouseEncoding, MouseKind, MouseLevel};
pub use palette::{Palette, Rgb};
pub use session::{
    is_openable, Cell, CellFlags, CommandRecord, Cursor, LinkSpan, Mark, Session, SessionError,
    Size, Snapshot, SpawnOptions, Underline,
};
