//! Run a command under a Unix pseudo-terminal. A single reader owns
//! the output stream and returns the exit status after draining it.
//! Input and process-group cancellation remain available to other tasks.

mod run;

pub use run::{Command, DEFAULT_IDLE, Input, Killer, Run};
