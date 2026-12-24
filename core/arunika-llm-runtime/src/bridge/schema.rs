use serde_json::Value;

pub fn sanitize_gemini_schema(schema: &Value) -> Value {
    match schema {
        Value::Array(arr) => Value::Array(arr.iter().map(sanitize_gemini_schema).collect()),
        Value::Object(map) => {
            let mut out = serde_json::Map::new();

            let effective_map = if let Some(branches) = map.get("anyOf").or_else(|| map.get("oneOf")).and_then(|v| v.as_array()) {
                if let Some(first) = branches.first().and_then(|v| v.as_object()) {
                    let mut merged = map.clone();
                    for (k, v) in first {
                        merged.entry(k.clone()).or_insert_with(|| v.clone());
                    }
                    merged
                } else {
                    map.clone()
                }
            } else {
                map.clone()
            };

            for (k, v) in &effective_map {
                if matches!(
                    k.as_str(),
                    "$schema"
                        | "additionalProperties"
                        | "default"
                        | "title"
                        | "examples"
                        | "exclusiveMinimum"
                        | "exclusiveMaximum"
                        | "propertyNames"
                        | "const"
                        | "$ref"
                        | "anyOf"
                        | "oneOf"
                        | "allOf"
                ) {
                    continue;
                }

                if k == "type" {
                    if let Some(arr) = v.as_array() {
                        let non_null = arr
                            .iter()
                            .filter_map(|x| x.as_str())
                            .find(|&t| t != "null")
                            .unwrap_or("string");
                        out.insert(k.clone(), Value::String(non_null.to_string()));
                        continue;
                    }
                }

                if k == "properties" {
                    if let Some(props) = v.as_object() {
                        let mut p_out = serde_json::Map::new();
                        for (pk, pv) in props {
                            p_out.insert(pk.clone(), sanitize_gemini_schema(pv));
                        }
                        out.insert(k.clone(), Value::Object(p_out));
                        continue;
                    }
                }

                out.insert(k.clone(), sanitize_gemini_schema(v));
            }

            if let Some(Value::Array(req)) = out.get("required").cloned() {
                let props = out.get("properties").and_then(|p| p.as_object());
                let filtered: Vec<Value> = req
                    .into_iter()
                    .filter(|r| {
                        r.as_str()
                            .map_or(false, |name| props.map_or(false, |p| p.contains_key(name)))
                    })
                    .collect();
                if filtered.is_empty() {
                    out.remove("required");
                } else {
                    out.insert("required".to_string(), Value::Array(filtered));
                }
            }

            if out.contains_key("properties") && !out.contains_key("type") {
                out.insert("type".to_string(), Value::String("object".to_string()));
            }

            Value::Object(out)
        }
        _ => schema.clone(),
    }
}

pub fn normalize_openai_schema(schema: &Value) -> Value {
    match schema {
        Value::Array(arr) => Value::Array(arr.iter().map(normalize_openai_schema).collect()),
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                if k == "properties" {
                    if let Some(props) = v.as_object() {
                        let mut p_out = serde_json::Map::new();
                        for (pk, pv) in props {
                            p_out.insert(pk.clone(), normalize_openai_schema(pv));
                        }
                        out.insert(k.clone(), Value::Object(p_out));
                        continue;
                    }
                }
                out.insert(k.clone(), normalize_openai_schema(v));
            }

            if let Some(Value::Array(req)) = out.get("required").cloned() {
                let props = out.get("properties").and_then(|p| p.as_object());
                let filtered: Vec<Value> = req
                    .into_iter()
                    .filter(|r| {
                        r.as_str()
                            .map_or(false, |name| props.map_or(false, |p| p.contains_key(name)))
                    })
                    .collect();
                if filtered.is_empty() {
                    out.remove("required");
                } else {
                    out.insert("required".to_string(), Value::Array(filtered));
                }
            }

            if out.contains_key("properties") && !out.contains_key("type") {
                out.insert("type".to_string(), Value::String("object".to_string()));
            }

            Value::Object(out)
        }
        _ => schema.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_gemini_preserves_reserved_names_and_prunes_required() {
        let s = json!({
            "type": "object",
            "properties": {
                "title": { "type": "string", "title": "Field Title", "default": "hello" },
                "default": { "type": "string" },
                "valid": { "type": "boolean" }
            },
            "required": ["title", "default", "missing_prop"]
        });

        let out = sanitize_gemini_schema(&s);
        let props = out.get("properties").unwrap().as_object().unwrap();
        assert!(props.contains_key("title"), "User property 'title' must be preserved");
        assert!(props.contains_key("default"), "User property 'default' must be preserved");
        assert!(props.contains_key("valid"));

        let title_prop = props.get("title").unwrap();
        assert!(title_prop.get("title").is_none());
        assert!(title_prop.get("default").is_none());

        let req = out.get("required").unwrap().as_array().unwrap();
        let req_names: Vec<&str> = req.iter().filter_map(|v| v.as_str()).collect();
        assert_eq!(req_names, vec!["title", "default"]);
    }

    #[test]
    fn test_gemini_nested_schema_sanitization() {
        let s = json!({
            "type": "object",
            "properties": {
                "items": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "code": { "type": "string" }
                        },
                        "required": ["code", "nonexistent"]
                    }
                }
            }
        });

        let out = sanitize_gemini_schema(&s);
        let nested_req = out
            .pointer("/properties/items/items/required")
            .unwrap()
            .as_array()
            .unwrap();
        assert_eq!(nested_req.len(), 1);
        assert_eq!(nested_req[0].as_str(), Some("code"));
    }
}

