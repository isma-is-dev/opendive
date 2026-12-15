//! # companion-plugins
//!
//! Versioned extension manifests, manifest validation, a plugin registry, and a
//! real MCP (Model Context Protocol) stdio client plus host for launching and
//! talking to plugin processes.
//!
//! # Structure
//!
//! - [`manifest`] — [`PluginManifest`] with [`SCHEMA_VERSION`] validation and
//!   [`PluginError`].
//! - [`registry`] — [`PluginRegistry`]: loads manifests from directories,
//!   validates tool calls, builds OpenAI-style tool specs and parses qualified
//!   tool names.
//! - [`mcp`] — [`McpClient`]: a newline-delimited JSON-RPC 2.0 client over
//!   stdio, with timeouts, cancellation and crash detection.
//! - [`host`] — [`PluginHost`]: lazily spawns and caches one MCP client per
//!   plugin id, with an environment allowlist.

pub mod manifest;
pub mod mcp;
pub mod registry;

pub use manifest::{
    PluginEntry, PluginError, PluginManifest, PluginPermissions, PluginToolDecl, SCHEMA_VERSION,
};
pub use mcp::{CancellationToken, McpClient, McpTool, McpToolResult};
pub use registry::PluginRegistry;
