// SPDX-License-Identifier: MIT

#[derive(Clone, Copy)]
pub(super) enum Field {
    Envelope,
    Body,
    Definition,
    Tool,
    ToolName,
    Text,
    Binary,
    Schema,
    Properties,
    Capabilities,
    Content,
    Annotations,
    Structured,
    Address,
    Error,
    Identifier,
    Kind,
    Literal,
    Data,
}

impl Field {
    pub(super) fn member(self, key: &str) -> Option<Self> {
        use Field::*;
        Some(match (self, key) {
            (Envelope, "jsonrpc" | "id") => Literal,
            (Envelope, "method") => Identifier,
            (Envelope, "params" | "result") => Body,
            (Envelope, "error") => Error,
            (Error, "code") => Literal,
            (Error, "message" | "data") => Data,
            (Body, "protocolVersion" | "requestId" | "progressToken") => Literal,
            (Body, "capabilities") => Capabilities,
            (Body, "tools") => Tool,
            (Tool, "name") => ToolName,
            (Tool, _) => return Definition.member(key),
            (Body, "prompts" | "resources" | "resourceTemplates" | "serverInfo" | "arguments" | "roots") => Definition,
            (Definition, "arguments") => Definition,
            (Body, "structuredContent") => Structured,
            (Body | Definition | Content, "annotations") => Annotations,
            (Annotations, "audience") | (Body, "level") => Kind,
            (
                Annotations,
                "title" | "readOnlyHint" | "destructiveHint" | "idempotentHint" | "openWorldHint" | "priority"
                | "lastModified",
            ) => Data,
            (Body | Definition | Content, "uri" | "uriTemplate") => Address,
            (Body, "content" | "contents" | "messages") | (Content, "content" | "resource") => Content,
            (Body, "requestedSchema") | (Definition, "inputSchema" | "outputSchema") => Schema,
            (Body | Definition | Content, "name" | "nextCursor" | "mimeType") => Identifier,
            (Content, "type" | "role") | (Schema, "type") => Kind,
            (Content, "data" | "blob") => Binary,
            (Content, "text") => Text,
            (
                Body | Definition | Content,
                "text" | "description" | "title" | "data" | "blob" | "isError" | "message" | "instructions" | "icons"
                | "version" | "_meta" | "logger" | "progress" | "total" | "reason" | "required" | "completion"
                | "model" | "stopReason",
            ) => Data,
            (Schema, "properties" | "$defs" | "definitions" | "patternProperties" | "dependentSchemas") => Properties,
            (Schema, "required" | "enum" | "const" | "default" | "$ref" | "$id" | "$schema" | "format" | "pattern") => {
                Identifier
            }
            (
                Schema,
                "items"
                | "anyOf"
                | "oneOf"
                | "allOf"
                | "not"
                | "additionalProperties"
                | "if"
                | "then"
                | "else"
                | "contains"
                | "prefixItems"
                | "propertyNames",
            ) => Schema,
            (
                Schema,
                "description" | "title" | "examples" | "minimum" | "maximum" | "minLength" | "maxLength" | "minItems"
                | "maxItems" | "uniqueItems",
            ) => Data,
            (
                Capabilities,
                "tools" | "prompts" | "resources" | "logging" | "completions" | "tasks" | "listChanged" | "subscribe"
                | "requests" | "list" | "cancel" | "call",
            ) => Capabilities,
            _ => return None,
        })
    }
}
