;; Copyright 2026 The Dwarpal Authors
;; SPDX-License-Identifier: Apache-2.0
;;
;; A minimal Dwarpal plugin (ABI v1): adds security headers to every
;; response and removes the upstream's `server` header. Build it with
;; `wat2wasm security-headers.wat`, or write plugins in any language that
;; compiles to WebAssembly with no imports (Rust: `--target
;; wasm32-unknown-unknown`).

(module
  (memory (export "memory") 1)

  ;; Input goes after the action text; a real plugin would use an allocator.
  (global $heap (mut i32) (i32.const 1024))
  (func (export "dwarpal_alloc") (param $len i32) (result i32)
    (local $ptr i32)
    (local.set $ptr (global.get $heap))
    (global.set $heap (i32.add (global.get $heap) (local.get $len)))
    (local.get $ptr))

  (data (i32.const 0) "{\"set_headers\":[[\"strict-transport-security\",\"max-age=31536000\"],[\"x-content-type-options\",\"nosniff\"]],\"remove_headers\":[\"server\"]}")

  ;; Returns (offset << 32) | length of the action above: offset 0, 131 bytes.
  (func (export "dwarpal_on_response") (param i32 i32) (result i64)
    (i64.const 131)))
