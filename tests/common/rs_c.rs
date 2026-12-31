// Copyright 2026 1o1 Co. Ltd.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0

//! The §10.3 resolution limits (xx.hocon resolution-model §10.3) are not
//! ported yet: that is rs-C. Until then develop has **no general limit** on
//! the work a resolve does after a cycle break, and rs-C must merge before
//! any release is cut from develop.
//!
//! [`RS_C_SKIPPED`] lists every case that is not run until then, by name,
//! each because theory says it does unbounded (or not cheaply bounded) work
//! without the limits. [`RS_C_GAPS`] lists the cases that run as typed gaps
//! under [`RS_C_LIMITS`] (they finish, with a value where a limit stops
//! them). rs-C empties both; `rs_c_skips_block_a_release`
//! (tests/rs_c_skips.rs) fails once the package version moves past
//! [`DEVELOP_VERSION`] with either non-empty, so no release ships with a
//! limit case skipped or gapped. Each runner checks that its RS_C_LIMITS
//! gaps are exactly the ones listed here.
//!
//! Include with `#[path = "common/rs_c.rs"] mod rs_c;`.

#![allow(dead_code)]

/// The reason of every gap that waits for the §10.3 port.
pub const RS_C_LIMITS: &str = "§10.3 port: rs-C";

/// The package version on develop when the table was written.
pub const DEVELOP_VERSION: &str = "1.10.0";

/// Cases not run until rs-C: (name, why theory says they cannot run
/// without the limits). Names are `group/id` for a corpus fixture, the
/// record name for a model-corpora record, and `test file::test` for a test.
pub const RS_C_SKIPPED: &[(&str, &str)] = &[
    (
        "resolution-model/rv140",
        "dense5: five keys each reading all five, written twice; 424,733 lookups after the \
         first cycle break (the model needs ~3 s without the limits); its memo and views \
         grow with them — not cheaply bounded",
    ),
    (
        "duplicate_0083",
        "a 6-key ring, each key six optional reads of the next, written twice: the string \
         multiplies ×6 per key (§10.3 doubling ring); unlike the ×4 rings of the same \
         family, which run as typed gaps, its size is not cheaply bounded",
    ),
    (
        "duplicate_0128",
        "a 5-key ×6 multiplying ring written twice (§10.3 doubling ring)",
    ),
    (
        "duplicate_0412",
        "a 5-key ×6 multiplying ring written twice (§10.3 doubling ring)",
    ),
    (
        "issue199_optional_cycle_reentry::issue199_runaway_nested_cycle_is_an_error",
        "a cycle through nested objects that builds an exponentially large value; it \
         passed only by the old value budget (rs#199)",
    ),
    (
        "issue199_optional_cycle_reentry::issue199_doubling_rings_are_an_error",
        "16-key array and string rings written twice, doubling per lap (2^16 laps); they \
         passed only by the old value budget (rs#199)",
    ),
    (
        "issue199_optional_cycle_reentry::issue199_post_cut_resource_bounds",
        "a dense 10-key cycle written twice (far past dense5's 424,733 lookups) and a \
         doubling string ring; they passed only by the old work and value budgets (rs#199)",
    ),
];

/// Cases that run as typed gaps under [`RS_C_LIMITS`]: `group/id` for a
/// corpus fixture (its gap in tests/conformance_corpus.rs), the record name
/// for a model-corpora record (its gap in tests/model_corpora.rs).
pub const RS_C_GAPS: &[&str] = &[
    "resolution-model/rv142",
    "resolution-model/rv147",
    "resolution-model/rv149",
    "duplicate_0475",
    "duplicate_0721",
    "duplicate_0745",
    "duplicate_0887",
];

/// Whether `name` waits for rs-C (and is not run).
pub fn skipped(name: &str) -> bool {
    RS_C_SKIPPED.iter().any(|(n, _)| *n == name)
}
