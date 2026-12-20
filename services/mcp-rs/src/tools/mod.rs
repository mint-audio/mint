//! The tool catalog. Most tools are a declarative description of one Mint API
//! call; tools that need several calls (revisions, evidence gathering) are
//! small functions next to their group.

use crate::api::{segment, Api, ApiError};
use axum::http::Method;
use serde_json::{json, Map, Value};
use std::{future::Future, pin::Pin};

mod admin;
mod collections;
mod library;
mod playback;
mod reports;
mod social;
mod studio;

pub type Fut = Pin<Box<dyn Future<Output = Result<Value, ApiError>> + Send>>;
pub type Custom = fn(Api, Value, Who) -> Fut;

#[derive(Clone)]
pub struct Who {
    pub id: String,
    pub name: String,
    pub email: String,
    pub role: String,
    pub server: String,
}

pub enum Body {
    /// No request body.
    None,
    /// Every argument that is not a path or query parameter.
    Rest,
    /// One argument sent as the whole body.
    Field(&'static str),
}

pub enum Run {
    Http { method: Method, path: &'static str, query: &'static [(&'static str, &'static str)], body: Body },
    /// PUT/DELETE style pair selected by a boolean argument.
    Switch { flag: &'static str, path: &'static str },
    Custom(Custom),
}

pub struct Tool {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub read_only: bool,
    pub destructive: bool,
    pub admin: bool,
    pub schema: Value,
    pub run: Run,
}

impl Tool {
    pub fn describe(&self) -> Value {
        json!({
            "name": self.name,
            "title": self.title,
            "description": self.description,
            "inputSchema": self.schema,
            "annotations": {
                "readOnlyHint": self.read_only,
                "destructiveHint": !self.read_only && self.destructive,
                "idempotentHint": self.read_only,
                "openWorldHint": false,
            },
        })
    }

    pub async fn call(&self, api: Api, args: Value, who: Who) -> Result<Value, ApiError> {
        match &self.run {
            Run::Custom(run) => run(api, args, who).await,
            Run::Switch { flag, path } => {
                let on = args.get(*flag).and_then(Value::as_bool).unwrap_or(false);
                let (path, _) = fill(path, &args)?;
                api.send(if on { Method::PUT } else { Method::DELETE }, &path, &[], None).await
            }
            Run::Http { method, path, query, body } => {
                let (path, used) = fill(path, &args)?;
                let mut params = Vec::new();
                let mut used = used;
                for (arg, param) in *query {
                    if let Some(value) = args.get(*arg) {
                        params.push((*param, value.clone()));
                    }
                    used.push((*arg).to_owned());
                }
                let body = match body {
                    Body::None => None,
                    Body::Field(name) => args.get(*name).cloned(),
                    Body::Rest => Some(Value::Object(
                        args.as_object()
                            .into_iter()
                            .flatten()
                            .filter(|(key, _)| !used.contains(key))
                            .map(|(key, value)| (key.clone(), value.clone()))
                            .collect::<Map<_, _>>(),
                    )),
                };
                api.send(method.clone(), &path, &params, body).await
            }
        }
    }
}

/// Substitute `{name}` segments with percent-encoded arguments.
fn fill(template: &str, args: &Value) -> Result<(String, Vec<String>), ApiError> {
    let mut out = String::new();
    let mut used = Vec::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let end = rest[start..].find('}').map(|offset| start + offset).ok_or_else(|| ApiError::local("Bad tool path."))?;
        let name = &rest[start + 1..end];
        let value = args
            .get(name)
            .and_then(Value::as_str)
            .ok_or_else(|| ApiError::local(format!("{name} is required.")))?;
        out.push_str(&segment(value));
        used.push(name.to_owned());
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    Ok((out, used))
}

pub fn read(name: &'static str, title: &'static str, description: &'static str, schema: Value, path: &'static str, query: &'static [(&'static str, &'static str)]) -> Tool {
    Tool { name, title, description, read_only: true, destructive: false, admin: false, schema, run: Run::Http { method: Method::GET, path, query, body: Body::None } }
}

pub fn write(name: &'static str, title: &'static str, description: &'static str, schema: Value, method: Method, path: &'static str, body: Body) -> Tool {
    Tool { name, title, description, read_only: false, destructive: false, admin: false, schema, run: Run::Http { method, path, query: &[], body } }
}

pub fn custom(name: &'static str, title: &'static str, description: &'static str, read_only: bool, schema: Value, run: Custom) -> Tool {
    Tool { name, title, description, read_only, destructive: false, admin: false, schema, run: Run::Custom(run) }
}

pub fn switch(name: &'static str, title: &'static str, description: &'static str, schema: Value, flag: &'static str, path: &'static str) -> Tool {
    Tool { name, title, description, read_only: false, destructive: false, admin: false, schema, run: Run::Switch { flag, path } }
}

impl Tool {
    pub fn destructive(mut self) -> Self {
        self.destructive = true;
        self
    }

    /// A POST that changes nothing.
    pub fn reads(mut self) -> Self {
        self.read_only = true;
        self
    }

    pub fn admin(mut self) -> Self {
        self.admin = true;
        self
    }
}

pub fn catalog() -> Vec<Tool> {
    let mut tools = Vec::new();
    tools.extend(library::tools());
    tools.extend(collections::tools());
    tools.extend(playback::tools());
    tools.extend(social::tools());
    tools.extend(reports::tools());
    tools.extend(studio::tools());
    tools.extend(admin::tools());
    tools
}

pub fn str_arg<'a>(args: &'a Value, name: &str) -> Result<&'a str, ApiError> {
    args.get(name).and_then(Value::as_str).ok_or_else(|| ApiError::local(format!("{name} is required.")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::check;

    #[test]
    fn names_are_unique_and_schemas_are_objects() {
        let tools = catalog();
        let mut names: Vec<_> = tools.iter().map(|tool| tool.name).collect();
        names.sort();
        let total = names.len();
        names.dedup();
        assert_eq!(names.len(), total, "duplicate tool names");
        for tool in &tools {
            assert_eq!(tool.schema["type"], "object", "{}", tool.name);
            assert!(check(&tool.schema, &Value::Null, "").is_ok() || !tool.schema["required"].as_array().unwrap().is_empty(), "{}", tool.name);
        }
    }

    #[test]
    fn every_path_placeholder_is_a_required_argument() {
        for tool in catalog() {
            let (Run::Http { path, .. } | Run::Switch { path, .. }) = &tool.run else { continue };
            for piece in path.split('{').skip(1) {
                let name = piece.split('}').next().unwrap();
                let required = tool.schema["required"].as_array().unwrap();
                assert!(required.iter().any(|item| item == name), "{} needs required {name}", tool.name);
            }
        }
    }

    #[test]
    fn path_values_are_encoded() {
        let (path, used) = fill("/api/x/{id}/y", &json!({"id": "../a b"})).unwrap();
        assert_eq!(path, "/api/x/%2E%2E%2Fa%20b/y");
        assert_eq!(used, ["id"]);
    }
}
