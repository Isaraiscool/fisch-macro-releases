// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

use std::fmt;

/// A failed or nonsense memory read. A bad read is a fault, never a zero.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadFault {
    Gone(&'static str),
    Unreadable(&'static str),
    BadValue(&'static str),
    NotInFisch,
}

impl fmt::Display for ReadFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReadFault::Gone(what) => write!(f, "{what} is gone"),
            ReadFault::Unreadable(what) => write!(f, "could not read {what}"),
            ReadFault::BadValue(what) => write!(f, "{what} has a bad value"),
            ReadFault::NotInFisch => write!(f, "you're not in Fisch"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopReason {
    User,
    CastTimeout,
    Disconnected,
    Fault(String),
}

impl fmt::Display for StopReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StopReason::User => write!(f, "Stopped by you"),
            StopReason::CastTimeout => write!(f, "Cast timed out"),
            StopReason::Disconnected => write!(f, "Disconnected from Roblox"),
            StopReason::Fault(message) => write!(f, "Stopped: {message}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_reason_reads_as_a_sentence() {
        assert_eq!(StopReason::Disconnected.to_string(), "Disconnected from Roblox");
        assert_eq!(ReadFault::Gone("the reel GUI").to_string(), "the reel GUI is gone");
    }
}
