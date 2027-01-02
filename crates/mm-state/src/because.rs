//! Why the mixer is not heard, as it says it itself in `Status::because`. Beside these there are
//! those of the card and of its driver, which nobody knows before.

pub const OFF: &str = "the mixer is switched off";
/// It is off as well, but what it was asked for is not done.
pub const STUCK: &str = "the sound was killed and is still there, so the card may not be free";
pub const STARTS: &str = "the sound is being started";
pub const LOADS: &str = "the plug-ins are being loaded";
pub const OPENS: &str = "the card is being opened";
pub const AGAIN: &str = "the sound ended and is started again";
/// What went wrong stands behind it, as behind the next one.
pub const NO_PLUGINS: &str = "the plug-ins cannot be loaded";
pub const NO_SOUND: &str = "the sound cannot be started";
