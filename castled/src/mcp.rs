//! MCP: an AI assistant uses Castle with exactly the rights of the person who signed it in.
//!
//! One door, `POST /api/v1/mcp`, speaks MCP's JSON-RPC (the "streamable HTTP" transport,
//! answered as plain JSON, no event stream). The AI carries a session like any device.
//! Every tool is a read, and each is answered by the box's own GET call with the same
//! session, which checks it all again: a member's AI sees what the member sees and nothing
//! more, an admin's what the admin sees. Nothing here changes anything on the box.

use axum::{
    Router,
    body::{Body, Bytes, to_bytes},
    http::{HeaderMap, Method, Request, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::{Map, Value, json};
use tower::ServiceExt;

/// Where the door is, under /api/v1.
pub const PATH: &str = "/mcp";
/// The largest message an AI may send: a tool call is a few lines.
pub const MAX_REQUEST: usize = 64 * 1024;
/// The largest answer a tool hands back. A bigger one is refused with a hint to narrow it,
/// rather than cut off in the middle where the AI could misread it as whole.
const MAX_ANSWER: usize = 256 * 1024;
/// MCP versions this door speaks, newest first.
const VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

const INSTRUCTIONS: &str = "Castle is a home server. These tools only read: folders in the vault, \
the box's own drives, names found on a drive, words inside text files, the calendar and the box's health. \
Paths are as Castle shows them: a vault path like `People/owner/Notes`, a drive path as `/host/drives` lists it.";

#[derive(Clone, Copy)]
enum Kind {
    Text,
    Number,
}

struct Param {
    name: &'static str,
    kind: Kind,
    required: bool,
    about: &'static str,
}

struct Tool {
    name: &'static str,
    title: &'static str,
    about: &'static str,
    /// The box's own GET call that answers it.
    call: &'static str,
    /// Members may use it (the box checks again either way).
    members: bool,
    params: &'static [Param],
}

const PATH_PARAM: Param = Param { name: "path", kind: Kind::Text, required: false, about: "The folder; empty for the top." };

const TOOLS: [Tool; 11] = [
    Tool {
        name: "list_folder",
        title: "List a vault folder",
        about: "Lists the files and folders in a folder of the Castle vault (your own folder, shared spaces, and for admins everything).",
        call: "/list",
        members: true,
        params: &[PATH_PARAM],
    },
    Tool {
        name: "list_drives",
        title: "List the box's drives",
        about: "Lists the drives and folders of the box itself, with their size, room left and whether they are view only.",
        call: "/host/drives",
        members: false,
        params: &[],
    },
    Tool {
        name: "list_drive_folder",
        title: "List a folder on a drive",
        about: "Lists the files and folders in a folder on one of the box's drives (a path from list_drives).",
        call: "/host/list",
        members: false,
        params: &[Param { name: "path", kind: Kind::Text, required: true, about: "The folder, as list_drives or an earlier listing gave it." }],
    },
    Tool {
        name: "search_names",
        title: "Find files by name",
        about: "Finds files and folders whose name holds the words given, anywhere on the drive the folder is on. Names only, not what is inside files.",
        call: "/host/search",
        members: false,
        params: &[
            Param { name: "q", kind: Kind::Text, required: true, about: "Words in the name." },
            Param { name: "path", kind: Kind::Text, required: true, about: "A folder on the drive to search (from list_drives)." },
        ],
    },
    Tool {
        name: "search_text",
        title: "Search inside vault files",
        about: "Finds text files in the Castle vault (notes, lists, subtitles, code, anything kept as plain text) that hold every word given, with the lines they are on. Reads at most a few thousand files a search: when the answer says complete is false, search a smaller folder.",
        call: "/find/text",
        members: true,
        params: &[
            Param { name: "q", kind: Kind::Text, required: true, about: "Words that must all be in the file (each of two letters or more)." },
            Param { name: "path", kind: Kind::Text, required: false, about: "A vault folder to look in; empty for everything you may open." },
        ],
    },
    Tool {
        name: "search_drive_text",
        title: "Search inside files on a drive",
        about: "Finds text files under a folder on one of the box's drives that hold every word given, with the lines they are on. Reads at most a few thousand files a search: when the answer says complete is false, search a smaller folder.",
        call: "/host/find/text",
        members: false,
        params: &[
            Param { name: "q", kind: Kind::Text, required: true, about: "Words that must all be in the file (each of two letters or more)." },
            Param { name: "path", kind: Kind::Text, required: true, about: "The folder to look under (from list_drives or a listing)." },
        ],
    },
    Tool {
        name: "calendar_upcoming",
        title: "What is coming up",
        about: "The signed-in person's calendar events coming up, soonest first.",
        call: "/calendar/upcoming",
        members: true,
        params: &[
            Param { name: "days", kind: Kind::Number, required: false, about: "How many days ahead to look (default 7, at most 60)." },
            Param { name: "limit", kind: Kind::Number, required: false, about: "At most this many events (default 5, at most 50)." },
        ],
    },
    Tool {
        name: "list_phones",
        title: "Phones docked to the box",
        about: "The Android phones plugged into the box: serial, name, battery, whether the screen is on and locked, and how long ago a person last touched each one.",
        call: "/docked",
        members: false,
        params: &[],
    },
    Tool {
        name: "phone_screen_words",
        title: "What a docked phone shows",
        about: "What is on a docked phone's screen right now, in words, as a screen reader would say it: the app in front, then each piece of text, label and button top to bottom, with the x and y of its middle in screen pixels. Reads only; it taps nothing.",
        call: "/docked/words",
        members: false,
        params: &[Param { name: "serial", kind: Kind::Text, required: true, about: "The phone's serial, from list_phones." }],
    },
    Tool {
        name: "phone_tasks",
        title: "A docked phone's tasks",
        about: "The tasks a docked phone runs on its own (Automation Stable > Docked phones > Tasks): each task's name and its line for the phone's shell, whether they start again when done, whether they run on the phone now, and the last lines they printed. Reads only; it starts and stops nothing.",
        call: "/docked/tasks",
        members: false,
        params: &[Param { name: "serial", kind: Kind::Text, required: true, about: "The phone's serial, from list_phones." }],
    },
    Tool {
        name: "box_health",
        title: "How the box is doing",
        about: "The box's processor, memory, drives and network right now.",
        call: "/system",
        members: false,
        params: &[],
    },
];

/// Answers one MCP message. `tools` is the box's own router behind the sign-in check;
/// `admin` is whether the caller is one (to list only the tools they may use).
pub async fn handle(tools: Router, headers: &HeaderMap, body: &Bytes, origins: &[&str], admin: bool) -> Response {
    // A web page must not reach this door from someone's browser (DNS rebinding): an
    // Origin that is not one of Castle's own apps is refused. AI clients send none.
    if let Some(origin) = headers.get(header::ORIGIN) {
        if !origin.to_str().is_ok_and(|o| origins.contains(&o)) {
            return (StatusCode::FORBIDDEN, "not from this origin").into_response();
        }
    }
    if let Some(version) = headers.get("mcp-protocol-version") {
        if !version.to_str().is_ok_and(|v| VERSIONS.contains(&v)) {
            return (StatusCode::BAD_REQUEST, "unsupported MCP protocol version").into_response();
        }
    }
    let message: Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(_) => return reply(StatusCode::BAD_REQUEST, error(Value::Null, -32700, "not JSON")),
    };
    let Some(message) = message.as_object() else {
        // Batches went out of MCP in 2025-06-18; one message at a time.
        return reply(StatusCode::BAD_REQUEST, error(Value::Null, -32600, "send one message at a time"));
    };
    let Some(method) = message.get("method").and_then(Value::as_str) else {
        // A client's answer to something the box asked: the box asks nothing.
        return StatusCode::ACCEPTED.into_response();
    };
    let Some(id) = message.get("id").cloned() else {
        // A notification (initialized, cancelled): nothing to answer.
        return StatusCode::ACCEPTED.into_response();
    };
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let auth = headers.get(header::AUTHORIZATION).cloned();
    let answer = match method {
        "initialize" => Ok(initialize(&params)),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": TOOLS.iter().filter(|t| admin || t.members).map(described).collect::<Vec<_>>() })),
        "tools/call" => call(tools, auth, &params).await,
        _ => Err((-32601, format!("no method {method}"))),
    };
    match answer {
        Ok(result) => reply(StatusCode::OK, json!({ "jsonrpc": "2.0", "id": id, "result": result })),
        Err((code, msg)) => reply(StatusCode::OK, error(id, code, &msg)),
    }
}

fn initialize(params: &Value) -> Value {
    let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or("");
    let version = VERSIONS.iter().find(|v| **v == asked).copied().unwrap_or(VERSIONS[0]);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": { "name": "castle", "title": "Castle", "version": env!("CARGO_PKG_VERSION") },
        "instructions": INSTRUCTIONS,
    })
}

fn described(tool: &Tool) -> Value {
    let mut properties = Map::new();
    for p in tool.params {
        let kind = match p.kind {
            Kind::Text => "string",
            Kind::Number => "integer",
        };
        properties.insert(p.name.into(), json!({ "type": kind, "description": p.about }));
    }
    let required: Vec<&str> = tool.params.iter().filter(|p| p.required).map(|p| p.name).collect();
    json!({
        "name": tool.name,
        "title": tool.title,
        "description": tool.about,
        "inputSchema": { "type": "object", "properties": properties, "required": required, "additionalProperties": false },
        "annotations": { "title": tool.title, "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false },
    })
}

type Outcome = Result<Value, (i64, String)>;

async fn call(tools: Router, auth: Option<axum::http::HeaderValue>, params: &Value) -> Outcome {
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let Some(tool) = TOOLS.iter().find(|t| t.name == name) else {
        return Err((-32602, format!("no tool {name}")));
    };
    let empty = Map::new();
    let args = match params.get("arguments") {
        None | Some(Value::Null) => &empty,
        Some(Value::Object(m)) => m,
        Some(_) => return Ok(failed("arguments must be an object")),
    };
    let query = match query_of(tool, args) {
        Ok(q) => q,
        Err(msg) => return Ok(failed(&msg)),
    };
    let uri = if query.is_empty() { tool.call.to_string() } else { format!("{}?{query}", tool.call) };
    let mut req = Request::builder().method(Method::GET).uri(uri);
    if let Some(auth) = auth {
        req = req.header(header::AUTHORIZATION, auth);
    }
    let Ok(req) = req.body(Body::empty()) else {
        return Ok(failed("that call could not be made"));
    };
    let res = match tools.oneshot(req).await {
        Ok(res) => res,
        Err(never) => match never {},
    };
    let status = res.status();
    let Ok(bytes) = to_bytes(res.into_body(), MAX_ANSWER).await else {
        return Ok(failed("the answer is too large: ask for a smaller folder or narrower words"));
    };
    let text = String::from_utf8_lossy(&bytes).to_string();
    if status.is_success() {
        Ok(json!({ "content": [{ "type": "text", "text": text }], "isError": false }))
    } else {
        // The box's own reason, e.g. {"error":"only an admin can do that"}.
        let reason = serde_json::from_str::<Value>(&text).ok().and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_string)).unwrap_or(text);
        Ok(failed(&format!("Castle answered {}: {reason}", status.as_u16())))
    }
}

/// A tool's arguments as the query of its GET call; unknown or wrongly typed ones are refused.
fn query_of(tool: &Tool, args: &Map<String, Value>) -> Result<String, String> {
    for key in args.keys() {
        if !tool.params.iter().any(|p| p.name == key) {
            return Err(format!("{} takes no {key}", tool.name));
        }
    }
    let mut parts = Vec::new();
    for p in tool.params {
        let value = match (args.get(p.name), p.kind) {
            (None | Some(Value::Null), _) if p.required => return Err(format!("{} needs {}", tool.name, p.name)),
            (None | Some(Value::Null), _) => continue,
            (Some(Value::String(s)), Kind::Text) => s.clone(),
            (Some(Value::Number(n)), Kind::Number) if n.as_u64().is_some() => n.to_string(),
            (Some(_), Kind::Text) => return Err(format!("{} must be text", p.name)),
            (Some(_), Kind::Number) => return Err(format!("{} must be a whole number", p.name)),
        };
        parts.push(format!("{}={}", p.name, encode(&value)));
    }
    Ok(parts.join("&"))
}

/// Percent-encodes a query value: letters, digits and `-._~` stay, every other byte is %XX.
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn failed(msg: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": msg }], "isError": true })
}

fn error(id: Value, code: i64, msg: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": msg } })
}

fn reply(status: StatusCode, body: Value) -> Response {
    (status, [(header::CONTENT_TYPE, "application/json")], body.to_string()).into_response()
}

#[cfg(test)]
mod tests;
