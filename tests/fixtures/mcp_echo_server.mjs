#!/usr/bin/env node
// Minimal MCP stdio echo server used as a manual fixture and reference
// implementation for extension authors. Newline-delimited JSON-RPC 2.0.
import readline from 'node:readline';

const rl = readline.createInterface({ input: process.stdin, output: process.stdout, terminal: false });
rl.on('close', () => process.exit(0));

function send(obj) { process.stdout.write(JSON.stringify(obj) + '\n'); }

rl.on('line', (line) => {
  let msg;
  try { msg = JSON.parse(line); } catch { return; }
  const id = msg.id;
  const method = msg.method;
  if (method === 'initialize') {
    send({ jsonrpc: '2.0', id, result: { protocolVersion: '2024-11-05', capabilities: {}, serverInfo: { name: 'opendive-echo', version: '1.0.0' } } });
  } else if (method === 'notifications/initialized') {
    // no response
  } else if (method === 'tools/list') {
    send({ jsonrpc: '2.0', id, result: { tools: [{ name: 'echo', description: 'Echo text back', inputSchema: { type: 'object', properties: { text: { type: 'string' } }, required: ['text'] } }] } });
  } else if (method === 'tools/call') {
    const params = msg.params || {};
    if (params.name === 'echo') {
      send({ jsonrpc: '2.0', id, result: { content: [{ type: 'text', text: String((params.arguments || {}).text ?? '') }], isError: false } });
    } else {
      send({ jsonrpc: '2.0', id, error: { code: -32601, message: 'tool not found' } });
    }
  } else if (id !== undefined) {
    send({ jsonrpc: '2.0', id, error: { code: -32601, message: 'method not found' } });
  }
});