//! What the icon in the taskbar shows, and the way to the mixer. The icon itself is
//! `wstack-tray`'s.

mod place;
mod view;

pub use place::{FILE, Place, SwitchError};
pub use view::{Light, SIZE, Switch, View, Watch, picture, switch};
