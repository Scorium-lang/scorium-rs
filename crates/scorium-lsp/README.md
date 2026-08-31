# scorium-lsp

A small stdio language server for `.scor` files. It publishes stable Scorium
syntax diagnostics and provides canonical whole-document formatting.

The server intentionally does not evaluate a document while it is being
edited. Evaluation may execute control flow, resolve includes, and, in the
Rust implementation, run sandboxed Lua. Host-specific schema validation also
belongs to the embedding application rather than a generic editor server.
