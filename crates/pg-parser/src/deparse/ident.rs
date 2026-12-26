use super::{unsupported, Render};
use crate::error::Result;
use crate::keywords::lookup_keyword;
use crate::protobuf::{a_const::Val, AConst, ScanToken, Token};
use crate::values::ident::NAMEDATALEN;

pub(super) fn quote_identifier(name: &str) -> Result<String> {
    // PostgreSQL truncates names to NAMEDATALEN - 1 bytes, including quoted
    // names. Longer values cannot come from the raw parser.
    if name.is_empty() || name.len() >= NAMEDATALEN || name.contains('\0') {
        return Err(unsupported("invalid identifier"));
    }
    let mut bytes = name.bytes();
    let bare = matches!(bytes.next(), Some(b'a'..=b'z' | b'_'))
        && bytes.all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'$'))
        && lookup_keyword(name).is_none();
    if bare {
        return Ok(name.into());
    }
    let mut quoted = String::with_capacity(name.len() + 2);
    quoted.push('"');
    for c in name.chars() {
        if c == '"' {
            quoted.push('"');
        }
        quoted.push(c);
    }
    quoted.push('"');
    Ok(quoted)
}

pub(super) fn quote_literal(value: &str) -> Result<String> {
    if value.contains('\0') {
        return Err(unsupported("NUL in string literal"));
    }
    let mut quoted = String::with_capacity(value.len() + 3);
    if value.bytes().any(|b| b == b'\\' || b.is_ascii_control()) {
        quoted.push('E');
    }
    quoted.push('\'');
    for c in value.chars() {
        match c {
            '\'' => quoted.push_str("''"),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            '\t' => quoted.push_str("\\t"),
            c if c.is_ascii_control() => {
                quoted.push_str(&format!("\\{:03o}", c as u32));
            }
            c => quoted.push(c),
        }
    }
    quoted.push('\'');
    Ok(quoted)
}

/// Remove optional gaps when a later token must retain a byte position.
/// Accept the compaction only if the whole fragment has exactly the same
/// tokens and spellings. Pair checks alone miss longer lexical prefixes.
pub(super) fn compact_fragment(sql: &str) -> Option<String> {
    let original = crate::scan(sql).ok()?.tokens;
    let mut compact = String::with_capacity(sql.len());
    let mut previous = None;
    for token in &original {
        let text = token_text(sql, token)?;
        if let Some((left, end)) = previous {
            if end != token.start && !adjacent_tokens(left, text) {
                compact.push(' ');
            }
        }
        compact.push_str(text);
        previous = Some((text, token.end));
    }
    if sql.ends_with(' ') {
        compact.push(' ');
    }
    let tokens = crate::scan(&compact).ok()?.tokens;
    let unchanged = tokens.len() == original.len()
        && tokens.iter().zip(original).all(|(actual, expected)| {
            actual.token == expected.token
                && actual.keyword_kind == expected.keyword_kind
                && token_text(&compact, actual) == token_text(sql, &expected)
        });
    unchanged.then_some(compact)
}

fn token_text<'a>(source: &'a str, token: &ScanToken) -> Option<&'a str> {
    let start = usize::try_from(token.start).ok()?;
    let end = usize::try_from(token.end).ok()?;
    source.get(start..end)
}

fn adjacent_tokens(left: &str, right: &str) -> bool {
    let pair = format!("{left}{right}");
    let Ok(tokens) = crate::scan(&pair) else {
        return false;
    };
    matches!(
        tokens.tokens.as_slice(),
        [first, second] if token_text(&pair, first) == Some(left)
            && token_text(&pair, second) == Some(right)
    )
}

pub(super) fn float_spelling(value: &str) -> Result<&str> {
    let digits = value.strip_prefix('-').unwrap_or(value);
    let tokens = crate::scan(digits).map_err(|_| unsupported("invalid numeric constant"))?;
    let [token] = tokens.tokens.as_slice() else {
        return Err(unsupported("invalid numeric constant"));
    };
    if token.token != Token::Fconst as i32
        || token.start != 0
        || usize::try_from(token.end).ok() != Some(digits.len())
    {
        return Err(unsupported("invalid numeric constant"));
    }
    Ok(value)
}

pub(super) fn operator(
    r: &mut Render<'_>,
    names: &[crate::protobuf::Node],
    explicit: bool,
) -> Result<()> {
    let (symbol, qualifiers) = names
        .split_last()
        .ok_or_else(|| unsupported("empty operator name"))?;
    let crate::NodeRef::String(symbol) = super::node_ref(symbol)? else {
        return Err(unsupported("invalid operator name"));
    };
    let symbol = &symbol.sval;
    let operator_chars = b"+-*/<>=~!@#%^&|`?";
    let non_sql_chars = b"~!@#%^&|`?";
    if symbol.is_empty()
        || symbol.len() >= NAMEDATALEN
        || !symbol.bytes().all(|byte| operator_chars.contains(&byte))
        || symbol.contains("--")
        || symbol.contains("/*")
        || matches!(symbol.as_str(), "!=" | "=>")
        || (symbol.len() > 1
            && symbol.ends_with(['+', '-'])
            && !symbol.bytes().any(|byte| non_sql_chars.contains(&byte)))
    {
        return Err(unsupported("invalid operator name"));
    }
    let qualified = !qualifiers.is_empty();
    if explicit || qualified {
        r.text("OPERATOR(");
    }
    if qualified {
        r.names(qualifiers)?;
        r.text(".");
    }
    r.owned(symbol.clone());
    if explicit || qualified {
        r.text(")");
    }
    Ok(())
}

fn bit_string(value: &str) -> Result<String> {
    let (prefix, digits) = if let Some(digits) = value.strip_prefix('b') {
        ('B', digits)
    } else if let Some(digits) = value.strip_prefix('x') {
        ('X', digits)
    } else {
        return Err(unsupported("invalid bit-string prefix"));
    };
    // Raw parse accepts bytes that the bit type may later reject, but the
    // lexer has no escaping for quotes inside this token.
    if digits.contains(['\'', '\0']) {
        return Err(unsupported("invalid bit-string content"));
    }
    Ok(format!("{prefix}'{digits}'"))
}

pub(super) fn constant(r: &mut Render<'_>, value: &AConst) -> Result<()> {
    match (value.isnull, &value.val) {
        (true, None) => r.text("NULL"),
        (false, Some(Val::Ival(value))) if value.ival != i32::MIN => {
            r.owned(value.ival.to_string())
        }
        (false, Some(Val::Fval(value))) => r.owned(float_spelling(&value.fval)?.into()),
        (false, Some(Val::Sval(value))) => r.literal(&value.sval)?,
        (false, Some(Val::Bsval(value))) => r.owned(bit_string(&value.bsval)?),
        (false, Some(Val::Boolval(value))) => r.text(if value.boolval { "TRUE" } else { "FALSE" }),
        _ => return Err(unsupported("invalid constant")),
    }
    Ok(())
}
