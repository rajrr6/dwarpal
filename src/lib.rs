// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Dwarpal: a config-driven API gateway with two engines: its own proxy
//! core (`fastcore`, the default) and Cloudflare's Pingora framework.
//!
//! The crate is split so that every decision the gateway makes (which route,
//! which key, whether a request is over its limit) lives in plain Rust code
//! with unit tests, and `fastcore` and `proxy` only wire those decisions into
//! a proxy engine.

pub mod access;
pub mod access_log;
pub mod admin;
pub mod alerts;
pub mod attacks;
pub mod audit;
pub mod auth;
pub mod balance;
pub mod bots;
pub mod cache;
pub mod cacheshare;
pub mod certs;
pub mod cluster;
pub mod config;
pub mod discovery;
pub mod dns;
pub mod extauth;
pub mod fastcore;
pub mod gateway_api;
pub mod grpc;
pub mod grpc_json;
pub mod hmacauth;
pub mod http_client;
pub mod idempotency;
pub mod introspect;
pub mod iplist;
pub mod jwt;
pub mod kube;
pub mod llm;
pub mod logship;
pub mod mcp;
pub mod metrics;
pub mod openapi;
pub mod otel;
pub mod plugins;
pub mod policy;
pub mod portal;
pub mod proxy;
pub mod ratelimit;
pub mod redact;
pub mod router;
pub mod runtime;
pub mod secrets;
pub mod shaping;
pub mod sharedlimit;
pub mod signing;
pub mod slo;
pub mod smtp;
pub mod sso;
pub mod stats;
pub mod terminate;
pub mod transform;
