// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0
//
// Dashboard pages for the portal, LLM routes, plugins and the extra
// settings. Loaded after app.js and uses its helpers (api, toast, cell,
// button, fill, $, state). Each entry of window.dwarpalPages loads its tab
// when the tab is shown. Plain JavaScript; all data goes in with
// textContent, never as HTML.
"use strict";

window.dwarpalPages = {
  portal: async () => {},
  llm: async () => {},
  plugins: async () => {},
  settings: async () => {},
};
