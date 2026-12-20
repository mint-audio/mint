//! A deliberately small JSON Schema subset: enough to describe tool inputs to
//! clients and to validate and default arguments before anything is dispatched.

use serde_json::{json, Map, Value};

pub fn uuid() -> Value {
    json!({"type": "string", "format": "uuid"})
}

pub fn text(min: usize, max: usize) -> Value {
    json!({"type": "string", "minLength": min, "maxLength": max})
}

pub fn int(min: i64, max: i64) -> Value {
    json!({"type": "integer", "minimum": min, "maximum": max})
}

pub fn number(min: f64, max: f64) -> Value {
    json!({"type": "number", "minimum": min, "maximum": max})
}

pub fn boolean() -> Value {
    json!({"type": "boolean"})
}

pub fn choice(values: &[&str]) -> Value {
    json!({"type": "string", "enum": values})
}

pub fn list(items: Value, min: usize, max: usize) -> Value {
    json!({"type": "array", "items": items, "minItems": min, "maxItems": max})
}

pub fn page() -> Value {
    described(int(0, 10_000), "Zero-based page number")
}

pub fn described(mut schema: Value, description: &str) -> Value {
    schema["description"] = description.into();
    schema
}

pub fn default(mut schema: Value, value: impl Into<Value>) -> Value {
    schema["default"] = value.into();
    schema
}

pub fn nullable(schema: Value) -> Value {
    json!({"anyOf": [schema, {"type": "null"}]})
}

/// An object whose listed properties are optional unless wrapped by `req`.
pub fn object(properties: Vec<(&str, Value, bool)>) -> Value {
    let mut props = Map::new();
    let mut required = Vec::new();
    for (name, schema, needed) in properties {
        if needed && schema.get("default").is_none() {
            required.push(Value::from(name));
        }
        props.insert(name.into(), schema);
    }
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

/// One of several objects distinguished by a constant `tag` property.
pub fn tagged(tag: &str, variants: Vec<(&str, Vec<(&str, Value, bool)>)>) -> Value {
    let one_of: Vec<Value> = variants
        .into_iter()
        .map(|(name, mut fields)| {
            fields.insert(0, (tag, json!({"type": "string", "const": name}), true));
            object(fields)
        })
        .collect();
    json!({"oneOf": one_of})
}

/// Validate `value` against `schema`, filling in defaults. Errors name the offending path.
pub fn check(schema: &Value, value: &Value, path: &str) -> Result<Value, String> {
    if let Some(options) = schema.get("anyOf").and_then(Value::as_array) {
        return options
            .iter()
            .find_map(|option| check(option, value, path).ok())
            .ok_or_else(|| format!("{path}: does not match any allowed form"));
    }
    if let Some(options) = schema.get("oneOf").and_then(Value::as_array) {
        let mut matches = options.iter().filter_map(|option| check(option, value, path).ok());
        return match (matches.next(), matches.next()) {
            (Some(found), None) => Ok(found),
            (None, _) => Err(format!("{path}: does not match any allowed form")),
            _ => Err(format!("{path}: matches more than one form")),
        };
    }
    if let Some(constant) = schema.get("const") {
        return if constant == value { Ok(value.clone()) } else { Err(format!("{path}: must be {constant}")) };
    }
    let kind = schema.get("type").and_then(Value::as_str).unwrap_or("object");
    match kind {
        "null" => value.is_null().then(|| Value::Null).ok_or_else(|| format!("{path}: must be null")),
        "boolean" => value.is_boolean().then(|| value.clone()).ok_or_else(|| format!("{path}: must be true or false")),
        "string" => {
            let text = value.as_str().ok_or_else(|| format!("{path}: must be a string"))?;
            let length = text.chars().count();
            if let Some(min) = schema.get("minLength").and_then(Value::as_u64) {
                if (length as u64) < min {
                    return Err(format!("{path}: must have at least {min} characters"));
                }
            }
            if let Some(max) = schema.get("maxLength").and_then(Value::as_u64) {
                if length as u64 > max {
                    return Err(format!("{path}: must have at most {max} characters"));
                }
            }
            if let Some(allowed) = schema.get("enum").and_then(Value::as_array) {
                if !allowed.iter().any(|item| item == value) {
                    let names: Vec<&str> = allowed.iter().filter_map(Value::as_str).collect();
                    return Err(format!("{path}: must be one of {}", names.join(", ")));
                }
            }
            if schema.get("format").and_then(Value::as_str) == Some("uuid") && uuid::Uuid::parse_str(text).is_err() {
                return Err(format!("{path}: must be a UUID"));
            }
            Ok(value.clone())
        }
        "integer" | "number" => {
            let number = value.as_f64().ok_or_else(|| format!("{path}: must be a number"))?;
            if kind == "integer" && !(value.is_i64() || value.is_u64()) {
                return Err(format!("{path}: must be an integer"));
            }
            if schema.get("minimum").and_then(Value::as_f64).is_some_and(|min| number < min) {
                return Err(format!("{path}: must be at least {}", schema["minimum"]));
            }
            if schema.get("maximum").and_then(Value::as_f64).is_some_and(|max| number > max) {
                return Err(format!("{path}: must be at most {}", schema["maximum"]));
            }
            Ok(value.clone())
        }
        "array" => {
            let items = value.as_array().ok_or_else(|| format!("{path}: must be a list"))?;
            if schema.get("minItems").and_then(Value::as_u64).is_some_and(|min| (items.len() as u64) < min) {
                return Err(format!("{path}: needs at least {} items", schema["minItems"]));
            }
            if schema.get("maxItems").and_then(Value::as_u64).is_some_and(|max| items.len() as u64 > max) {
                return Err(format!("{path}: allows at most {} items", schema["maxItems"]));
            }
            let item_schema = &schema["items"];
            items
                .iter()
                .enumerate()
                .map(|(index, item)| check(item_schema, item, &format!("{path}[{index}]")))
                .collect::<Result<Vec<_>, _>>()
                .map(Value::Array)
        }
        _ => {
            let given = match value {
                Value::Object(map) => map,
                Value::Null if path.is_empty() => &Map::new(),
                _ => return Err(format!("{}: must be an object", if path.is_empty() { "arguments" } else { path })),
            };
            let properties = schema.get("properties").and_then(Value::as_object).cloned().unwrap_or_default();
            let mut out = Map::new();
            for key in given.keys() {
                if !properties.contains_key(key) {
                    return Err(format!("{}: unknown field", join(path, key)));
                }
            }
            for (key, property) in &properties {
                match given.get(key) {
                    Some(Value::Null) if property.get("anyOf").is_none() => {
                        if let Some(default) = property.get("default") {
                            out.insert(key.clone(), default.clone());
                        }
                    }
                    Some(item) => {
                        out.insert(key.clone(), check(property, item, &join(path, key))?);
                    }
                    None => {
                        if let Some(default) = property.get("default") {
                            out.insert(key.clone(), default.clone());
                        }
                    }
                }
            }
            let required = schema.get("required").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
            for key in required {
                if !out.contains_key(key) {
                    return Err(format!("{}: required", join(path, key)));
                }
            }
            Ok(Value::Object(out))
        }
    }
}

fn join(path: &str, key: &str) -> String {
    if path.is_empty() { key.into() } else { format!("{path}.{key}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applies_defaults_and_rejects_unknown_or_invalid_fields() {
        let schema = object(vec![
            ("id", uuid(), true),
            ("limit", default(int(1, 100), 25), false),
            ("status", default(choice(&["open", "resolved"]), "open"), false),
        ]);
        let id = "9dd89993-cdfa-4a6f-9585-067e6677b674";
        let ok = check(&schema, &json!({"id": id}), "").unwrap();
        assert_eq!(ok, json!({"id": id, "limit": 25, "status": "open"}));
        assert!(check(&schema, &json!({}), "").unwrap_err().contains("id: required"));
        assert!(check(&schema, &json!({"id": "nope"}), "").unwrap_err().contains("UUID"));
        assert!(check(&schema, &json!({"id": id, "limit": 0}), "").is_err());
        assert!(check(&schema, &json!({"id": id, "extra": 1}), "").unwrap_err().contains("unknown field"));
        assert!(check(&schema, &json!({"id": id, "status": "nope"}), "").is_err());
    }

    #[test]
    fn tagged_unions_pick_exactly_one_variant() {
        let schema = tagged("op", vec![("clear", vec![]), ("remove", vec![("entryId", int(0, 100), true)])]);
        assert!(check(&schema, &json!({"op": "clear"}), "x").is_ok());
        assert!(check(&schema, &json!({"op": "remove", "entryId": 3}), "x").is_ok());
        assert!(check(&schema, &json!({"op": "remove"}), "x").is_err());
        assert!(check(&schema, &json!({"op": "clear", "entryId": 3}), "x").is_err());
    }

    #[test]
    fn nullable_fields_accept_null() {
        let schema = object(vec![("folderId", nullable(uuid()), true)]);
        assert!(check(&schema, &json!({"folderId": null}), "").is_ok());
        assert!(check(&schema, &json!({}), "").is_err());
    }
}
