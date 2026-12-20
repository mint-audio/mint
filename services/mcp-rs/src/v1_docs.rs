//! OpenAPI description and the interactive reference page for `/api/v1`.

use crate::v1_audio;
use crate::v1::{Body, Endpoint, Kind, ENDPOINTS, PREFIX};
use crate::Context;
use axum::{
    http::header,
    response::{IntoResponse, Response},
};
use serde_json::{json, Map, Value};

const DESCRIPTION: &str = "Build integrations on top of a Mint server. Every request acts as the member who created the access token, through the same permission checks as the Mint apps.\n\n**Authentication.** Create a personal access token under *Settings → Apps & API* and send it as `Authorization: Bearer mnt_…`. Read-only tokens may only call `GET` endpoints.\n\n**Sign in with Mint.** To act for other members, register an app under *Settings → Apps & API* and use OAuth 2 / OpenID Connect. Everything an app needs is at [`/.well-known/openid-configuration`](/.well-known/openid-configuration): send members to `/oauth/authorize` with `response_type=code`, your `client_id` and `redirect_uri`, a `state`, a PKCE `code_challenge` (S256) and the scopes you need (`openid`, `profile`, `email`, `groups`, `library.read`, `library.write`), then trade the code at `/oauth/token`.\n\n**Rate limits.** 180 requests per minute per member. Every response carries `X-RateLimit-Limit`, `X-RateLimit-Remaining` and `X-RateLimit-Reset`; a `429` adds `Retry-After`.\n\n**Errors.** Failures return `{\"error\": {\"status\", \"code\", \"message\"}}`.\n\n**Pagination.** List endpoints accept `page` (starting at 1) where noted.\n\n**CORS.** Any origin may call the API with a bearer token. Never ship a token in public client code.";

fn parameter(name: &str, location: &str, schema: Value, required: bool) -> Value {
    json!({"name": name, "in": location, "required": required, "schema": schema})
}

fn query_schema(kind: Kind, declared: Option<&Value>) -> Value {
    let mut schema = match kind {
        Kind::Text => json!({"type": "string"}),
        Kind::Int => json!({"type": "integer"}),
        Kind::Bool => json!({"type": "boolean"}),
        Kind::List => json!({"type": "array", "items": {"type": "string"}, "style": "form", "explode": false}),
    };
    if let (Some(declared), Some(target)) = (declared.and_then(Value::as_object), schema.as_object_mut()) {
        for key in ["enum", "minimum", "maximum", "minLength", "maxLength", "default", "description"] {
            if let Some(value) = declared.get(key) {
                target.insert(key.to_owned(), value.clone());
            }
        }
    }
    schema
}

fn operation(endpoint: &Endpoint, ctx: &Context) -> Value {
    let tool = ctx.tools.iter().find(|tool| tool.name == endpoint.tool);
    let properties = tool.and_then(|tool| tool.schema.get("properties")).and_then(Value::as_object);
    let required: Vec<&str> = tool
        .and_then(|tool| tool.schema.get("required"))
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();

    let mut parameters = Vec::new();
    let mut taken: Vec<&str> = Vec::new();
    for part in endpoint.path.split('/') {
        if let Some(name) = part.strip_prefix('{').and_then(|part| part.strip_suffix('}')) {
            let schema = properties.and_then(|props| props.get(name)).cloned().unwrap_or_else(|| json!({"type": "string"}));
            parameters.push(parameter(name, "path", schema, true));
            taken.push(name);
        }
    }
    for (name, kind) in endpoint.query {
        let declared = properties.and_then(|props| props.get(*name));
        parameters.push(parameter(name, "query", query_schema(*kind, declared), required.contains(name)));
        taken.push(name);
    }
    if let Some(flag) = endpoint.flag {
        taken.push(flag);
    }

    let mut op = Map::new();
    op.insert("operationId".into(), json!(format!("{}_{}", endpoint.tool, endpoint.method.as_str().to_lowercase())));
    op.insert("tags".into(), json!([endpoint.tag]));
    op.insert("summary".into(), json!(endpoint.summary));
    if let Some(tool) = tool {
        op.insert("description".into(), json!(tool.description));
    }
    op.insert("parameters".into(), Value::Array(parameters));
    match endpoint.body {
        Body::None => {}
        Body::Whole(name) => {
            let schema = properties.and_then(|props| props.get(name)).cloned().unwrap_or_else(|| json!({"type": "object"}));
            op.insert("requestBody".into(), json!({"required": true, "content": {"application/json": {"schema": schema}}}));
        }
        Body::Rest => {
            let fields: Map<String, Value> = properties
                .into_iter()
                .flatten()
                .filter(|(name, _)| !taken.contains(&name.as_str()))
                .map(|(name, schema)| (name.clone(), schema.clone()))
                .collect();
            let needed: Vec<&str> = required.iter().copied().filter(|name| fields.contains_key(*name)).collect();
            let has_required = !needed.is_empty();
            op.insert(
                "requestBody".into(),
                json!({"required": has_required, "content": {"application/json": {"schema": {"type": "object", "properties": fields, "required": needed}}}}),
            );
        }
    }
    let error = |description: &str| json!({"description": description, "content": {"application/json": {"schema": {"$ref": "#/components/schemas/Error"}}}});
    let mut responses = Map::new();
    responses.insert("200".into(), json!({"description": "Success. The body is a JSON document specific to this endpoint.", "content": {"application/json": {"schema": {"type": "object", "additionalProperties": true}}}}));
    responses.insert("400".into(), error("The request was invalid."));
    responses.insert("401".into(), error("Missing or invalid access token."));
    if tool.is_some_and(|tool| !tool.read_only) {
        responses.insert("403".into(), error("The token is read-only, or the action is not permitted."));
    }
    responses.insert("404".into(), error("The resource does not exist or is not visible to the member."));
    responses.insert("429".into(), error("Rate limit exceeded."));
    op.insert("responses".into(), Value::Object(responses));
    op.insert("security".into(), json!([{"bearer": []}]));
    Value::Object(op)
}

fn audio_operation() -> Value {
    json!({
        "tags": ["Tracks"],
        "summary": "Download a track's audio file",
        "description": "Streams the song's audio from the member's library, as the original file or a converted copy. Supports HTTP `Range` requests for seeking and resuming, and `HEAD`. The `Content-Disposition` header carries a file name like `Artist - Title.flac`. Needs a token with the `library.read` scope; the member must be allowed to play the song.",
        "parameters": [
            parameter("id", "path", json!({"type": "string", "format": "uuid"}), true),
            parameter("format", "query", json!({"type": "string", "enum": ["mp3", "mp3-small", "opus", "opus-standard"]}), false),
            parameter("download", "query", json!({"type": "boolean", "description": "Send the file as an attachment instead of inline."}), false),
        ],
        "responses": {
            "200": {"description": "The audio file.", "content": {"audio/*": {"schema": {"type": "string", "format": "binary"}}}},
            "206": {"description": "The requested byte range."},
            "400": {"description": "Invalid id or format."},
            "401": {"description": "Missing or invalid token."},
            "404": {"description": "The song is not in the library or is not playable."},
            "416": {"description": "The range is outside the file."},
        },
        "security": [{"bearer": []}],
    })
}

pub fn openapi(ctx: &Context) -> Value {
    let mut paths = Map::new();
    let mut tags: Vec<&str> = Vec::new();
    for endpoint in ENDPOINTS {
        if !tags.contains(&endpoint.tag) {
            tags.push(endpoint.tag);
        }
        let item = paths.entry(endpoint.path.to_owned()).or_insert_with(|| json!({}));
        item[endpoint.method.as_str().to_lowercase()] = operation(endpoint, ctx);
    }
    if !tags.contains(&"Tracks") {
        tags.push("Tracks");
    }
    paths.entry(v1_audio::PATH.to_owned()).or_insert_with(|| json!({}))["get"] = audio_operation();
    json!({
        "openapi": "3.0.3",
        "info": {"title": "Mint developer API", "version": "1.0.0", "description": DESCRIPTION},
        "servers": [{"url": format!("{}{PREFIX}", ctx.origin)}],
        "tags": tags.iter().map(|tag| json!({"name": tag})).collect::<Vec<_>>(),
        "paths": paths,
        "components": {
            "securitySchemes": {"bearer": {"type": "http", "scheme": "bearer", "description": "A Mint personal access token (mnt_…)."}},
            "schemas": {"Error": {
                "type": "object",
                "required": ["error"],
                "properties": {"error": {"type": "object", "required": ["status", "code", "message"], "properties": {
                    "status": {"type": "integer"},
                    "code": {"type": "string", "enum": ["invalid_request", "invalid_json", "unauthorized", "forbidden", "read_only_token", "not_found", "method_not_allowed", "conflict", "too_large", "rate_limited", "unavailable", "error"]},
                    "message": {"type": "string"},
                }}},
            }},
        },
    })
}

const PAGE: &str = r##"<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Mint developer API</title>
<style>
:root{color-scheme:dark;--bg:#0b0b0c;--panel:#151517;--line:#26262a;--text:#f2f2f3;--dim:#9a9aa3;--accent:#1ed760}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--text);font:15px/1.55 system-ui,sans-serif}
a{color:var(--accent)}code,pre{font:13px/1.5 ui-monospace,SFMono-Regular,Menlo,monospace}
.layout{display:grid;grid-template-columns:260px 1fr;min-height:100vh}
nav{position:sticky;top:0;height:100vh;overflow:auto;padding:24px 16px;border-right:1px solid var(--line)}
nav h1{font-size:18px;margin:0 0 4px}nav small{color:var(--dim)}nav h2{font-size:11px;letter-spacing:.08em;text-transform:uppercase;color:var(--dim);margin:20px 0 6px}
nav a{display:block;color:var(--text);text-decoration:none;padding:3px 8px;border-radius:6px;font-size:13px}nav a:hover{background:var(--panel)}
main{padding:32px 40px;max-width:980px}main h2{font-size:22px;margin:40px 0 12px;padding-top:8px}
.intro p{color:var(--dim)}.intro code,.card code{background:var(--panel);padding:1px 6px;border-radius:5px}
pre{background:var(--panel);border:1px solid var(--line);border-radius:10px;padding:14px;overflow:auto;margin:10px 0}
.card{border:1px solid var(--line);border-radius:12px;margin:12px 0;background:var(--panel)}
.card summary{list-style:none;cursor:pointer;display:flex;gap:12px;align-items:center;padding:12px 14px}
.card summary::-webkit-details-marker{display:none}.card .body{padding:4px 16px 16px;border-top:1px solid var(--line)}
.m{font:700 11px ui-monospace,monospace;min-width:56px;text-align:center;padding:3px 0;border-radius:5px;color:#000}
.GET{background:#61affe}.POST{background:#49cc90}.PUT{background:#fca130}.PATCH{background:#50e3c2}.DELETE{background:#f93e3e}
.path{font-family:ui-monospace,monospace;font-size:13px}.sum{color:var(--dim);margin-left:auto;font-size:13px}
table{width:100%;border-collapse:collapse;margin:8px 0;font-size:13px}th,td{text-align:left;padding:6px 8px;border-bottom:1px solid var(--line);vertical-align:top}th{color:var(--dim);font-weight:500}
.try{display:flex;gap:8px;margin-top:10px;flex-wrap:wrap}input,textarea{background:var(--bg);color:var(--text);border:1px solid var(--line);border-radius:8px;padding:8px 10px;font:13px ui-monospace,monospace}
input{flex:1;min-width:200px}textarea{width:100%;min-height:80px}button{background:var(--accent);color:#000;border:0;border-radius:999px;padding:8px 18px;font-weight:700;cursor:pointer}
#token{width:100%;margin-top:8px}.out{white-space:pre-wrap;max-height:360px}
@media(max-width:800px){.layout{grid-template-columns:1fr}nav{position:static;height:auto}main{padding:20px}.sum{display:none}}
</style></head><body><div class="layout"><nav id="nav"></nav><main>
<div class="intro" id="intro"></div><div id="ref"></div></main></div>
<script>
const esc=s=>String(s??"").replace(/[&<>"]/g,c=>({"&":"&amp;","<":"&lt;",">":"&gt;",'"':"&quot;"}[c]));
const md=s=>esc(s).replace(/\*\*(.+?)\*\*/g,"<b>$1</b>").replace(/\*(.+?)\*/g,"<i>$1</i>").replace(/`(.+?)`/g,"<code>$1</code>").split("\n\n").map(p=>"<p>"+p+"</p>").join("");
const type=s=>!s?"":s.enum?s.enum.map(v=>JSON.stringify(v)).join(" | "):s.type==="array"?"array<"+type(s.items)+">":s.oneOf||s.anyOf?"object":s.type||"object";
fetch("openapi.json").then(r=>r.json()).then(spec=>{
 const base=spec.servers[0].url,groups={};
 for(const [path,item] of Object.entries(spec.paths))for(const [method,op] of Object.entries(item))(groups[op.tags[0]]??=[]).push({path,method:method.toUpperCase(),op});
 document.getElementById("intro").innerHTML="<h1>"+esc(spec.info.title)+"</h1>"+md(spec.info.description)+
  "<pre>curl -H 'Authorization: Bearer mnt_…' "+esc(base)+"/me</pre><p>The machine-readable description is at <a href='openapi.json'>openapi.json</a> (OpenAPI 3).</p>"+
  "<label>Access token for the Try it buttons (kept in this tab only)<input id='token' type='password' placeholder='mnt_…' autocomplete='off'></label>";
 let nav="<h1>Mint API</h1><small>v1</small>",ref="";
 for(const tag of spec.tags.map(t=>t.name)){
  nav+="<h2>"+esc(tag)+"</h2>";ref+="<h2 id='"+esc(tag)+"'>"+esc(tag)+"</h2>";
  for(const {path,method,op} of groups[tag]){
   const id=op.operationId;nav+="<a href='#"+id+"'>"+esc(op.summary)+"</a>";
   const params=op.parameters||[];
   const rows=params.map(p=>"<tr><td><code>"+esc(p.name)+"</code></td><td>"+p.in+"</td><td>"+esc(type(p.schema))+"</td><td>"+(p.required?"required":"optional")+"</td></tr>").join("");
   const bs=op.requestBody?.content["application/json"].schema,props=bs?.properties||{};
   const brows=Object.entries(props).map(([n,s])=>"<tr><td><code>"+esc(n)+"</code></td><td>"+esc(type(s))+"</td><td>"+((bs.required||[]).includes(n)?"required":"optional")+"</td><td>"+esc(s.description||"")+"</td></tr>").join("");
   const sample=bs?JSON.stringify(Object.fromEntries(Object.entries(props).filter(([n])=>(bs.required||[]).includes(n)).map(([n,s])=>[n,s.type==="array"?[]:s.type==="integer"||s.type==="number"?0:s.type==="boolean"?true:""])),null,2):"";
   ref+="<details class='card' id='"+id+"'><summary><span class='m "+method+"'>"+method+"</span><span class='path'>"+esc(path)+"</span><span class='sum'>"+esc(op.summary)+"</span></summary><div class='body'>"+
    "<p>"+esc(op.description||"")+"</p>"+
    (rows?"<table><tr><th>Parameter</th><th>In</th><th>Type</th><th></th></tr>"+rows+"</table>":"")+
    (bs&&!brows?"<p>JSON body: <code>"+esc(type(bs))+"</code></p>":"")+
    (brows?"<b>JSON body</b><table><tr><th>Field</th><th>Type</th><th></th><th></th></tr>"+brows+"</table>":"")+
    "<pre>curl -X "+method+" -H 'Authorization: Bearer $MINT_TOKEN'"+(bs?" -H 'Content-Type: application/json' -d '"+esc(sample.replace(/\n\s*/g,""))+"'":"")+" '"+esc(base+path)+"'</pre>"+
    "<div class='try'>"+params.map(p=>"<input data-p='"+esc(p.name)+"' data-in='"+p.in+"' placeholder='"+esc(p.name)+" ("+p.in+")'>").join("")+"</div>"+
    (bs?"<textarea data-body spellcheck='false'>"+esc(sample)+"</textarea>":"")+
    "<div class='try'><button data-run='"+method+"|"+esc(path)+"'>Try it</button></div><pre class='out' hidden></pre></div></details>";
  }
 }
 document.getElementById("nav").innerHTML=nav;document.getElementById("ref").innerHTML=ref;
 if(location.hash){const t=document.getElementById(location.hash.slice(1));if(t){t.open=true;t.scrollIntoView()}}
 document.getElementById("ref").addEventListener("click",async e=>{
  const b=e.target.closest("button[data-run]");if(!b)return;
  const [method,tpl]=b.dataset.run.split("|"),card=b.closest(".body");let path=tpl;const q=new URLSearchParams();
  card.querySelectorAll("input[data-p]").forEach(i=>{if(!i.value)return;if(i.dataset.in==="path")path=path.replace("{"+i.dataset.p+"}",encodeURIComponent(i.value));else q.set(i.dataset.p,i.value)});
  const area=card.querySelector("[data-body]"),out=card.querySelector(".out");out.hidden=false;out.textContent="…";
  try{const r=await fetch(base+path+(q.size?"?"+q:""),{method,headers:{Authorization:"Bearer "+document.getElementById("token").value,...(area?{"Content-Type":"application/json"}:{})},body:area?area.value||"{}":undefined});
   const t=await r.text();let j=t;try{j=JSON.stringify(JSON.parse(t),null,2)}catch{}
   out.textContent=r.status+" "+r.statusText+"  (remaining "+(r.headers.get("x-ratelimit-remaining")??"?")+")\n\n"+j}catch(err){out.textContent=String(err)}
 });
});
</script></body></html>"##;

pub fn page() -> Response {
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], PAGE).into_response()
}
