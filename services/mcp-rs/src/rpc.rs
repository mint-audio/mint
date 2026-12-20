//! JSON-RPC handling for the Model Context Protocol (stateless streamable HTTP).

use crate::{
    api::{Api, ApiError},
    auth::{self, Principal},
    schema,
    tools::{Tool, Who},
    Context,
};
use serde_json::{json, Value};

const VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
const OUTPUT_LIMIT: usize = 60_000;
const INSTRUCTIONS: &str = "Mint is a self-hosted music server. These tools act as the member who issued the access token, through the same API as the web app. Track, playlist and device ids are UUIDs found via search and list tools. Administrator tools (reports, accounts, acquisition) appear only for admin accounts.";

const TRIAGE: &str = "Triage Mint's open issue reports@SCOPE@.\n1. Call reports_summary, then reports_list for open reports.\n2. For each report call report_investigate and decide: fixable by you with the available tools, needs a human, or not a bug.\n3. Always record what you found with report_add_note.\n4. Only call report_resolve when the problem is verified fixed or confirmed not a bug; otherwise leave it open.\n5. Finish with a short list: resolved, still open and why.";

fn reply(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn failure(id: &Value, code: i32, message: impl Into<String>) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message.into()}})
}

pub(crate) fn visible<'a>(ctx: &'a Context, who: &Principal) -> impl Iterator<Item = &'a Tool> {
    let admin = who.role == "admin";
    let read_only = who.read_only;
    // Mixes and the DJ are plugins. Without them there is nothing to offer.
    let (mixes, dj) = (crate::help::has("mix"), crate::help::has("dj"));
    ctx.tools.iter().filter(move |tool| (mixes || !tool.name.starts_with("mix")) && (dj || !tool.name.starts_with("djx"))).filter(move |tool| (admin || !tool.admin) && (!read_only || tool.read_only))
}

pub fn render(value: &Value) -> String {
    let text = serde_json::to_string_pretty(value).unwrap_or_else(|_| "null".into());
    if text.len() <= OUTPUT_LIMIT {
        return text;
    }
    let mut end = OUTPUT_LIMIT;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n… truncated ({} more characters). Narrow the request or page through results.", &text[..end], text.len() - end)
}

fn tool_result(outcome: Result<Value, ApiError>) -> Value {
    match outcome {
        Ok(value) => json!({"content": [{"type": "text", "text": render(&value)}]}),
        Err(error) => {
            let text = if error.status == 400 { error.message } else { format!("Mint returned {}: {}", error.status, error.message) };
            json!({"isError": true, "content": [{"type": "text", "text": text}]})
        }
    }
}

pub(crate) fn who(ctx: &Context, principal: &Principal) -> Who {
    Who { id: principal.user_id.to_string(), name: principal.name.clone(), email: principal.email.clone(), role: principal.role.clone(), server: ctx.origin.clone() }
}

/// Run `work` as the member, with a session that exists only for the duration of the call.
pub(crate) async fn as_member<F, Fut>(ctx: &Context, principal: &Principal, work: F) -> Result<Value, ApiError>
where
    F: FnOnce(Api) -> Fut,
    Fut: std::future::Future<Output = Result<Value, ApiError>>,
{
    let cookie = auth::open_session(&ctx.db, principal.user_id)
        .await
        .map_err(|_| ApiError { status: 503, message: "Mint could not start a session.".into() })?;
    let outcome = work(Api::new(ctx.api.clone(), ctx.origin.clone(), &cookie)).await;
    auth::close_session(&ctx.db, &cookie).await;
    outcome
}

async fn call_tool(ctx: &Context, principal: &Principal, params: &Value) -> Result<Value, (i32, String)> {
    let name = params["name"].as_str().ok_or((-32602, "name is required".to_owned()))?;
    let tool = visible(ctx, principal).find(|tool| tool.name == name).ok_or((-32602, format!("Unknown tool: {name}")))?;
    let args = match schema::check(&tool.schema, params.get("arguments").unwrap_or(&Value::Null), "") {
        Ok(args) => args,
        Err(message) => return Ok(tool_result(Err(ApiError::local(format!("Invalid arguments — {message}"))))),
    };
    let identity = who(ctx, principal);
    Ok(tool_result(as_member(ctx, principal, |api| tool.call(api, args, identity)).await))
}

fn prompts(principal: &Principal) -> Vec<Value> {
    if principal.role != "admin" {
        return Vec::new();
    }
    vec![json!({
        "name": "triage_reports",
        "title": "Triage open issue reports",
        "description": "Work through open reports: investigate each, leave a note, and resolve the ones that are fixed or not bugs.",
        "arguments": [{"name": "category", "description": "playback, lyrics, music-info, app or other", "required": false}],
    })]
}

async fn read_resource(ctx: &Context, principal: &Principal, uri: &str) -> Result<Value, (i32, String)> {
    if principal.role != "admin" || uri != "mint://reports/open" {
        return Err((-32002, format!("Resource not found: {uri}")));
    }
    let found = as_member(ctx, principal, |api| async move {
        api.get("/api/admin/issue-reports/search", &[("status", "open".into()), ("limit", 50.into())]).await
    })
    .await
    .map_err(|error| (-32603, error.message))?;
    Ok(json!({"contents": [{"uri": uri, "mimeType": "application/json", "text": render(&found)}]}))
}

async fn dispatch(ctx: &Context, principal: &Principal, method: &str, params: &Value) -> Result<Value, (i32, String)> {
    match method {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().unwrap_or("");
            let version = VERSIONS.iter().find(|version| **version == asked).unwrap_or(&VERSIONS[0]);
            Ok(json!({
                "protocolVersion": version,
                "capabilities": {"tools": {"listChanged": false}, "prompts": {"listChanged": false}, "resources": {"listChanged": false, "subscribe": false}},
                "serverInfo": {"name": "mint", "title": "Mint", "version": env!("CARGO_PKG_VERSION")},
                "instructions": INSTRUCTIONS,
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": visible(ctx, principal).map(Tool::describe).collect::<Vec<_>>()})),
        "tools/call" => call_tool(ctx, principal, params).await,
        "prompts/list" => Ok(json!({"prompts": prompts(principal)})),
        "prompts/get" => {
            if principal.role != "admin" || params["name"] != "triage_reports" {
                return Err((-32602, "Unknown prompt".into()));
            }
            let scope = params["arguments"]["category"].as_str().map(|category| format!(" in the {category} category")).unwrap_or_default();
            Ok(json!({"messages": [{"role": "user", "content": {"type": "text", "text": TRIAGE.replace("@SCOPE@", &scope)}}]}))
        }
        "resources/list" => Ok(json!({"resources": if principal.role == "admin" {
            vec![json!({"uri": "mint://reports/open", "name": "open-reports", "title": "Open issue reports", "description": "The newest open reports as JSON.", "mimeType": "application/json"})]
        } else { Vec::new() }})),
        "resources/templates/list" => Ok(json!({"resourceTemplates": []})),
        "resources/read" => read_resource(ctx, principal, params["uri"].as_str().unwrap_or("")).await,
        _ => Err((-32601, format!("Method not found: {method}"))),
    }
}

/// Handle one JSON-RPC message. Notifications and responses produce no reply.
pub async fn handle(ctx: &Context, principal: &Principal, message: &Value) -> Option<Value> {
    let id = message.get("id").filter(|id| !id.is_null())?;
    let Some(method) = message["method"].as_str() else {
        return Some(failure(id, -32600, "Invalid request"));
    };
    Some(match dispatch(ctx, principal, method, &message["params"]).await {
        Ok(result) => reply(id, result),
        Err((code, message)) => failure(id, code, message),
    })
}
