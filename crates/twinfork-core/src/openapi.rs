//! Compile local JSON/YAML documents into replayable route descriptors.
use super::*;

pub fn document(bytes: &[u8]) -> Result<Value> {
    let doc: Value = if bytes.iter().find(|x| !x.is_ascii_whitespace()) == Some(&b'{') {
        serde_json::from_slice(bytes)?
    } else {
        serde_yaml_ng::from_slice(bytes)?
    };
    ensure!(doc["paths"].is_object(), "Missing OpenAPI paths");
    Ok(doc)
}
fn resolve<'a>(root: &'a Value, mut v: &'a Value) -> Result<&'a Value> {
    for _ in 0..32 {
        let Some(reference) = v["$ref"].as_str() else {
            return Ok(v);
        };
        let local = reference
            .strip_prefix("#/")
            .context("OpenAPI references must be local")?;
        v = root
            .pointer(&format!("/{local}"))
            .context("Missing OpenAPI reference")?;
    }
    bail!("Cyclic OpenAPI reference")
}
fn normalize(root: &Value, schema: &Value, depth: usize, nodes: &mut usize) -> Result<Value> {
    *nodes += 1;
    ensure!(
        depth < 32 && *nodes < 16384,
        "OpenAPI schema too large or recursive"
    );
    let schema = resolve(root, schema)?;
    if schema.is_boolean() {
        return Ok(schema.clone());
    }
    let mut out = json!({});
    for (key, v) in schema.as_object().context("Invalid input schema")? {
        match key.as_str() {
            "properties" | "patternProperties" => {
                let mut props = json!({});
                for (k, child) in v.as_object().context("Invalid properties")? {
                    props[k] = normalize(root, child, depth + 1, nodes)?;
                }
                out[key] = props;
            }
            "items" | "additionalProperties" | "not" | "if" | "then" | "else" | "contains" => {
                out[key] = normalize(root, v, depth + 1, nodes)?
            }
            "anyOf" | "allOf" | "oneOf" | "prefixItems" => {
                out[key] = Value::Array(
                    v.as_array()
                        .context("Invalid combined schema")?
                        .iter()
                        .map(|x| normalize(root, x, depth + 1, nodes))
                        .collect::<Result<Vec<_>>>()?,
                )
            }
            "type" | "enum" | "const" | "required" | "minLength" | "maxLength" | "minItems"
            | "maxItems" | "minProperties" | "maxProperties" | "uniqueItems" | "minimum"
            | "maximum" | "multipleOf" | "pattern" | "format" => out[key] = v.clone(),
            "exclusiveMinimum" | "exclusiveMaximum" if v.is_number() => out[key] = v.clone(),
            "exclusiveMinimum" | "exclusiveMaximum" if v == true => {
                out[key] = schema[if key == "exclusiveMinimum" {
                    "minimum"
                } else {
                    "maximum"
                }]
                .clone()
            }
            _ => (),
        }
    }
    if schema["nullable"] == true {
        out = json!({"anyOf":[out,{"type":"null"}]});
    }
    Ok(out)
}
pub fn generate(spec: &Value) -> Result<BTreeMap<String, Value>> {
    let mut out = BTreeMap::new();
    let mut budget = 0;
    for (path, item) in spec["paths"].as_object().context("Missing paths")? {
        ensure!(
            path.starts_with('/') && !path.contains(['?', '#']),
            "Invalid OpenAPI route"
        );
        let item = resolve(spec, item)?;
        for (verb, op) in item.as_object().context("Invalid path item")? {
            if !matches!(
                verb.as_str(),
                "get" | "head" | "post" | "put" | "patch" | "delete"
            ) {
                continue;
            }
            let body = resolve(spec, &op["requestBody"])?;
            let mut schema = &body["content"]["application/json"]["schema"];
            let mut required = body["required"] == true;
            if schema.is_null() {
                if let Some(legacy) = op["parameters"]
                    .as_array()
                    .and_then(|a| a.iter().find(|v| v["in"] == "body"))
                {
                    schema = &legacy["schema"];
                    required = legacy["required"] == true;
                }
            }
            let input = if schema.is_null() {
                json!({})
            } else {
                normalize(spec, schema, 0, &mut budget)?
            };
            jsonschema::validator_for(&input)
                .map_err(|e| anyhow::anyhow!("Invalid request schema at {path}: {e}"))?;
            let responses = op["responses"]
                .as_object()
                .context("Missing operation responses")?;
            let status = responses
                .keys()
                .filter_map(|k| k.parse::<u16>().ok())
                .find(|k| (200..300).contains(k))
                .unwrap_or(200);
            let result = resolve(
                spec,
                responses
                    .get(&status.to_string())
                    .or_else(|| responses.get("2XX"))
                    .or_else(|| responses.get("default"))
                    .unwrap_or(&Value::Null),
            )?;
            let media = &result["content"]["application/json"];
            let shape = resolve(spec, &media["schema"])?;
            let mut example = media
                .get("example")
                .or_else(|| media["examples"].as_object()?.values().next()?.get("value"))
                .or_else(|| shape.get("example"))
                .or_else(|| result["examples"].get("application/json"))
                .cloned()
                .unwrap_or_default();
            runtime::scrub_payload(&mut example);
            let mut route = json!({"schema":input,"required":input["required"],"properties":input["properties"],"bodyRequired":required,"status":status,"operationId":op["operationId"],"example":example});
            let mut params = json!({});
            for list in [&item["parameters"], &op["parameters"]] {
                for p in list.as_array().into_iter().flatten() {
                    let p = resolve(spec, p)?;
                    if p["in"] == "path" {
                        let name = p["name"].as_str().context("Missing path parameter name")?;
                        let spec_field = p.get("schema").unwrap_or(p);
                        params[name] = normalize(spec, spec_field, 0, &mut budget)?;
                    }
                }
            }
            route["params"] = params;
            out.insert(format!("{} {path}", verb.to_uppercase()), route);
        }
    }
    ensure!(
        !out.is_empty(),
        "No supported operations in OpenAPI document"
    );
    Ok(out)
}
pub(crate) fn validate(pattern: &str, route: &Value, path: &str, b: &Value) -> Result<bool> {
    for (segment, value) in pattern.split('/').zip(path.split('/')) {
        if let Some(param) = segment.strip_prefix('{').and_then(|k| k.strip_suffix('}')) {
            if let Some(rule) = route["params"].get(param) {
                let v = match rule["type"].as_str() {
                    Some("integer" | "number" | "boolean") => {
                        serde_json::from_str(value).unwrap_or_default()
                    }
                    _ => json!(value),
                };
                if !jsonschema::validator_for(rule)?.is_valid(&v) {
                    return Ok(false);
                }
            }
        }
    }
    if b.is_null() && route["bodyRequired"] == true {
        return Ok(false);
    }
    if let Some(schema) = route.get("schema") {
        if !b.is_null() || route["required"].as_array().is_some_and(|r| !r.is_empty()) {
            return Ok(jsonschema::validator_for(schema)?.is_valid(b));
        }
    } else if route.get("properties").is_some() || route.get("required").is_some() {
        let mut schema = json!({"type":"object"});
        for k in ["required", "properties"] {
            if !route[k].is_null() {
                schema[k] = route[k].clone();
            }
        }
        return Ok(jsonschema::validator_for(&schema)?.is_valid(b));
    }
    Ok(true)
}
