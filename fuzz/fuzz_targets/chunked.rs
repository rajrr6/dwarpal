// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Any bytes as a chunked body. The decoder must never panic, never claim
//! more bytes than it was given, never put out more data than came in, and
//! give the same result whether the body arrives at once or in two pieces.

#![no_main]
use dwarpal::fastcore::fuzzing::{chunked, chunked_split};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: (u16, &[u8])| {
    let (at, data) = input;
    let (whole, done, out) = chunked(data);
    if let Ok(n) = whole {
        assert!(n <= data.len());
        assert!(out.len() <= n);
        // Once the body ends, nothing after it is taken.
        if !done {
            assert_eq!(n, data.len());
        }
    }
    let (split, split_done, split_out) = chunked_split(data, at as usize);
    match (whole, split) {
        (Ok(a), Ok(b)) => {
            assert_eq!(a, b);
            assert_eq!(done, split_done);
            assert_eq!(out, split_out);
        }
        (Err(_), Err(_)) => {}
        (a, b) => panic!("one call gave {a:?}, two calls gave {b:?}"),
    }
});
