// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Any text as a config file. Loading must never panic, and a config that
//! loads must save and load back to the same config, so an admin change
//! (which saves the file) never turns a valid config into another one or
//! into one the gateway refuses at its next start.

#![no_main]
use dwarpal::config::Config;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|text: &str| {
    let Ok(cfg) = Config::from_toml(text) else {
        return;
    };
    let saved = cfg.to_toml().expect("a loaded config saves");
    let again = Config::from_toml(&saved)
        .unwrap_or_else(|e| panic!("saved config does not load: {e}\n{saved}"));
    assert_eq!(again, cfg, "saved config reads back differently:\n{saved}");
});
