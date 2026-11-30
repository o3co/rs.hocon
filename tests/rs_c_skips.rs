// Copyright 2026 1o1 Co. Ltd.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0

//! A release must not ship while a §10.3 case is skipped (see
//! `common/rs_c.rs`): rs-C ports the limits and empties the table.

#[path = "common/rs_c.rs"]
mod rs_c;

#[test]
fn rs_c_skips_block_a_release() {
    assert!(
        rs_c::RS_C_SKIPPED.is_empty() || env!("CARGO_PKG_VERSION") == rs_c::DEVELOP_VERSION,
        "version {} with {} case(s) still skipped for the §10.3 port (rs-C): {:?} — rs-C \
         must merge before a release",
        env!("CARGO_PKG_VERSION"),
        rs_c::RS_C_SKIPPED.len(),
        rs_c::RS_C_SKIPPED
            .iter()
            .map(|(n, _)| *n)
            .collect::<Vec<_>>()
    );
}

#[test]
fn rs_c_skips_are_unique_and_explained() {
    let mut names: Vec<&str> = rs_c::RS_C_SKIPPED.iter().map(|(n, _)| *n).collect();
    names.sort_unstable();
    let n = names.len();
    names.dedup();
    assert_eq!(names.len(), n, "a case is listed twice");
    assert!(rs_c::RS_C_SKIPPED.iter().all(|(_, why)| !why.is_empty()));
}
