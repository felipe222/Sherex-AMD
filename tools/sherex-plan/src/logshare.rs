// SPDX-License-Identifier: GPL-3.0-only
use std::time::{SystemTime, UNIX_EPOCH};

pub fn local_stamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    secs.to_string()
}
