// SPDX-License-Identifier: MIT

#[derive(Clone, Copy)]
pub(super) enum Field {
    Envelope,
    Body,
    Definition,
    Tool,
    ToolName,
    Server,
    ServerName,
    Text,
    Binary,
    Schema,
    Dialect,
    Properties,
    Capabilities,
    Content,
    Annotations,
    Structured,
    Address,
    Error,
    Identifier,
    Choice,
    Reference,
    Typed,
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
            (Body, "serverInfo") => Server,
            (Server, "name") => ServerName,
            (Tool | Server, _) => return Definition.member(key),
            (Body, "prompts" | "resources" | "resourceTemplates" | "arguments" | "roots") => Definition,
            (Definition, "arguments") => Definition,
            (Body, "structuredContent") => Structured,
            (Body | Definition | Content, "annotations") => Annotations,
            (Annotations, "audience") | (Body, "level") => Kind,
            (Annotations, "title" | "lastModified") => Data,
            (Annotations, "readOnlyHint" | "destructiveHint" | "idempotentHint" | "openWorldHint" | "priority")
            | (Body, "isError" | "progress" | "total")
            | (Definition, "required") => Typed,
            (Body | Definition | Content, "uri" | "uriTemplate") => Address,
            (Body, "content" | "contents" | "messages") | (Content, "content" | "resource") => Content,
            (Body, "requestedSchema") | (Definition, "inputSchema" | "outputSchema") => Schema,
            (Body | Definition | Content, "name" | "nextCursor" | "mimeType") => Identifier,
            (Content, "type" | "role") | (Schema, "type") => Kind,
            (Content, "data" | "blob") => Binary,
            (Content, "text") => Text,
            (
                Body | Definition | Content,
                "text" | "description" | "title" | "data" | "blob" | "message" | "instructions" | "icons" | "version"
                | "_meta" | "logger" | "reason" | "completion" | "model" | "stopReason",
            ) => Data,
            (Schema, "properties" | "$defs" | "definitions" | "patternProperties" | "dependentSchemas") => Properties,
            (Schema, "$schema") => Dialect,
            (Schema, "required" | "enum" | "const" | "default" | "format" | "pattern") => Choice,
            (Schema, "$ref") => Reference,
            (Schema, "$id") => Identifier,
            (
                Schema,
                "items"
                | "anyOf"
                | "oneOf"
                | "allOf"
                | "not"
                | "additionalProperties"
                | "additionalItems"
                | "unevaluatedProperties"
                | "unevaluatedItems"
                | "if"
                | "then"
                | "else"
                | "contains"
                | "prefixItems"
                | "propertyNames",
            ) => Schema,
            (Schema, "description" | "title" | "examples") => Data,
            (
                Schema,
                "minimum" | "maximum" | "exclusiveMinimum" | "exclusiveMaximum" | "multipleOf" | "minLength"
                | "maxLength" | "minItems" | "maxItems" | "uniqueItems" | "minProperties" | "maxProperties"
                | "minContains" | "maxContains" | "nullable" | "deprecated" | "readOnly" | "writeOnly",
            ) => Typed,
            (
                Capabilities,
                "tools" | "prompts" | "resources" | "logging" | "completions" | "tasks" | "listChanged" | "subscribe"
                | "requests" | "list" | "cancel" | "call",
            ) => Capabilities,
            _ => return None,
        })
    }
}

pub(super) fn standard_dialect(text: &str) -> bool {
    let url = text.strip_suffix('#').unwrap_or(text);
    let Some(name) = url
        .strip_prefix("https://json-schema.org/")
        .or_else(|| url.strip_prefix("http://json-schema.org/"))
    else {
        return false;
    };
    matches!(
        name,
        "schema"
            | "draft-04/schema"
            | "draft-06/schema"
            | "draft-07/schema"
            | "draft/2019-09/schema"
            | "draft/2020-12/schema"
    )
}
