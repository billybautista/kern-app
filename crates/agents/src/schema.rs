//! JSON extraction and pure-Rust JSON Schema validator for structured agent outputs.
//!
//! Covers the standard Draft 7 / Draft 2020-12 keywords (`type`, `required`,
//! `properties`, `additionalProperties`, `items`, `enum`, `const`, `minLength`,
//! `maxLength`, `minimum`, `maximum`, `exclusiveMinimum`, `exclusiveMaximum`,
//! `minItems`, `maxItems`, `uniqueItems`, `pattern`, `allOf`, `anyOf`, `oneOf`,
//! `not`, and local `$ref` into `$defs`/`definitions`) with path-annotated error messages.

use serde_json::{Map, Value};

const MAX_REF_DEPTH: usize = 32;

/// Extracts a JSON [`Value`] from agent text (either raw JSON, a fenced
/// ```` ```json ```` block, or a balanced `{...}` / `[...]` span).
pub fn extract_json_value(text: &str) -> Result<Value, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("response text is empty; expected JSON".to_owned());
    }

    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        return Ok(val);
    }

    // Search fenced markdown blocks, preferring ```json blocks first.
    let mut json_blocks = Vec::new();
    let mut generic_blocks = Vec::new();
    let mut rest = trimmed;
    while let Some(open_idx) = rest.find("```") {
        let after_open = &rest[open_idx + 3..];
        let Some(nl_idx) = after_open.find('\n') else {
            break;
        };
        let lang = after_open[..nl_idx].trim().to_ascii_lowercase();
        let body_start = &after_open[nl_idx + 1..];
        let Some(close_idx) = body_start.find("```") else {
            break;
        };
        let block = body_start[..close_idx].trim();
        if lang == "json" {
            json_blocks.push(block);
        } else if lang.is_empty() {
            generic_blocks.push(block);
        }
        rest = &body_start[close_idx + 3..];
    }

    for candidate in json_blocks.into_iter().chain(generic_blocks) {
        if let Ok(val) = serde_json::from_str::<Value>(candidate) {
            return Ok(val);
        }
    }

    // Fallback: extract the first balanced top-level `{...}` or `[...]` span.
    if let Some(span) = find_balanced_json_span(trimmed)
        && let Ok(val) = serde_json::from_str::<Value>(span)
    {
        return Ok(val);
    }

    Err("could not parse valid JSON from assistant output".to_owned())
}

fn find_balanced_json_span(text: &str) -> Option<&str> {
    let bytes = text.as_bytes();
    for (start, &b) in bytes.iter().enumerate() {
        if b != b'{' && b != b'[' {
            continue;
        }
        let mut depth = 0usize;
        let mut in_string = false;
        let mut escaped = false;
        for (offset, &ch) in bytes[start..].iter().enumerate() {
            if in_string {
                if escaped {
                    escaped = false;
                } else if ch == b'\\' {
                    escaped = true;
                } else if ch == b'"' {
                    in_string = false;
                }
                continue;
            }
            match ch {
                b'"' => in_string = true,
                b'{' | b'[' => depth += 1,
                b'}' | b']' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return Some(&text[start..=start + offset]);
                    }
                }
                _ => {}
            }
        }
    }
    None
}

/// Extracts JSON from `text` and validates it against `schema`.
pub fn extract_and_validate(text: &str, schema: &Value) -> Result<Value, Vec<String>> {
    let value = extract_json_value(text).map_err(|err| vec![err])?;
    validate_json_schema(schema, &value)?;
    Ok(value)
}

/// The schema as providers with a strict structured output take it (OpenAI's
/// `codex`): every object lists all its properties as required and forbids
/// others. A property that was optional becomes nullable instead, so the
/// agent still may leave it out by answering `null`.
pub fn strict_output_schema(schema: &Value) -> Value {
    let mut strict = schema.clone();
    make_strict(&mut strict);
    strict
}

fn make_strict(node: &mut Value) {
    let Some(map) = node.as_object_mut() else {
        if let Some(items) = node.as_array_mut() {
            items.iter_mut().for_each(make_strict);
        }
        return;
    };
    // Strict mode rejects string lengths; Kern still checks them on the answer.
    map.remove("minLength");
    map.remove("maxLength");
    for key in ["items", "additionalItems", "not"] {
        if let Some(child) = map.get_mut(key) {
            make_strict(child);
        }
    }
    for key in ["anyOf", "oneOf", "allOf", "prefixItems"] {
        if let Some(Value::Array(children)) = map.get_mut(key) {
            children.iter_mut().for_each(make_strict);
        }
    }
    for key in ["$defs", "definitions"] {
        if let Some(Value::Object(defs)) = map.get_mut(key) {
            defs.values_mut().for_each(make_strict);
        }
    }
    let Some(Value::Object(properties)) = map.get_mut("properties") else {
        return;
    };
    properties.values_mut().for_each(make_strict);
    let names: Vec<String> = properties.keys().cloned().collect();
    let required: Vec<String> = map
        .get("required")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    if let Some(Value::Object(properties)) = map.get_mut("properties") {
        for (name, property) in properties.iter_mut() {
            if !required.contains(name) {
                make_nullable(property);
            }
        }
    }
    map.insert(
        "required".to_owned(),
        Value::Array(names.into_iter().map(Value::String).collect()),
    );
    map.entry("additionalProperties".to_owned())
        .or_insert(Value::Bool(false));
}

fn make_nullable(property: &mut Value) {
    let null = Value::String("null".to_owned());
    match property.get_mut("type") {
        Some(Value::String(kind)) if kind != "null" => {
            let kind = Value::String(std::mem::take(kind));
            property["type"] = Value::Array(vec![kind, null]);
            // An enum must list the null it now accepts.
            if let Some(Value::Array(values)) = property.get_mut("enum") {
                values.push(Value::Null);
            }
        }
        Some(Value::Array(kinds)) => {
            if !kinds.contains(&null) {
                kinds.push(null);
            }
        }
        Some(_) => {}
        None => {
            let original = std::mem::take(property);
            *property = serde_json::json!({ "anyOf": [original, { "type": "null" }] });
        }
    }
}

/// Removes the `null` an agent answered for a property the original schema
/// left optional, as a strict provider must answer every property.
pub fn drop_optional_nulls(schema: &Value, value: &mut Value) {
    match value {
        Value::Object(fields) => {
            let required: Vec<&str> = schema
                .get("required")
                .and_then(Value::as_array)
                .map(|list| list.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            fields.retain(|name, field| !field.is_null() || required.contains(&name.as_str()));
            if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
                for (name, field) in fields.iter_mut() {
                    if let Some(property) = properties.get(name) {
                        drop_optional_nulls(property, field);
                    }
                }
            }
        }
        Value::Array(items) => {
            if let Some(item_schema) = schema.get("items") {
                for item in items {
                    drop_optional_nulls(item_schema, item);
                }
            }
        }
        _ => {}
    }
}

/// [`extract_and_validate`] for the answer of a strict provider: the `null`s
/// it gave for optional properties go before validating against `schema`.
pub fn extract_strict_and_validate(text: &str, schema: &Value) -> Result<Value, Vec<String>> {
    let mut value = extract_json_value(text).map_err(|err| vec![err])?;
    drop_optional_nulls(schema, &mut value);
    validate_json_schema(schema, &value)?;
    Ok(value)
}

/// Validates `instance` against `schema`, returning path-annotated error messages on failure.
pub fn validate_json_schema(schema: &Value, instance: &Value) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();
    validate_node(schema, schema, instance, "$", 0, &mut errors);
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn validate_node(
    root: &Value,
    schema: &Value,
    instance: &Value,
    path: &str,
    depth: usize,
    errors: &mut Vec<String>,
) {
    if depth > MAX_REF_DEPTH {
        errors.push(format!("{path}: exceeded maximum $ref resolution depth"));
        return;
    }

    match schema {
        Value::Bool(true) => {}
        Value::Bool(false) => {
            errors.push(format!("{path}: schema forbids any value"));
        }
        Value::Object(obj) => validate_object_schema(root, obj, instance, path, depth, errors),
        _ => {
            errors.push(format!("{path}: invalid JSON schema node"));
        }
    }
}

fn validate_object_schema(
    root: &Value,
    schema: &Map<String, Value>,
    instance: &Value,
    path: &str,
    depth: usize,
    errors: &mut Vec<String>,
) {
    if let Some(Value::String(ref_ptr)) = schema.get("$ref") {
        match resolve_local_ref(root, ref_ptr) {
            Some(target) => validate_node(root, target, instance, path, depth + 1, errors),
            None => errors.push(format!("{path}: unresolved local $ref '{ref_ptr}'")),
        }
        return;
    }

    if let Some(type_val) = schema.get("type") {
        validate_type(type_val, instance, path, errors);
    }

    if let Some(const_val) = schema.get("const")
        && instance != const_val
    {
        errors.push(format!("{path}: expected constant value {const_val}"));
    }

    if let Some(Value::Array(allowed)) = schema.get("enum")
        && !allowed.contains(instance)
    {
        errors.push(format!(
            "{path}: value is not one of the allowed enum values"
        ));
    }

    if let Some(Value::Array(all_of)) = schema.get("allOf") {
        for sub in all_of {
            validate_node(root, sub, instance, path, depth + 1, errors);
        }
    }

    if let Some(Value::Array(any_of)) = schema.get("anyOf") {
        let matched = any_of.iter().any(|sub| {
            let mut sub_errors = Vec::new();
            validate_node(root, sub, instance, path, depth + 1, &mut sub_errors);
            sub_errors.is_empty()
        });
        if !matched {
            errors.push(format!("{path}: value did not match any schema in anyOf"));
        }
    }

    if let Some(Value::Array(one_of)) = schema.get("oneOf") {
        let matches = one_of
            .iter()
            .filter(|sub| {
                let mut sub_errors = Vec::new();
                validate_node(root, sub, instance, path, depth + 1, &mut sub_errors);
                sub_errors.is_empty()
            })
            .count();
        if matches != 1 {
            errors.push(format!(
                "{path}: expected value to match exactly one schema in oneOf (matched {matches})"
            ));
        }
    }

    if let Some(not_schema) = schema.get("not") {
        let mut sub_errors = Vec::new();
        validate_node(root, not_schema, instance, path, depth + 1, &mut sub_errors);
        if sub_errors.is_empty() {
            errors.push(format!("{path}: value must not match 'not' schema"));
        }
    }

    match instance {
        Value::String(s) => validate_string(schema, s, path, errors),
        Value::Number(n) => validate_number(schema, n, path, errors),
        Value::Array(items) => validate_array(root, schema, items, path, depth, errors),
        Value::Object(obj) => validate_object(root, schema, obj, path, depth, errors),
        Value::Null | Value::Bool(_) => {}
    }
}

fn resolve_local_ref<'a>(root: &'a Value, reference: &str) -> Option<&'a Value> {
    let pointer = reference.strip_prefix('#')?;
    if pointer.is_empty() {
        return Some(root);
    }
    root.pointer(pointer)
}

fn validate_type(type_val: &Value, instance: &Value, path: &str, errors: &mut Vec<String>) {
    match type_val {
        Value::String(expected) => {
            if !matches_json_type(expected, instance) {
                errors.push(format!(
                    "{path}: expected type '{expected}', got '{}'",
                    json_type_name(instance)
                ));
            }
        }
        Value::Array(types) => {
            let expected_list: Vec<&str> = types.iter().filter_map(Value::as_str).collect();
            if !expected_list.iter().any(|t| matches_json_type(t, instance)) {
                errors.push(format!(
                    "{path}: expected one of [{}], got '{}'",
                    expected_list.join(", "),
                    json_type_name(instance)
                ));
            }
        }
        _ => {}
    }
}

fn matches_json_type(expected: &str, instance: &Value) -> bool {
    match expected {
        "null" => instance.is_null(),
        "boolean" => instance.is_boolean(),
        "string" => instance.is_string(),
        "array" => instance.is_array(),
        "object" => instance.is_object(),
        "number" => instance.is_number(),
        "integer" => match instance {
            Value::Number(n) => {
                n.is_i64()
                    || n.is_u64()
                    || n.as_f64()
                        .is_some_and(|f| f.is_finite() && f.fract() == 0.0)
            }
            _ => false,
        },
        _ => true,
    }
}

fn json_type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn validate_string(schema: &Map<String, Value>, s: &str, path: &str, errors: &mut Vec<String>) {
    let char_len = s.chars().count();
    if let Some(min_len) = schema.get("minLength").and_then(Value::as_u64)
        && (char_len as u64) < min_len
    {
        errors.push(format!(
            "{path}: string length {char_len} is less than minLength {min_len}"
        ));
    }
    if let Some(max_len) = schema.get("maxLength").and_then(Value::as_u64)
        && (char_len as u64) > max_len
    {
        errors.push(format!(
            "{path}: string length {char_len} exceeds maxLength {max_len}"
        ));
    }
    if let Some(Value::String(pattern)) = schema.get("pattern") {
        match pattern_matches(pattern, s) {
            Ok(true) => {}
            Ok(false) => {
                errors.push(format!("{path}: string does not match pattern '{pattern}'"));
            }
            Err(err) => {
                errors.push(format!("{path}: invalid schema pattern '{pattern}': {err}"));
            }
        }
    }
}

fn validate_number(
    schema: &Map<String, Value>,
    n: &serde_json::Number,
    path: &str,
    errors: &mut Vec<String>,
) {
    let Some(val) = n.as_f64() else {
        return;
    };
    if let Some(min) = schema.get("minimum").and_then(Value::as_f64)
        && val < min
    {
        errors.push(format!("{path}: value {val} is less than minimum {min}"));
    }
    if let Some(max) = schema.get("maximum").and_then(Value::as_f64)
        && val > max
    {
        errors.push(format!("{path}: value {val} exceeds maximum {max}"));
    }
    if let Some(ex_min) = schema.get("exclusiveMinimum").and_then(Value::as_f64)
        && val <= ex_min
    {
        errors.push(format!(
            "{path}: value {val} must be strictly greater than {ex_min}"
        ));
    }
    if let Some(ex_max) = schema.get("exclusiveMaximum").and_then(Value::as_f64)
        && val >= ex_max
    {
        errors.push(format!(
            "{path}: value {val} must be strictly less than {ex_max}"
        ));
    }
}

fn validate_array(
    root: &Value,
    schema: &Map<String, Value>,
    items: &[Value],
    path: &str,
    depth: usize,
    errors: &mut Vec<String>,
) {
    if let Some(min_items) = schema.get("minItems").and_then(Value::as_u64)
        && (items.len() as u64) < min_items
    {
        errors.push(format!(
            "{path}: array length {} is less than minItems {min_items}",
            items.len()
        ));
    }
    if let Some(max_items) = schema.get("maxItems").and_then(Value::as_u64)
        && (items.len() as u64) > max_items
    {
        errors.push(format!(
            "{path}: array length {} exceeds maxItems {max_items}",
            items.len()
        ));
    }
    if schema.get("uniqueItems").and_then(Value::as_bool) == Some(true) {
        for i in 0..items.len() {
            for j in (i + 1)..items.len() {
                if items[i] == items[j] {
                    errors.push(format!("{path}: duplicate items at indices {i} and {j}"));
                    break;
                }
            }
        }
    }
    if let Some(item_schema) = schema.get("items") {
        match item_schema {
            Value::Array(tuple_schemas) => {
                for (idx, (item, sub)) in items.iter().zip(tuple_schemas.iter()).enumerate() {
                    let child_path = format!("{path}[{idx}]");
                    validate_node(root, sub, item, &child_path, depth + 1, errors);
                }
            }
            sub => {
                for (idx, item) in items.iter().enumerate() {
                    let child_path = format!("{path}[{idx}]");
                    validate_node(root, sub, item, &child_path, depth + 1, errors);
                }
            }
        }
    }
}

fn validate_object(
    root: &Value,
    schema: &Map<String, Value>,
    obj: &Map<String, Value>,
    path: &str,
    depth: usize,
    errors: &mut Vec<String>,
) {
    if let Some(Value::Array(required)) = schema.get("required") {
        for req in required {
            if let Some(key) = req.as_str()
                && !obj.contains_key(key)
            {
                errors.push(format!("{path}: missing required property '{key}'"));
            }
        }
    }

    let props = schema.get("properties").and_then(Value::as_object);
    if let Some(props) = props {
        for (key, prop_schema) in props {
            if let Some(val) = obj.get(key) {
                let child_path = format!("{path}.{key}");
                validate_node(root, prop_schema, val, &child_path, depth + 1, errors);
            }
        }
    }

    if let Some(add_props) = schema.get("additionalProperties") {
        for (key, val) in obj {
            let defined = props.is_some_and(|p| p.contains_key(key));
            if defined {
                continue;
            }
            match add_props {
                Value::Bool(true) => {}
                Value::Bool(false) => {
                    errors.push(format!("{path}.{key}: additional property is not allowed"));
                }
                sub => {
                    let child_path = format!("{path}.{key}");
                    validate_node(root, sub, val, &child_path, depth + 1, errors);
                }
            }
        }
    }
}

// --- Compact pure-Rust regex matcher for JSON Schema `pattern` keyword ---

#[derive(Debug, Clone)]
enum Expr {
    Alt(Vec<Expr>),
    Seq(Vec<Expr>),
    Repeat {
        inner: Box<Expr>,
        min: usize,
        max: Option<usize>,
    },
    Atom(Atom),
}

#[derive(Debug, Clone)]
enum Atom {
    Any,
    StartAnchor,
    EndAnchor,
    Literal(char),
    Class {
        negated: bool,
        items: Vec<ClassItem>,
    },
}

#[derive(Debug, Clone)]
enum ClassItem {
    Single(char),
    Range(char, char),
    Digit,
    NonDigit,
    Word,
    NonWord,
    Space,
    NonSpace,
}

fn pattern_matches(pattern: &str, text: &str) -> Result<bool, String> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut pos = 0usize;
    let expr = parse_alt(&chars, &mut pos)?;
    if pos != chars.len() {
        return Err(format!("unexpected trailing character at index {pos}"));
    }

    let input: Vec<char> = text.chars().collect();
    // JSON Schema `pattern` is unanchored unless `^`/`$` are present.
    for start in 0..=input.len() {
        let mut states = vec![start];
        eval_expr(&expr, &input, &mut states);
        if !states.is_empty() {
            return Ok(true);
        }
    }
    Ok(false)
}

fn parse_alt(chars: &[char], pos: &mut usize) -> Result<Expr, String> {
    let mut branches = vec![parse_seq(chars, pos)?];
    while *pos < chars.len() && chars[*pos] == '|' {
        *pos += 1;
        branches.push(parse_seq(chars, pos)?);
    }
    if branches.len() == 1 {
        Ok(branches.remove(0))
    } else {
        Ok(Expr::Alt(branches))
    }
}

fn parse_seq(chars: &[char], pos: &mut usize) -> Result<Expr, String> {
    let mut items = Vec::new();
    while *pos < chars.len() && chars[*pos] != '|' && chars[*pos] != ')' {
        let mut atom = parse_atom(chars, pos)?;
        if *pos < chars.len() {
            match chars[*pos] {
                '*' => {
                    *pos += 1;
                    atom = Expr::Repeat {
                        inner: Box::new(atom),
                        min: 0,
                        max: None,
                    };
                }
                '+' => {
                    *pos += 1;
                    atom = Expr::Repeat {
                        inner: Box::new(atom),
                        min: 1,
                        max: None,
                    };
                }
                '?' => {
                    *pos += 1;
                    atom = Expr::Repeat {
                        inner: Box::new(atom),
                        min: 0,
                        max: Some(1),
                    };
                }
                '{' => {
                    if let Some((min, max)) = try_parse_brace_quantifier(chars, pos) {
                        atom = Expr::Repeat {
                            inner: Box::new(atom),
                            min,
                            max,
                        };
                    }
                }
                _ => {}
            }
        }
        items.push(atom);
    }
    Ok(Expr::Seq(items))
}

fn try_parse_brace_quantifier(chars: &[char], pos: &mut usize) -> Option<(usize, Option<usize>)> {
    let saved = *pos;
    *pos += 1; // skip '{'
    let min = parse_usize(chars, pos)?;
    if *pos >= chars.len() {
        *pos = saved;
        return None;
    }
    if chars[*pos] == '}' {
        *pos += 1;
        return Some((min, Some(min)));
    }
    if chars[*pos] == ',' {
        *pos += 1;
        if *pos < chars.len() && chars[*pos] == '}' {
            *pos += 1;
            return Some((min, None));
        }
        let max = parse_usize(chars, pos)?;
        if *pos < chars.len() && chars[*pos] == '}' {
            *pos += 1;
            return Some((min, Some(max)));
        }
    }
    *pos = saved;
    None
}

fn parse_usize(chars: &[char], pos: &mut usize) -> Option<usize> {
    let start = *pos;
    while *pos < chars.len() && chars[*pos].is_ascii_digit() {
        *pos += 1;
    }
    if *pos == start {
        return None;
    }
    let s: String = chars[start..*pos].iter().collect();
    s.parse::<usize>().ok()
}

fn parse_atom(chars: &[char], pos: &mut usize) -> Result<Expr, String> {
    let ch = chars[*pos];
    match ch {
        '(' => {
            *pos += 1;
            // Support non-capturing `(?:...)`.
            if *pos + 1 < chars.len() && chars[*pos] == '?' && chars[*pos + 1] == ':' {
                *pos += 2;
            }
            let inner = parse_alt(chars, pos)?;
            if *pos >= chars.len() || chars[*pos] != ')' {
                return Err("unclosed group '('".to_owned());
            }
            *pos += 1;
            Ok(inner)
        }
        '[' => parse_class(chars, pos),
        '.' => {
            *pos += 1;
            Ok(Expr::Atom(Atom::Any))
        }
        '^' => {
            *pos += 1;
            Ok(Expr::Atom(Atom::StartAnchor))
        }
        '$' => {
            *pos += 1;
            Ok(Expr::Atom(Atom::EndAnchor))
        }
        '\\' => {
            *pos += 1;
            if *pos >= chars.len() {
                return Err("trailing backslash".to_owned());
            }
            let esc = chars[*pos];
            *pos += 1;
            Ok(Expr::Atom(match esc {
                'd' => Atom::Class {
                    negated: false,
                    items: vec![ClassItem::Digit],
                },
                'D' => Atom::Class {
                    negated: false,
                    items: vec![ClassItem::NonDigit],
                },
                'w' => Atom::Class {
                    negated: false,
                    items: vec![ClassItem::Word],
                },
                'W' => Atom::Class {
                    negated: false,
                    items: vec![ClassItem::NonWord],
                },
                's' => Atom::Class {
                    negated: false,
                    items: vec![ClassItem::Space],
                },
                'S' => Atom::Class {
                    negated: false,
                    items: vec![ClassItem::NonSpace],
                },
                'n' => Atom::Literal('\n'),
                'r' => Atom::Literal('\r'),
                't' => Atom::Literal('\t'),
                other => Atom::Literal(other),
            }))
        }
        other => {
            *pos += 1;
            Ok(Expr::Atom(Atom::Literal(other)))
        }
    }
}

fn parse_class(chars: &[char], pos: &mut usize) -> Result<Expr, String> {
    *pos += 1; // skip '['
    let negated = if *pos < chars.len() && chars[*pos] == '^' {
        *pos += 1;
        true
    } else {
        false
    };
    let mut items = Vec::new();
    while *pos < chars.len() && chars[*pos] != ']' {
        let item = parse_class_item(chars, pos)?;
        if let ClassItem::Single(start_ch) = item
            && *pos + 1 < chars.len()
            && chars[*pos] == '-'
            && chars[*pos + 1] != ']'
        {
            *pos += 1; // skip '-'
            if let ClassItem::Single(end_ch) = parse_class_item(chars, pos)? {
                items.push(ClassItem::Range(start_ch, end_ch));
                continue;
            }
        }
        items.push(item);
    }
    if *pos >= chars.len() || chars[*pos] != ']' {
        return Err("unclosed character class '['".to_owned());
    }
    *pos += 1;
    Ok(Expr::Atom(Atom::Class { negated, items }))
}

fn parse_class_item(chars: &[char], pos: &mut usize) -> Result<ClassItem, String> {
    if chars[*pos] == '\\' {
        *pos += 1;
        if *pos >= chars.len() {
            return Err("trailing backslash in character class".to_owned());
        }
        let esc = chars[*pos];
        *pos += 1;
        return Ok(match esc {
            'd' => ClassItem::Digit,
            'D' => ClassItem::NonDigit,
            'w' => ClassItem::Word,
            'W' => ClassItem::NonWord,
            's' => ClassItem::Space,
            'S' => ClassItem::NonSpace,
            'n' => ClassItem::Single('\n'),
            'r' => ClassItem::Single('\r'),
            't' => ClassItem::Single('\t'),
            other => ClassItem::Single(other),
        });
    }
    let ch = chars[*pos];
    *pos += 1;
    Ok(ClassItem::Single(ch))
}

fn eval_expr(expr: &Expr, input: &[char], states: &mut Vec<usize>) {
    match expr {
        Expr::Alt(branches) => {
            let mut next = Vec::new();
            for branch in branches {
                let mut branch_states = states.clone();
                eval_expr(branch, input, &mut branch_states);
                next.extend(branch_states);
            }
            dedup_states(&mut next);
            *states = next;
        }
        Expr::Seq(seq) => {
            for item in seq {
                eval_expr(item, input, states);
                if states.is_empty() {
                    break;
                }
            }
        }
        Expr::Repeat { inner, min, max } => {
            let mut current = states.clone();
            for _ in 0..*min {
                eval_expr(inner, input, &mut current);
                if current.is_empty() {
                    states.clear();
                    return;
                }
            }
            let mut results = current.clone();
            let mut count = *min;
            while max.is_none_or(|m| count < m) {
                let mut next = current.clone();
                eval_expr(inner, input, &mut next);
                // Prevent zero-width infinite loops.
                next.retain(|pos| !results.contains(pos));
                if next.is_empty() {
                    break;
                }
                results.extend(&next);
                dedup_states(&mut results);
                current = next;
                count += 1;
            }
            dedup_states(&mut results);
            *states = results;
        }
        Expr::Atom(atom) => {
            let mut next = Vec::new();
            for &idx in states.iter() {
                match atom {
                    Atom::StartAnchor => {
                        if idx == 0 {
                            next.push(idx);
                        }
                    }
                    Atom::EndAnchor => {
                        if idx == input.len() {
                            next.push(idx);
                        }
                    }
                    Atom::Any => {
                        if idx < input.len() && input[idx] != '\n' {
                            next.push(idx + 1);
                        }
                    }
                    Atom::Literal(ch) => {
                        if idx < input.len() && input[idx] == *ch {
                            next.push(idx + 1);
                        }
                    }
                    Atom::Class { negated, items } => {
                        if idx < input.len() {
                            let matched = items.iter().any(|it| match_class_item(it, input[idx]));
                            if matched != *negated {
                                next.push(idx + 1);
                            }
                        }
                    }
                }
            }
            dedup_states(&mut next);
            *states = next;
        }
    }
}

fn match_class_item(item: &ClassItem, ch: char) -> bool {
    match item {
        ClassItem::Single(c) => ch == *c,
        ClassItem::Range(a, b) => ch >= *a && ch <= *b,
        ClassItem::Digit => ch.is_ascii_digit(),
        ClassItem::NonDigit => !ch.is_ascii_digit(),
        ClassItem::Word => ch.is_ascii_alphanumeric() || ch == '_',
        ClassItem::NonWord => !(ch.is_ascii_alphanumeric() || ch == '_'),
        ClassItem::Space => ch.is_whitespace(),
        ClassItem::NonSpace => !ch.is_whitespace(),
    }
}

fn dedup_states(states: &mut Vec<usize>) {
    states.sort_unstable();
    states.dedup();
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_strict_schema_requires_every_property_and_nulls_go_back_out() {
        let schema = json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["summary"],
            "properties": {
                "summary": { "type": "string", "minLength": 1 },
                "workflow": {
                    "type": "object",
                    "required": ["route"],
                    "properties": {
                        "route": { "type": "string", "enum": ["short", "full"] },
                        "reason": { "type": "string" }
                    }
                },
                "plan": { "type": "array", "items": { "type": "string" } }
            }
        });
        let strict = strict_output_schema(&schema);
        assert_eq!(strict["required"], json!(["plan", "summary", "workflow"]));
        assert!(strict["properties"]["summary"].get("minLength").is_none());
        assert_eq!(
            strict["properties"]["plan"]["type"],
            json!(["array", "null"])
        );
        assert_eq!(
            strict["properties"]["workflow"]["type"],
            json!(["object", "null"])
        );
        assert_eq!(
            strict["properties"]["workflow"]["required"],
            json!(["reason", "route"])
        );
        assert_eq!(
            strict["properties"]["workflow"]["additionalProperties"],
            json!(false)
        );
        assert_eq!(
            strict["properties"]["workflow"]["properties"]["reason"]["type"],
            json!(["string", "null"])
        );

        let answer = r#"{"summary":"s","workflow":{"route":"full","reason":null},"plan":null}"#;
        let value = extract_strict_and_validate(answer, &schema).unwrap();
        assert_eq!(
            value,
            json!({ "summary": "s", "workflow": { "route": "full" } })
        );
    }

    #[test]
    fn extracts_raw_and_fenced_json_and_validates_schema() {
        let schema = json!({
            "type": "object",
            "required": ["status", "items"],
            "additionalProperties": false,
            "properties": {
                "status": { "type": "string", "enum": ["ok", "error"] },
                "code": { "type": "string", "pattern": "^FEAT-[0-9]{3}$" },
                "items": {
                    "type": "array",
                    "minItems": 1,
                    "items": { "$ref": "#/$defs/item" }
                }
            },
            "$defs": {
                "item": {
                    "type": "object",
                    "required": ["name", "score"],
                    "properties": {
                        "name": { "type": "string", "minLength": 1 },
                        "score": { "type": "integer", "minimum": 0, "maximum": 100 }
                    }
                }
            }
        });

        let fenced = "Here is the result:\n```json\n{\"status\":\"ok\",\"code\":\"FEAT-009\",\"items\":[{\"name\":\"a\",\"score\":95}]}\n```\n";
        let val = extract_and_validate(fenced, &schema).unwrap();
        assert_eq!(val["status"], "ok");

        let invalid = json!({
            "status": "unknown",
            "code": "BAD",
            "extra": true,
            "items": [{"name": "", "score": 150}]
        });
        let errs = validate_json_schema(&schema, &invalid).unwrap_err();
        assert!(errs.iter().any(|e| e.contains("$.status")), "{errs:?}");
        assert!(errs.iter().any(|e| e.contains("$.code")), "{errs:?}");
        assert!(errs.iter().any(|e| e.contains("$.extra")), "{errs:?}");
        assert!(
            errs.iter().any(|e| e.contains("$.items[0].name")),
            "{errs:?}"
        );
        assert!(
            errs.iter().any(|e| e.contains("$.items[0].score")),
            "{errs:?}"
        );
    }
}
