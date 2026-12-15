//! # MCP stdio client
//!
//! A minimal [`McpClient`] speaking the Model Context Protocol over stdio using
//! newline-delimited JSON-RPC 2.0. The client spawns a plugin process, speaks
//! `initialize`/`notifications/initialized`, then supports `tools/list` and
//! `tools/call` with per-request timeouts, cancellation and crash detection.

use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::{Mutex, Notify};
use tracing::trace;

use crate::PluginError;

const PROTOCOL_VERSION: &str = "2024-11-05";
/// Maximum number of bytes accepted in a single JSON-RPC line.
const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;
/// How many recent stderr lines to keep for crash reporting.
const STDERR_TAIL_LIMIT: usize = 50;

/// A lightweight cancellation token.
///
/// Cooperative: call [`CancellationToken::cancel`] from another context and
/// poll [`CancellationToken::is_cancelled`] or await
/// [`CancellationToken::cancelled`] in the operation to stop.
#[derive(Debug, Clone, Default)]
pub struct CancellationToken {
    cancelled: Arc<AtomicBool>,
    notified: Arc<Notify>,
}

impl CancellationToken {
    /// Create a new, not-cancelled token.
    pub fn new() -> Self {
        Self {
            cancelled: Arc::new(AtomicBool::new(false)),
            notified: Arc::new(Notify::new()),
        }
    }

    /// Return `true` if [`cancel`](Self::cancel) has been called.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    /// Cancel the token and wake any waiter on [`cancelled`](Self::cancelled).
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self.notified.notify_waiters();
    }

    /// Wait until the token is cancelled.
    ///
    /// Handles the race where `cancel` is called between the flag check and
    /// awaiting the notifier by re-checking the flag after each notification.
    pub async fn cancelled(&self) {
        if self.is_cancelled() {
            return;
        }
        let mut notified = self.notified.notified();
        loop {
            notified.await;
            if self.is_cancelled() {
                return;
            }
            notified = self.notified.notified();
        }
    }
}

/// A tool advertised by an MCP server via `tools/list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpTool {
    pub name: String,
    pub description: Option<String>,
    pub input_schema: Value,
}

/// The result of an MCP `tools/call` request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpToolResult {
    pub content: Vec<Value>,
    pub is_error: bool,
    pub structured_content: Option<Value>,
}

/// An MCP client connected to a plugin process over stdio.
///
/// All requests are sent on a single stdin stream and responses are read
/// sequentially from stdout, one JSON-RPC message per line. Requests are
/// identified by a monotonically increasing id (starting at 1). Notifications
/// (no id) and requests originating from the server (id + method) are
/// handled inline: server requests are answered with "method not found" and
/// notifications are ignored.
pub struct McpClient {
    stdin: Mutex<Option<ChildStdin>>,
    stdout: tokio::io::BufReader<ChildStdout>,
    child: Mutex<Option<Child>>,
    next_id: AtomicU64,
    request_timeout: Duration,
    stderr_tail: Arc<Mutex<Vec<String>>>,
}

impl McpClient {
    /// Spawn a plugin process and connect to it over stdio.
    ///
    /// `env` contains `KEY` environment variable names (never `KEY=VALUE`
    /// pairs); each is read from the host process environment and, if set,
    /// forwarded to the plugin. `request_timeout` applies to every request
    /// round-trip.
    pub fn spawn(
        command: &str,
        args: &[String],
        env: &[(String, String)],
        timeout: Duration,
    ) -> Result<Self, PluginError> {
        let mut cmd = Command::new(command);
        cmd.args(args);
        for (key, _value) in env {
            if let Ok(value) = std::env::var(key) {
                cmd.env(key, &value);
            }
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = cmd
            .spawn()
            .map_err(|e| PluginError::Spawn(format!("spawn {command}: {e}")))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| PluginError::Spawn("failed to open plugin stdin".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| PluginError::Spawn("failed to open plugin stdout".into()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| PluginError::Spawn("failed to open plugin stderr".into()))?;

        let stderr_tail = Arc::new(Mutex::new(Vec::new()));
        let tail = stderr_tail.clone();
        tokio::spawn(async move {
            // Drain stderr so the pipe never fills and blocks the plugin.
            // Only the last STDERR_TAIL_LIMIT lines are retained, so memory
            // stays bounded regardless of how chatty the plugin is.
            let mut reader = tokio::io::BufReader::new(stderr);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line).await {
                    Ok(0) => break, // EOF
                    Ok(_) => {
                        let entry = line.trim_end().to_string();
                        let mut tail = tail.lock().await;
                        if tail.len() >= STDERR_TAIL_LIMIT {
                            tail.remove(0);
                        }
                        tail.push(entry.clone());
                        drop(tail);
                        trace!(stderr = %entry, "mcp client stderr");
                    }
                    Err(e) => {
                        trace!(error = %e, "mcp client stderr drain ended");
                        break;
                    }
                }
            }
        });

        Ok(Self {
            stdin: Mutex::new(Some(stdin)),
            stdout: tokio::io::BufReader::new(stdout),
            child: Mutex::new(Some(child)),
            next_id: AtomicU64::new(1),
            request_timeout: timeout,
            stderr_tail,
        })
    }

    /// Send a JSON-RPC request and return its `result`, waiting up to the
    /// configured request timeout.
    async fn send_request(&mut self, method: &str, params: Value) -> Result<Value, PluginError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let request = serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        let payload = serde_json::to_string(&request)?;
        self.write_line(&payload).await?;
        self.read_response(id, &CancellationToken::new()).await
    }

    /// Send a JSON-RPC notification (no id, no response expected).
    async fn send_notification(&mut self, method: &str, params: Value) -> Result<(), PluginError> {
        let notification = serde_json::json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        let payload = serde_json::to_string(&notification)?;
        self.write_line(&payload).await
    }

    /// Write a single JSON-RPC line to the plugin's stdin.
    async fn write_line(&mut self, payload: &str) -> Result<(), PluginError> {
        let mut guard = self.stdin.lock().await;
        let stdin = guard
            .as_mut()
            .ok_or_else(|| PluginError::ProcessExited("plugin stdin is closed".into()))?;
        stdin.write_all(payload.as_bytes()).await?;
        stdin.write_all(b"\n").await?;
        stdin.flush().await?;
        Ok(())
    }

    /// Read stdout lines until a response matching `id` arrives, handling
    /// notifications and server requests inline. Respects `cancel`.
    async fn read_response(
        &mut self,
        id: u64,
        cancel: &CancellationToken,
    ) -> Result<Value, PluginError> {
        let mut buf = String::new();
        loop {
            if cancel.is_cancelled() {
                return Err(PluginError::Cancelled);
            }
            buf.clear();
            let read_fut =
                tokio::time::timeout(self.request_timeout, self.stdout.read_line(&mut buf));
            let n = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(PluginError::Cancelled),
                res = read_fut => res.map_err(|_| PluginError::Timeout(format!("timeout waiting for JSON-RPC response {id}")))?,
            };
            let n = n.map_err(|e| PluginError::Io(e.to_string()))?;
            if n == 0 {
                let tail = self.stderr_tail.lock().await.join("\n");
                let detail = if tail.is_empty() {
                    String::new()
                } else {
                    format!("\nstderr:\n{tail}")
                };
                return Err(PluginError::ProcessExited(format!(
                    "plugin process exited while waiting for response {id}{detail}"
                )));
            }
            if buf.len() > MAX_LINE_BYTES {
                return Err(PluginError::Protocol(format!(
                    "JSON-RPC line exceeded {MAX_LINE_BYTES} bytes"
                )));
            }
            let line = buf.trim_end();
            if line.is_empty() {
                continue;
            }
            let value: Value = serde_json::from_str(line)
                .map_err(|e| PluginError::Parse(format!("invalid JSON-RPC line '{line}': {e}")))?;

            let is_response_to_us = value.get("id").and_then(|i| i.as_u64()) == Some(id);
            if is_response_to_us {
                if let Some(error) = value.get("error") {
                    return Err(PluginError::Protocol(format!(
                        "JSON-RPC error from plugin: {error}"
                    )));
                }
                return Ok(value.get("result").cloned().unwrap_or(Value::Null));
            }

            // Notification (no id): ignore.
            if value.get("id").is_none() {
                continue;
            }

            // Server request (id + method): answer "method not found" and
            // keep waiting for our response.
            if value.get("method").is_some() {
                let req_id = value.get("id").cloned().unwrap_or(Value::Null);
                let reply = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": { "code": -32601, "message": "method not found" },
                });
                let _ = self.write_line(&serde_json::to_string(&reply)?).await;
            }
        }
    }

    /// Perform the MCP `initialize` handshake, then send
    /// `notifications/initialized`.
    pub async fn initialize(
        &mut self,
        client_name: &str,
        client_version: &str,
    ) -> Result<Value, PluginError> {
        let result = self
            .send_request(
                "initialize",
                serde_json::json!({
                    "protocolVersion": PROTOCOL_VERSION,
                    "capabilities": {},
                    "clientInfo": { "name": client_name, "version": client_version },
                }),
            )
            .await?;
        self.send_notification("notifications/initialized", serde_json::json!({}))
            .await?;
        Ok(result)
    }

    /// List the tools exposed by the plugin.
    pub async fn list_tools(&mut self) -> Result<Vec<McpTool>, PluginError> {
        let result = self.send_request("tools/list", Value::Null).await?;
        let array = result
            .get("tools")
            .and_then(|t| t.as_array())
            .ok_or_else(|| {
                PluginError::Protocol("tools/list response missing 'tools' array".into())
            })?;
        let mut tools = Vec::with_capacity(array.len());
        for entry in array {
            let name = entry
                .get("name")
                .and_then(|n| n.as_str())
                .ok_or_else(|| PluginError::Protocol("tool missing 'name'".into()))?
                .to_string();
            let description = entry
                .get("description")
                .and_then(|d| d.as_str())
                .map(|s| s.to_string());
            let input_schema = entry
                .get("inputSchema")
                .cloned()
                .unwrap_or(Value::Object(Default::default()));
            tools.push(McpTool {
                name,
                description,
                input_schema,
            });
        }
        Ok(tools)
    }

    /// Call a tool on the plugin, honouring `cancel` and the request timeout.
    ///
    /// If cancelled, returns [`PluginError::Cancelled`] and leaves the client
    /// usable for subsequent calls.
    pub async fn call_tool(
        &mut self,
        name: &str,
        arguments: Value,
        cancel: &CancellationToken,
    ) -> Result<McpToolResult, PluginError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let request = serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": name, "arguments": arguments },
        });
        let payload = serde_json::to_string(&request)?;
        self.write_line(&payload).await?;

        let result = self.read_response(id, cancel).await?;

        let content = result
            .get("content")
            .and_then(|c| c.as_array())
            .cloned()
            .unwrap_or_default();
        let is_error = result
            .get("isError")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let structured_content = result.get("structuredContent").cloned();
        Ok(McpToolResult {
            content,
            is_error,
            structured_content,
        })
    }

    /// Gracefully shut down the client: close stdin, wait for the process to
    /// exit (up to the request timeout) and kill it if it is still running.
    pub async fn shutdown(mut self) -> Result<(), PluginError> {
        // Close stdin so the plugin sees EOF and can exit on its own.
        {
            let stdin = self.stdin.lock().await.take();
            if let Some(mut stdin) = stdin {
                let _ = stdin.shutdown().await;
                drop(stdin);
            }
        }

        let mut child = self.child.lock().await.take().ok_or_else(|| {
            PluginError::ProcessExited("plugin child handle already taken".into())
        })?;
        let wait_timeout = self.request_timeout;
        match tokio::time::timeout(wait_timeout, child.wait()).await {
            Ok(_) => Ok(()),
            Err(_) => {
                trace!("plugin did not exit in time, killing");
                let _ = child.start_kill();
                let _ = child.wait().await;
                Err(PluginError::Timeout(
                    "plugin did not exit during shutdown".into(),
                ))
            }
        }
    }
}

/// Load a manifest and spawn + initialize an MCP client for it.
///
/// Convenience wrapper used by tests and the host layer. `command`/`args` are
/// taken from the manifest's [`crate::manifest::PluginEntry::StdioMcp`] entry;
/// `env` allowlist entries are forwarded from the host environment.
pub async fn spawn_and_initialize(
    manifest: &crate::manifest::PluginManifest,
    client_name: &str,
    client_version: &str,
    timeout: Duration,
) -> Result<McpClient, PluginError> {
    let (command, args, env) = match &manifest.entry {
        crate::manifest::PluginEntry::StdioMcp {
            command, args, env, ..
        } => (command, args, env),
    };
    let env_pairs: Vec<(String, String)> = env
        .iter()
        .map(|name| (name.clone(), String::new()))
        .collect();
    let mut client = McpClient::spawn(command, args, &env_pairs, timeout)?;
    client.initialize(client_name, client_version).await?;
    Ok(client)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn is_node_available() -> bool {
        std::process::Command::new("node")
            .arg("--version")
            .output()
            .is_ok()
    }

    /// Write a small MCP stdio server to `path` implementing initialize,
    /// tools/list, tools/call (echo + a failing tool + a slow tool).
    fn write_echo_server(path: &std::path::Path) {
        std::fs::write(
            path,
            r#"#!/usr/bin/env node
import readline from 'node:readline';
const rl = readline.createInterface({ input: process.stdin, output: process.stdout, terminal: false });
rl.on('close', () => process.exit(0));

function send(obj) { process.stdout.write(JSON.stringify(obj) + '\n'); }

let initialized = false;

rl.on('line', (line) => {
    let msg;
    try { msg = JSON.parse(line); } catch { return; }
    const id = msg.id;
    const method = msg.method;

    if (method === 'initialize') {
        send({ jsonrpc: '2.0', id, result: {
            protocolVersion: '2024-11-05',
            capabilities: {},
            serverInfo: { name: 'echo', version: '1.0.0' }
        }});
    } else if (method === 'notifications/initialized') {
        initialized = true;
    } else if (method === 'tools/list') {
        send({ jsonrpc: '2.0', id, result: {
            tools: [
                { name: 'echo', description: 'echo back text', inputSchema: { type: 'object', properties: { text: { type: 'string' } } } },
                { name: 'fail', description: 'always fails', inputSchema: { type: 'object' } },
                { name: 'slow', description: 'slow tool', inputSchema: { type: 'object' } },
            ]
        }});
    } else if (method === 'tools/call') {
        const params = msg.params || {};
        const name = params.name;
        const toolArgs = params.arguments || {};
        if (name === 'echo') {
            send({ jsonrpc: '2.0', id, result: { content: [{ type: 'text', text: toolArgs.text ?? '' }], isError: false } });
        } else if (name === 'fail') {
            send({ jsonrpc: '2.0', id, result: { content: [{ type: 'text', text: 'boom' }], isError: true } });
        } else if (name === 'slow') {
            setTimeout(() => {
                send({ jsonrpc: '2.0', id, result: { content: [{ type: 'text', text: 'done' }], isError: false } });
            }, 10000);
        } else {
            send({ jsonrpc: '2.0', id, error: { code: -32601, message: 'method not found' } });
        }
    } else if (id !== undefined) {
        // unknown request -> method not found
        send({ jsonrpc: '2.0', id, error: { code: -32601, message: 'method not found' } });
    }
});
"#.as_bytes(),
        )
        .unwrap();
    }

    /// Write a server that exits immediately without speaking JSON-RPC.
    fn write_crashing_server(path: &std::path::Path) {
        std::fs::write(path, b"process.exit(1);\n").unwrap();
    }

    async fn client_with_echo_server() -> (McpClient, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let server = dir.path().join("server.mjs");
        write_echo_server(&server);
        let mut client = McpClient::spawn(
            "node",
            &[server.to_string_lossy().into()],
            &[],
            Duration::from_secs(10),
        )
        .expect("spawn echo server");
        client
            .initialize("test-client", "1.0.0")
            .await
            .expect("initialize");
        (client, dir)
    }

    #[tokio::test]
    async fn initialize_and_list_tools() {
        let (mut client, _dir) = client_with_echo_server().await;
        let tools = client.list_tools().await.expect("list tools");
        let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, vec!["echo", "fail", "slow"]);
        assert_eq!(tools[0].description.as_deref(), Some("echo back text"));
        assert!(tools[0].input_schema.is_object());
    }

    #[tokio::test]
    async fn call_echo_tool() {
        let (mut client, _dir) = client_with_echo_server().await;
        let result = client
            .call_tool(
                "echo",
                json!({ "text": "hello" }),
                &CancellationToken::new(),
            )
            .await
            .expect("call echo");
        assert!(!result.is_error);
        assert_eq!(result.content[0]["text"], "hello");
    }

    #[tokio::test]
    async fn call_tool_reports_is_error() {
        let (mut client, _dir) = client_with_echo_server().await;
        let result = client
            .call_tool("fail", json!({}), &CancellationToken::new())
            .await
            .expect("call fail");
        assert!(result.is_error);
    }

    #[tokio::test]
    async fn unknown_tool_is_protocol_error() {
        let (mut client, _dir) = client_with_echo_server().await;
        let err = client
            .call_tool("nope", json!({}), &CancellationToken::new())
            .await
            .unwrap_err();
        assert!(matches!(err, PluginError::Protocol(_)));
    }

    #[tokio::test]
    async fn timeout_uses_short_duration() {
        let (mut client, _dir) = client_with_echo_server().await;
        // slow tool takes 10 s; give it 100 ms.
        let mut short = McpClient {
            stdin: client.stdin,
            stdout: client.stdout,
            child: client.child,
            next_id: client.next_id,
            request_timeout: Duration::from_millis(100),
            stderr_tail: client.stderr_tail,
        };
        let err = short
            .call_tool("slow", json!({}), &CancellationToken::new())
            .await
            .unwrap_err();
        assert!(matches!(err, PluginError::Timeout(_)));
    }

    #[tokio::test]
    async fn cancellation() {
        let (mut client, _dir) = client_with_echo_server().await;
        let cancel = CancellationToken::new();
        let cancel2 = cancel.clone();
        let handle = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(150)).await;
            cancel2.cancel();
        });
        let err = client
            .call_tool("slow", json!({}), &cancel)
            .await
            .unwrap_err();
        handle.await.unwrap();
        assert!(matches!(err, PluginError::Cancelled));
        // Client still usable after cancellation.
        let result = client
            .call_tool(
                "echo",
                json!({ "text": "after cancel" }),
                &CancellationToken::new(),
            )
            .await
            .expect("call after cancel");
        assert_eq!(result.content[0]["text"], "after cancel");
    }

    #[tokio::test]
    async fn crash_detection() {
        if !is_node_available() {
            eprintln!("skip: node not available");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let server = dir.path().join("crash.mjs");
        write_crashing_server(&server);
        let mut client = McpClient::spawn(
            "node",
            &[server.to_string_lossy().into()],
            &[],
            Duration::from_secs(5),
        )
        .expect("spawn crash server");
        let err = client.initialize("c", "1").await.unwrap_err();
        assert!(matches!(err, PluginError::ProcessExited(_)));
    }

    #[tokio::test]
    async fn shutdown_closes_client() {
        let (mut client, _dir) = client_with_echo_server().await;
        // Rebuild an owned client for shutdown by cloning fields is not possible;
        // instead spawn a fresh one and shut it down.
        let dir = tempfile::tempdir().unwrap();
        let server = dir.path().join("server.mjs");
        write_echo_server(&server);
        let mut client = McpClient::spawn(
            "node",
            &[server.to_string_lossy().into()],
            &[],
            Duration::from_secs(5),
        )
        .expect("spawn");
        client.initialize("c", "1").await.expect("init");
        client.shutdown().await.expect("shutdown");
    }

    #[tokio::test]
    async fn spawn_and_initialize_wiring() {
        if !is_node_available() {
            eprintln!("skip: node not available");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let manifest_dir = dir.path().join("plugin");
        std::fs::create_dir_all(&manifest_dir).unwrap();
        let server = manifest_dir.join("server.mjs");
        write_echo_server(&server);
        std::fs::write(
            manifest_dir.join("plugin.json"),
            serde_json::to_string(&crate::manifest::PluginManifest {
                schema_version: crate::manifest::SCHEMA_VERSION,
                id: "com.example.echo".into(),
                name: "Echo".into(),
                version: "1.0.0".into(),
                description: "echo plugin".into(),
                author: None,
                homepage: None,
                license: None,
                permissions: Default::default(),
                entry: crate::manifest::PluginEntry::StdioMcp {
                    command: "node".into(),
                    args: vec![server.to_string_lossy().to_string()],
                    env: vec![],
                },
                tools: vec![],
            })
            .unwrap(),
        )
        .unwrap();
        let manifest = crate::manifest::load_manifest(&manifest_dir.join("plugin.json")).unwrap();
        let mut client = spawn_and_initialize(&manifest, "tc", "1", Duration::from_secs(5))
            .await
            .expect("spawn and initialize");
        let tools = client.list_tools().await.expect("list tools");
        assert_eq!(tools.len(), 3);
        client.shutdown().await.expect("shutdown");
    }
}
