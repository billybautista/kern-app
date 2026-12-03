//! Pure-Rust positional YAML parser returning a tree with 1-based line and column
//! spans on every node and syntax error.

use std::fmt;

/// 1-based source location in a YAML document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    pub line: u32,
    pub column: u32,
}

impl Span {
    pub const fn new(line: u32, column: u32) -> Self {
        Self { line, column }
    }
}

/// Scalar value in YAML.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum YamlScalar {
    Null,
    Bool(bool),
    Int(i64),
    Str(String),
}

/// YAML AST node value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum YamlValue {
    Scalar(YamlScalar),
    Sequence(Vec<MarkedYaml>),
    /// Ordered key-value pairs preserving exact key spans for diagnostics.
    Mapping(Vec<(MarkedYaml, MarkedYaml)>),
}

/// YAML AST node annotated with its exact 1-based source position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkedYaml {
    pub span: Span,
    pub value: YamlValue,
}

impl MarkedYaml {
    pub fn as_str(&self) -> Option<&str> {
        match &self.value {
            YamlValue::Scalar(YamlScalar::Str(s)) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match &self.value {
            YamlValue::Scalar(YamlScalar::Int(n)) => Some(*n),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match &self.value {
            YamlValue::Scalar(YamlScalar::Bool(b)) => Some(*b),
            _ => None,
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self.value, YamlValue::Scalar(YamlScalar::Null))
    }

    pub fn as_sequence(&self) -> Option<&[MarkedYaml]> {
        match &self.value {
            YamlValue::Sequence(items) => Some(items.as_slice()),
            _ => None,
        }
    }

    pub fn as_mapping(&self) -> Option<&[(MarkedYaml, MarkedYaml)]> {
        match &self.value {
            YamlValue::Mapping(entries) => Some(entries.as_slice()),
            _ => None,
        }
    }

    pub fn type_label(&self) -> &'static str {
        match &self.value {
            YamlValue::Scalar(YamlScalar::Null) => "null",
            YamlValue::Scalar(YamlScalar::Bool(_)) => "boolean",
            YamlValue::Scalar(YamlScalar::Int(_)) => "integer",
            YamlValue::Scalar(YamlScalar::Str(_)) => "string",
            YamlValue::Sequence(_) => "list",
            YamlValue::Mapping(_) => "object",
        }
    }
}

/// Syntax error with 1-based line and column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YamlParseError {
    pub span: Span,
    pub message: String,
}

impl fmt::Display for YamlParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "YAML error at line {}, column {}: {}",
            self.span.line, self.span.column, self.message
        )
    }
}

impl std::error::Error for YamlParseError {}

struct Line<'a> {
    number: u32,
    indent: usize,
    raw: &'a str,
    trimmed: &'a str,
}

/// Parses a single YAML document into a position-annotated [`MarkedYaml`] tree.
pub fn parse_yaml(input: &str) -> Result<MarkedYaml, YamlParseError> {
    let mut lines = Vec::new();
    for (idx, raw_line) in input.lines().enumerate() {
        let line_no = u32::try_from(idx + 1).unwrap_or(u32::MAX);
        let raw = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let mut indent = 0usize;
        for b in raw.bytes() {
            match b {
                b' ' => indent += 1,
                b'\t' => {
                    return Err(YamlParseError {
                        span: Span::new(line_no, u32::try_from(indent + 1).unwrap_or(1)),
                        message: "no se permiten tabulaciones en la indentación YAML".to_owned(),
                    });
                }
                _ => break,
            }
        }
        let rest = &raw[indent..];
        let trimmed = rest.trim_end();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if indent == 0 && (trimmed == "---" || trimmed == "...") {
            continue;
        }
        lines.push(Line {
            number: line_no,
            indent,
            raw,
            trimmed,
        });
    }

    if lines.is_empty() {
        return Ok(MarkedYaml {
            span: Span::new(1, 1),
            value: YamlValue::Scalar(YamlScalar::Null),
        });
    }

    let mut cursor = 0usize;
    let first_indent = lines[0].indent;
    let node = parse_block(&lines, &mut cursor, first_indent)?;
    if cursor < lines.len() {
        let extra = &lines[cursor];
        return Err(YamlParseError {
            span: Span::new(extra.number, u32::try_from(extra.indent + 1).unwrap_or(1)),
            message: format!("contenido YAML inesperado: '{}'", extra.trimmed),
        });
    }
    Ok(node)
}

fn parse_block(
    lines: &[Line<'_>],
    cursor: &mut usize,
    expected_indent: usize,
) -> Result<MarkedYaml, YamlParseError> {
    let line = &lines[*cursor];
    if line.indent < expected_indent {
        return Ok(MarkedYaml {
            span: Span::new(line.number, u32::try_from(line.indent + 1).unwrap_or(1)),
            value: YamlValue::Scalar(YamlScalar::Null),
        });
    }

    let col = u32::try_from(line.indent + 1).unwrap_or(1);
    if is_seq_line(line.trimmed) {
        return parse_sequence(lines, cursor, line.indent);
    }
    if line.trimmed.starts_with('[') || line.trimmed.starts_with('{') {
        let mut p = FlowParser::new(line.trimmed, line.number, col);
        let node = p.parse_value()?;
        p.expect_end()?;
        *cursor += 1;
        return Ok(node);
    }
    if find_mapping_colon(line.trimmed).is_some() {
        return parse_mapping(lines, cursor, line.indent);
    }

    let scalar = parse_inline_value(line.trimmed, line.number, col)?;
    *cursor += 1;
    Ok(scalar)
}

fn is_seq_line(s: &str) -> bool {
    s == "-" || s.starts_with("- ")
}

fn parse_sequence(
    lines: &[Line<'_>],
    cursor: &mut usize,
    seq_indent: usize,
) -> Result<MarkedYaml, YamlParseError> {
    let start_line = &lines[*cursor];
    let start_span = Span::new(
        start_line.number,
        u32::try_from(seq_indent + 1).unwrap_or(1),
    );
    let mut items = Vec::new();

    while *cursor < lines.len() {
        let line = &lines[*cursor];
        if line.indent < seq_indent {
            break;
        }
        if line.indent > seq_indent {
            return Err(YamlParseError {
                span: Span::new(line.number, u32::try_from(line.indent + 1).unwrap_or(1)),
                message: "indentación inconsistente dentro de una lista".to_owned(),
            });
        }
        if !is_seq_line(line.trimmed) {
            break;
        }

        let after_dash = line.trimmed.strip_prefix('-').unwrap_or("");
        let spaces_after = after_dash.len() - after_dash.trim_start_matches(' ').len();
        let rest = after_dash.trim_start_matches(' ');
        let item_indent = seq_indent + 1 + spaces_after;
        let item_col = u32::try_from(item_indent + 1).unwrap_or(1);

        if rest.is_empty() || rest.starts_with('#') {
            *cursor += 1;
            if *cursor < lines.len() && lines[*cursor].indent > seq_indent {
                let child_indent = lines[*cursor].indent;
                items.push(parse_block(lines, cursor, child_indent)?);
            } else {
                items.push(MarkedYaml {
                    span: Span::new(line.number, u32::try_from(seq_indent + 1).unwrap_or(1)),
                    value: YamlValue::Scalar(YamlScalar::Null),
                });
            }
            continue;
        }

        // Inline nested mapping starting on the `- key: value` line.
        if !rest.starts_with('{') && !rest.starts_with('[') && find_mapping_colon(rest).is_some() {
            let map = parse_compact_mapping(lines, cursor, line.number, item_indent, rest)?;
            items.push(map);
            continue;
        }

        if let Some(block_style) = parse_block_scalar_header(rest) {
            *cursor += 1;
            let text = read_block_scalar(lines, cursor, seq_indent, block_style);
            items.push(MarkedYaml {
                span: Span::new(line.number, item_col),
                value: YamlValue::Scalar(YamlScalar::Str(text)),
            });
            continue;
        }

        let val = parse_inline_value(rest, line.number, item_col)?;
        *cursor += 1;
        items.push(val);
    }

    Ok(MarkedYaml {
        span: start_span,
        value: YamlValue::Sequence(items),
    })
}

fn parse_compact_mapping(
    lines: &[Line<'_>],
    cursor: &mut usize,
    first_line_no: u32,
    map_indent: usize,
    first_rest: &str,
) -> Result<MarkedYaml, YamlParseError> {
    let first_col = u32::try_from(map_indent + 1).unwrap_or(1);
    let mut entries = Vec::new();

    let (k, v) = parse_mapping_entry_from_slice(
        lines,
        cursor,
        first_line_no,
        map_indent,
        first_col,
        first_rest,
    )?;
    entries.push((k, v));

    while *cursor < lines.len() {
        let line = &lines[*cursor];
        if line.indent < map_indent {
            break;
        }
        if line.indent > map_indent {
            return Err(YamlParseError {
                span: Span::new(line.number, u32::try_from(line.indent + 1).unwrap_or(1)),
                message: "indentación inesperada dentro de un elemento de lista".to_owned(),
            });
        }
        if is_seq_line(line.trimmed) {
            break;
        }
        let col = u32::try_from(line.indent + 1).unwrap_or(1);
        let (key, val) = parse_mapping_entry_from_slice(
            lines,
            cursor,
            line.number,
            map_indent,
            col,
            line.trimmed,
        )?;
        check_duplicate_key(&entries, &key)?;
        entries.push((key, val));
    }

    Ok(MarkedYaml {
        span: Span::new(first_line_no, first_col),
        value: YamlValue::Mapping(entries),
    })
}

fn parse_mapping(
    lines: &[Line<'_>],
    cursor: &mut usize,
    map_indent: usize,
) -> Result<MarkedYaml, YamlParseError> {
    let start_line = &lines[*cursor];
    let start_span = Span::new(
        start_line.number,
        u32::try_from(map_indent + 1).unwrap_or(1),
    );
    let mut entries = Vec::new();

    while *cursor < lines.len() {
        let line = &lines[*cursor];
        if line.indent < map_indent {
            break;
        }
        if line.indent > map_indent {
            return Err(YamlParseError {
                span: Span::new(line.number, u32::try_from(line.indent + 1).unwrap_or(1)),
                message: "indentación inesperada en el bloque YAML".to_owned(),
            });
        }
        if is_seq_line(line.trimmed) {
            break;
        }
        let col = u32::try_from(line.indent + 1).unwrap_or(1);
        let (key, val) = parse_mapping_entry_from_slice(
            lines,
            cursor,
            line.number,
            map_indent,
            col,
            line.trimmed,
        )?;
        check_duplicate_key(&entries, &key)?;
        entries.push((key, val));
    }

    Ok(MarkedYaml {
        span: start_span,
        value: YamlValue::Mapping(entries),
    })
}

fn check_duplicate_key(
    entries: &[(MarkedYaml, MarkedYaml)],
    key: &MarkedYaml,
) -> Result<(), YamlParseError> {
    if let Some(name) = key.as_str()
        && entries
            .iter()
            .any(|(existing, _)| existing.as_str() == Some(name))
    {
        return Err(YamlParseError {
            span: key.span,
            message: format!("clave duplicada '{name}'"),
        });
    }
    Ok(())
}

fn parse_mapping_entry_from_slice(
    lines: &[Line<'_>],
    cursor: &mut usize,
    line_no: u32,
    entry_indent: usize,
    key_col: u32,
    slice: &str,
) -> Result<(MarkedYaml, MarkedYaml), YamlParseError> {
    let Some(colon_idx) = find_mapping_colon(slice) else {
        return Err(YamlParseError {
            span: Span::new(line_no, key_col),
            message: format!("se esperaba 'clave: valor' en '{slice}'"),
        });
    };

    let raw_key = slice[..colon_idx].trim();
    if raw_key.is_empty() {
        return Err(YamlParseError {
            span: Span::new(line_no, key_col),
            message: "la clave YAML no puede estar vacía".to_owned(),
        });
    }
    let key_str = unquote_or_plain_key(raw_key, line_no, key_col)?;
    let key_node = MarkedYaml {
        span: Span::new(line_no, key_col),
        value: YamlValue::Scalar(YamlScalar::Str(key_str)),
    };

    let after_colon = &slice[colon_idx + 1..];
    let ws_after = after_colon.len() - after_colon.trim_start_matches(' ').len();
    let val_str = after_colon.trim_start_matches(' ');
    let val_col = key_col + u32::try_from(colon_idx + 1 + ws_after).unwrap_or(0);

    *cursor += 1;

    if val_str.is_empty() || val_str.starts_with('#') {
        if *cursor < lines.len() {
            let next = &lines[*cursor];
            // In YAML, block sequences under a mapping key may sit at the same indent as the key.
            if next.indent > entry_indent
                || (next.indent == entry_indent && is_seq_line(next.trimmed))
            {
                let child = parse_block(lines, cursor, next.indent)?;
                return Ok((key_node, child));
            }
        }
        return Ok((
            key_node,
            MarkedYaml {
                span: Span::new(line_no, val_col),
                value: YamlValue::Scalar(YamlScalar::Null),
            },
        ));
    }

    if let Some(style) = parse_block_scalar_header(val_str) {
        let text = read_block_scalar(lines, cursor, entry_indent, style);
        return Ok((
            key_node,
            MarkedYaml {
                span: Span::new(line_no, val_col),
                value: YamlValue::Scalar(YamlScalar::Str(text)),
            },
        ));
    }

    let val_node = parse_inline_value(val_str, line_no, val_col)?;
    Ok((key_node, val_node))
}

#[derive(Clone, Copy)]
struct BlockScalarStyle {
    folded: bool,
    chomp: Chomp,
}

#[derive(Clone, Copy)]
enum Chomp {
    Clip,
    Strip,
    Keep,
}

fn parse_block_scalar_header(s: &str) -> Option<BlockScalarStyle> {
    let without_comment = strip_inline_comment(s).trim();
    let (folded, rest) = if let Some(r) = without_comment.strip_prefix('|') {
        (false, r)
    } else {
        let r = without_comment.strip_prefix('>')?;
        (true, r)
    };
    let chomp = match rest {
        "" => Chomp::Clip,
        "-" => Chomp::Strip,
        "+" => Chomp::Keep,
        _ => return None,
    };
    Some(BlockScalarStyle { folded, chomp })
}

fn read_block_scalar(
    lines: &[Line<'_>],
    cursor: &mut usize,
    parent_indent: usize,
    style: BlockScalarStyle,
) -> String {
    if *cursor >= lines.len() || lines[*cursor].indent <= parent_indent {
        return String::new();
    }
    let block_indent = lines[*cursor].indent;
    let mut collected = Vec::new();
    let mut prev_line_no = lines[*cursor].number;

    while *cursor < lines.len() {
        let line = &lines[*cursor];
        if line.indent < block_indent {
            break;
        }
        // Preserve blank lines that were skipped during preprocessing.
        if line.number > prev_line_no + 1 {
            for _ in 0..(line.number - prev_line_no - 1) {
                collected.push(String::new());
            }
        }
        let content = if line.raw.len() >= block_indent {
            &line.raw[block_indent..]
        } else {
            ""
        };
        collected.push(content.to_owned());
        prev_line_no = line.number;
        *cursor += 1;
    }

    let mut out = if style.folded {
        collected.join(" ")
    } else {
        collected.join("\n")
    };
    match style.chomp {
        Chomp::Strip => {}
        Chomp::Clip | Chomp::Keep => {
            if !out.is_empty() {
                out.push('\n');
            }
        }
    }
    out
}

fn find_mapping_colon(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let mut brace_depth = 0usize;
    let mut bracket_depth = 0usize;

    for (i, &b) in bytes.iter().enumerate() {
        if in_double {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_double = false;
            }
            continue;
        }
        if in_single {
            if b == b'\'' {
                in_single = false;
            }
            continue;
        }
        match b {
            b'"' => in_double = true,
            b'\'' => in_single = true,
            b'{' => brace_depth += 1,
            b'}' => brace_depth = brace_depth.saturating_sub(1),
            b'[' => bracket_depth += 1,
            b']' => bracket_depth = bracket_depth.saturating_sub(1),
            b'#' if i > 0 && bytes[i - 1].is_ascii_whitespace() => return None,
            b':' if brace_depth == 0
                && bracket_depth == 0
                && (i + 1 == bytes.len() || bytes[i + 1] == b' ') =>
            {
                return Some(i);
            }
            _ => {}
        }
    }
    None
}

fn unquote_or_plain_key(raw: &str, line: u32, col: u32) -> Result<String, YamlParseError> {
    if raw.starts_with('"') {
        let (s, rest) = parse_double_quoted(raw, line, col)?;
        if !rest.trim().is_empty() {
            return Err(YamlParseError {
                span: Span::new(line, col),
                message: "texto inesperado después de la clave entre comillas".to_owned(),
            });
        }
        Ok(s)
    } else if raw.starts_with('\'') {
        let (s, rest) = parse_single_quoted(raw, line, col)?;
        if !rest.trim().is_empty() {
            return Err(YamlParseError {
                span: Span::new(line, col),
                message: "texto inesperado después de la clave entre comillas".to_owned(),
            });
        }
        Ok(s)
    } else {
        Ok(raw.to_owned())
    }
}

fn parse_inline_value(raw: &str, line: u32, col: u32) -> Result<MarkedYaml, YamlParseError> {
    let trimmed = raw.trim_start();
    if trimmed.starts_with('[') || trimmed.starts_with('{') {
        let mut parser = FlowParser::new(trimmed, line, col);
        let node = parser.parse_value()?;
        parser.expect_end()?;
        return Ok(node);
    }
    if trimmed.starts_with('"') {
        let (s, rest) = parse_double_quoted(trimmed, line, col)?;
        let rest_clean = strip_inline_comment(rest).trim();
        if !rest_clean.is_empty() {
            return Err(YamlParseError {
                span: Span::new(line, col),
                message: format!(
                    "caracteres inesperados tras string entre comillas: '{rest_clean}'"
                ),
            });
        }
        return Ok(MarkedYaml {
            span: Span::new(line, col),
            value: YamlValue::Scalar(YamlScalar::Str(s)),
        });
    }
    if trimmed.starts_with('\'') {
        let (s, rest) = parse_single_quoted(trimmed, line, col)?;
        let rest_clean = strip_inline_comment(rest).trim();
        if !rest_clean.is_empty() {
            return Err(YamlParseError {
                span: Span::new(line, col),
                message: format!(
                    "caracteres inesperados tras string entre comillas: '{rest_clean}'"
                ),
            });
        }
        return Ok(MarkedYaml {
            span: Span::new(line, col),
            value: YamlValue::Scalar(YamlScalar::Str(s)),
        });
    }

    let plain = strip_inline_comment(trimmed).trim();
    Ok(MarkedYaml {
        span: Span::new(line, col),
        value: YamlValue::Scalar(classify_plain_scalar(plain)),
    })
}

fn classify_plain_scalar(plain: &str) -> YamlScalar {
    match plain {
        "" | "null" | "Null" | "NULL" | "~" => YamlScalar::Null,
        "true" | "True" | "TRUE" => YamlScalar::Bool(true),
        "false" | "False" | "FALSE" => YamlScalar::Bool(false),
        other => {
            if let Ok(n) = other.parse::<i64>() {
                YamlScalar::Int(n)
            } else {
                YamlScalar::Str(other.to_owned())
            }
        }
    }
}

fn strip_inline_comment(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for (i, &b) in bytes.iter().enumerate() {
        if in_double {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_double = false;
            }
            continue;
        }
        if in_single {
            if b == b'\'' {
                in_single = false;
            }
            continue;
        }
        match b {
            b'"' => in_double = true,
            b'\'' => in_single = true,
            b'#' if i == 0 || bytes[i - 1].is_ascii_whitespace() => return &s[..i],
            _ => {}
        }
    }
    s
}

fn parse_double_quoted(s: &str, line: u32, col: u32) -> Result<(String, &str), YamlParseError> {
    let mut chars = s.char_indices();
    let _ = chars.next(); // skip opening '"'
    let mut out = String::new();
    while let Some((idx, ch)) = chars.next() {
        match ch {
            '"' => return Ok((out, &s[idx + 1..])),
            '\\' => match chars.next() {
                Some((_, 'n')) => out.push('\n'),
                Some((_, 'r')) => out.push('\r'),
                Some((_, 't')) => out.push('\t'),
                Some((_, '"')) => out.push('"'),
                Some((_, '\\')) => out.push('\\'),
                Some((_, '/')) => out.push('/'),
                Some((_, other)) => {
                    out.push('\\');
                    out.push(other);
                }
                None => {
                    return Err(YamlParseError {
                        span: Span::new(line, col),
                        message: "escape incompleto dentro de comillas dobles".to_owned(),
                    });
                }
            },
            other => out.push(other),
        }
    }
    Err(YamlParseError {
        span: Span::new(line, col),
        message: "comillas dobles sin cerrar".to_owned(),
    })
}

fn parse_single_quoted(s: &str, line: u32, col: u32) -> Result<(String, &str), YamlParseError> {
    let mut chars = s.char_indices().peekable();
    let _ = chars.next(); // skip opening '\''
    let mut out = String::new();
    while let Some((idx, ch)) = chars.next() {
        if ch == '\'' {
            if let Some(&(_, '\'')) = chars.peek() {
                let _ = chars.next();
                out.push('\'');
            } else {
                return Ok((out, &s[idx + 1..]));
            }
        } else {
            out.push(ch);
        }
    }
    Err(YamlParseError {
        span: Span::new(line, col),
        message: "comillas simples sin cerrar".to_owned(),
    })
}

struct FlowParser<'a> {
    src: &'a str,
    pos: usize,
    line: u32,
    base_col: u32,
}

impl<'a> FlowParser<'a> {
    fn new(src: &'a str, line: u32, base_col: u32) -> Self {
        Self {
            src,
            pos: 0,
            line,
            base_col,
        }
    }

    fn current_span(&self) -> Span {
        Span::new(
            self.line,
            self.base_col + u32::try_from(self.pos).unwrap_or(0),
        )
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.rest().bytes().next() {
            if b == b' ' || b == b'\t' {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn expect_end(&mut self) -> Result<(), YamlParseError> {
        self.skip_ws();
        let rem = strip_inline_comment(self.rest()).trim();
        if !rem.is_empty() {
            return Err(YamlParseError {
                span: self.current_span(),
                message: format!("texto inesperado al final de colección: '{rem}'"),
            });
        }
        Ok(())
    }

    fn parse_value(&mut self) -> Result<MarkedYaml, YamlParseError> {
        self.skip_ws();
        let span = self.current_span();
        match self.rest().as_bytes().first().copied() {
            Some(b'[') => self.parse_flow_seq(),
            Some(b'{') => self.parse_flow_map(),
            Some(b'"') => {
                let (s, rem) = parse_double_quoted(self.rest(), span.line, span.column)?;
                self.pos = self.src.len() - rem.len();
                Ok(MarkedYaml {
                    span,
                    value: YamlValue::Scalar(YamlScalar::Str(s)),
                })
            }
            Some(b'\'') => {
                let (s, rem) = parse_single_quoted(self.rest(), span.line, span.column)?;
                self.pos = self.src.len() - rem.len();
                Ok(MarkedYaml {
                    span,
                    value: YamlValue::Scalar(YamlScalar::Str(s)),
                })
            }
            Some(_) => {
                let start = self.pos;
                while let Some(b) = self.rest().bytes().next() {
                    if matches!(b, b',' | b']' | b'}' | b':') {
                        break;
                    }
                    self.pos += 1;
                }
                let raw = self.src[start..self.pos].trim();
                Ok(MarkedYaml {
                    span,
                    value: YamlValue::Scalar(classify_plain_scalar(raw)),
                })
            }
            None => Err(YamlParseError {
                span,
                message: "fin inesperado dentro de colección YAML".to_owned(),
            }),
        }
    }

    fn parse_flow_seq(&mut self) -> Result<MarkedYaml, YamlParseError> {
        let span = self.current_span();
        self.pos += 1; // skip '['
        let mut items = Vec::new();
        loop {
            self.skip_ws();
            if self.rest().starts_with(']') {
                self.pos += 1;
                break;
            }
            if self.rest().is_empty() {
                return Err(YamlParseError {
                    span,
                    message: "lista '[...]' sin cerrar".to_owned(),
                });
            }
            items.push(self.parse_value()?);
            self.skip_ws();
            if self.rest().starts_with(',') {
                self.pos += 1;
            } else if self.rest().starts_with(']') {
                self.pos += 1;
                break;
            } else {
                return Err(YamlParseError {
                    span: self.current_span(),
                    message: "se esperaba ',' o ']' en lista YAML".to_owned(),
                });
            }
        }
        Ok(MarkedYaml {
            span,
            value: YamlValue::Sequence(items),
        })
    }

    fn parse_flow_map(&mut self) -> Result<MarkedYaml, YamlParseError> {
        let span = self.current_span();
        self.pos += 1; // skip '{'
        let mut entries = Vec::new();
        loop {
            self.skip_ws();
            if self.rest().starts_with('}') {
                self.pos += 1;
                break;
            }
            if self.rest().is_empty() {
                return Err(YamlParseError {
                    span,
                    message: "objeto '{...}' sin cerrar".to_owned(),
                });
            }
            let key = self.parse_value()?;
            self.skip_ws();
            if !self.rest().starts_with(':') {
                return Err(YamlParseError {
                    span: self.current_span(),
                    message: "se esperaba ':' después de la clave en objeto YAML".to_owned(),
                });
            }
            self.pos += 1;
            let val = self.parse_value()?;
            check_duplicate_key(&entries, &key)?;
            entries.push((key, val));
            self.skip_ws();
            if self.rest().starts_with(',') {
                self.pos += 1;
            } else if self.rest().starts_with('}') {
                self.pos += 1;
                break;
            } else {
                return Err(YamlParseError {
                    span: self.current_span(),
                    message: "se esperaba ',' o '}' en objeto YAML".to_owned(),
                });
            }
        }
        Ok(MarkedYaml {
            span,
            value: YamlValue::Mapping(entries),
        })
    }
}
