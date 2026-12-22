//! Pragmatic SQL pretty-printer.
//!
//! It uppercases known keywords outside strings/comments/quoted identifiers, breaks lines before
//! major clauses, gives ON its own continuation line, indents parenthesized subqueries by four
//! spaces per nesting level, collapses whitespace runs outside literals, and terminates each
//! statement with `;\n\n` between statements.
//!
//! Limits: no expression rewrapping, no column alignment, no keyword-per-line formatting, and
//! only minimal awareness of PostgreSQL literals (single-quoted, E'...', dollar-quoted, double
//! quoted identifiers, line and block comments).

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Word(String),
    Number(String),
    Str(String),
    QuotedIdent(String),
    Dollar(String),
    LineComment(String),
    BlockComment(String),
    Punct(char),
    Op(String),
}

impl Token {
    fn is_comment(&self) -> bool {
        matches!(self, Token::LineComment(_) | Token::BlockComment(_))
    }
}

const KEYWORDS: &[&str] = &[
    "ALL", "ALTER", "AND", "AS", "ASC", "BEGIN", "BETWEEN", "BY", "CASCADE", "CASE", "CAST",
    "CONFLICT", "CREATE", "CROSS", "DEFAULT", "DELETE", "DESC", "DISTINCT", "DO", "DROP", "ELSE",
    "END", "EXCEPT", "EXISTS", "FALSE", "FROM", "FULL", "FUNCTION", "GROUP", "HAVING", "IF",
    "ILIKE", "IN", "INDEX", "INNER", "INSERT", "INTERSECT", "INTO", "IS", "JOIN", "KEY",
    "LANGUAGE", "LEFT", "LIKE", "LIMIT", "NATURAL", "NOT", "NOTHING", "NULL", "OFFSET", "ON",
    "OR", "ORDER", "OUTER", "OVER", "PARTITION", "PRIMARY", "RETURNING", "RETURNS", "RIGHT",
    "SELECT", "SET", "TABLE", "THEN", "TRUE", "UNION", "UPDATE", "USING", "VALUES", "VIEW",
    "WHEN", "WHERE", "WINDOW", "WITH",
];

const MULTI_OPS: &[&str] = &[
    "->>", "#>>", "::", "<>", "!=", "<=", ">=", "||", "->", "#>", "@>", "<@", "?|", "?&", ":=",
    "..",
];

fn is_op_byte(byte: u8) -> bool {
    b"=<>+-*/%|&~^@#?:$".contains(&byte)
}

fn char_len_at(input: &str, idx: usize) -> usize {
    input[idx..].chars().next().map_or(1, char::len_utf8)
}

fn scan_single_quote(input: &str, start: usize, backslash_escapes: bool) -> usize {
    let bytes = input.as_bytes();
    let n = bytes.len();
    let mut i = start + 1;
    while i < n {
        let byte = bytes[i];
        if backslash_escapes && byte == b'\\' {
            i += 1;
            if i < n {
                i += char_len_at(input, i);
            }
            continue;
        }
        if byte == b'\'' {
            if i + 1 < n && bytes[i + 1] == b'\'' {
                i += 2;
                continue;
            }
            return i + 1;
        }
        i += char_len_at(input, i);
    }
    n
}

fn dollar_tag_end(input: &str, start: usize) -> Option<usize> {
    let bytes = input.as_bytes();
    let n = bytes.len();
    if start >= n || bytes[start] != b'$' || start + 1 >= n {
        return None;
    }
    let next = bytes[start + 1];
    if next == b'$' {
        return Some(start + 2);
    }
    if next.is_ascii_alphabetic() || next == b'_' {
        let mut i = start + 2;
        while i < n && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
            i += 1;
        }
        if i < n && bytes[i] == b'$' {
            return Some(i + 1);
        }
    }
    None
}

fn tokenize(input: &str) -> Vec<Token> {
    let bytes = input.as_bytes();
    let n = bytes.len();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < n {
        let byte = bytes[i];
        if byte.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if byte == b'-' && i + 1 < n && bytes[i + 1] == b'-' {
            let start = i;
            while i < n && bytes[i] != b'\n' {
                i += 1;
            }
            let text = input[start..i].trim_end_matches('\r').to_string();
            tokens.push(Token::LineComment(text));
            continue;
        }
        if byte == b'/' && i + 1 < n && bytes[i + 1] == b'*' {
            let start = i;
            i += 2;
            let mut depth = 1usize;
            while i < n && depth > 0 {
                if bytes[i] == b'/' && i + 1 < n && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && i + 1 < n && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += char_len_at(input, i);
                }
            }
            tokens.push(Token::BlockComment(input[start..i].to_string()));
            continue;
        }
        if (byte == b'E' || byte == b'e') && i + 1 < n && bytes[i + 1] == b'\'' {
            let start = i;
            i = scan_single_quote(input, i + 1, true);
            tokens.push(Token::Str(input[start..i].to_string()));
            continue;
        }
        if byte == b'\'' {
            let start = i;
            i = scan_single_quote(input, i, false);
            tokens.push(Token::Str(input[start..i].to_string()));
            continue;
        }
        if byte == b'"' {
            let start = i;
            i += 1;
            while i < n {
                if bytes[i] == b'"' {
                    if i + 1 < n && bytes[i + 1] == b'"' {
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    i += char_len_at(input, i);
                }
            }
            tokens.push(Token::QuotedIdent(input[start..i].to_string()));
            continue;
        }
        if byte == b'$' {
            if let Some(tag_end) = dollar_tag_end(input, i) {
                let tag = &input[i..tag_end];
                let end = match input[tag_end..].find(tag) {
                    Some(relative) => tag_end + relative + tag.len(),
                    None => n,
                };
                tokens.push(Token::Dollar(input[i..end].to_string()));
                i = end;
                continue;
            }
            if i + 1 < n && bytes[i + 1].is_ascii_digit() {
                let start = i;
                i += 1;
                while i < n && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                tokens.push(Token::Word(input[start..i].to_string()));
                continue;
            }
        }
        if byte.is_ascii_alphabetic() || byte == b'_' {
            let start = i;
            i += 1;
            while i < n
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'$')
            {
                i += 1;
            }
            tokens.push(Token::Word(input[start..i].to_string()));
            continue;
        }
        if byte.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < n && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i + 1 < n && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
                i += 1;
                while i < n && bytes[i].is_ascii_digit() {
                    i += 1;
                }
            }
            tokens.push(Token::Number(input[start..i].to_string()));
            continue;
        }
        match byte {
            b'(' | b')' | b',' | b'.' | b';' => {
                tokens.push(Token::Punct(byte as char));
                i += 1;
                continue;
            }
            _ => {}
        }
        if let Some(op) = MULTI_OPS.iter().find(|op| input[i..].starts_with(**op)) {
            tokens.push(Token::Op((*op).to_string()));
            i += op.len();
            continue;
        }
        if is_op_byte(byte) && byte != b'$' {
            tokens.push(Token::Op((byte as char).to_string()));
            i += 1;
            continue;
        }
        let len = char_len_at(input, i);
        tokens.push(Token::Op(input[i..i + len].to_string()));
        i += len;
    }
    tokens
}

fn next_code_word(tokens: &[Token], mut idx: usize) -> Option<String> {
    while idx < tokens.len() {
        match &tokens[idx] {
            Token::Word(word) => return Some(word.to_ascii_uppercase()),
            Token::LineComment(_) | Token::BlockComment(_) => idx += 1,
            _ => return None,
        }
    }
    None
}

fn is_clause_break(upper: &str, tokens: &[Token], idx: usize) -> bool {
    match upper {
        "FROM" | "WHERE" | "HAVING" | "LIMIT" | "OFFSET" | "RETURNING" | "UNION"
        | "INTERSECT" | "EXCEPT" => true,
        "GROUP" | "ORDER" => next_code_word(tokens, idx + 1).is_some_and(|word| word == "BY"),
        _ => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Piece {
    Word,
    Keyword,
    Value,
    OpenParen,
    CloseParen,
    Comma,
    Dot,
    Op,
    CastOp,
    Comment,
}

fn needs_space(prev: Piece, cur: Piece) -> bool {
    match cur {
        Piece::CloseParen | Piece::Comma | Piece::Dot | Piece::CastOp => return false,
        _ => {}
    }
    match prev {
        Piece::OpenParen | Piece::Dot | Piece::CastOp => return false,
        _ => {}
    }
    if prev == Piece::Comma {
        return true;
    }
    if cur == Piece::OpenParen {
        return matches!(prev, Piece::Keyword | Piece::Op | Piece::Comment);
    }
    if cur == Piece::Op || prev == Piece::Op {
        return true;
    }
    if cur == Piece::Comment || prev == Piece::Comment {
        return true;
    }
    true
}

struct LineBuf {
    lines: Vec<String>,
    current: String,
    indent: usize,
}

impl LineBuf {
    fn new() -> Self {
        Self {
            lines: Vec::new(),
            current: String::new(),
            indent: 0,
        }
    }

    fn is_empty(&self) -> bool {
        self.current.is_empty()
    }

    fn set_indent(&mut self, indent: usize) {
        if self.current.is_empty() {
            self.indent = indent;
        }
    }

    fn break_line(&mut self, indent: usize) {
        self.finish_line();
        self.indent = indent;
    }

    fn push(&mut self, text: &str, space: bool) {
        if !self.current.is_empty() && space {
            self.current.push(' ');
        }
        self.current.push_str(text);
    }

    fn finish_line(&mut self) {
        let trimmed = self.current.trim_end();
        if !trimmed.is_empty() {
            let mut line = String::with_capacity(self.indent + trimmed.len());
            for _ in 0..self.indent {
                line.push(' ');
            }
            line.push_str(trimmed);
            self.lines.push(line);
        }
        self.current.clear();
    }
}

fn format_tokens(tokens: &[Token]) -> String {
    let mut buf = LineBuf::new();
    let mut prev: Option<Piece> = None;
    let mut depth = 0usize;
    let mut subqueries: Vec<bool> = Vec::new();

    for (idx, token) in tokens.iter().enumerate() {
        match token {
            Token::LineComment(text) => {
                let space = prev.is_some_and(|p| needs_space(p, Piece::Comment));
                buf.push(text, space);
                buf.break_line(depth * 4);
                prev = None;
                continue;
            }
            Token::BlockComment(text) => {
                let piece = Piece::Comment;
                let space = prev.is_some_and(|p| needs_space(p, piece));
                buf.push(text, space);
                prev = Some(piece);
                continue;
            }
            Token::Punct('(') => {
                let is_subquery = next_code_word(tokens, idx + 1)
                    .is_some_and(|word| word == "SELECT" || word == "WITH");
                let space = prev.is_some_and(|p| needs_space(p, Piece::OpenParen));
                buf.push("(", space);
                subqueries.push(is_subquery);
                depth += 1;
                if is_subquery {
                    buf.break_line(depth * 4);
                    prev = None;
                } else {
                    prev = Some(Piece::OpenParen);
                }
                continue;
            }
            Token::Punct(')') => {
                let was_subquery = subqueries.pop().unwrap_or(false);
                depth = depth.saturating_sub(1);
                if was_subquery {
                    buf.break_line(depth * 4);
                    buf.push(")", false);
                } else {
                    buf.push(")", false);
                }
                prev = Some(Piece::CloseParen);
                continue;
            }
            Token::Punct(',') => {
                buf.push(",", false);
                prev = Some(Piece::Comma);
                continue;
            }
            Token::Punct('.') => {
                buf.push(".", false);
                prev = Some(Piece::Dot);
                continue;
            }
            Token::Punct(_) => continue,
            Token::Op(op) if op == "::" => {
                buf.push(op, false);
                prev = Some(Piece::CastOp);
                continue;
            }
            Token::Op(op) => {
                let piece = Piece::Op;
                let space = prev.is_some_and(|p| needs_space(p, piece));
                buf.push(op, space);
                prev = Some(piece);
                continue;
            }
            Token::Word(word) => {
                let upper = word.to_ascii_uppercase();
                let is_keyword = KEYWORDS.contains(&upper.as_str());
                let text = if is_keyword { upper.clone() } else { word.clone() };
                if is_keyword {
                    if upper == "ON" {
                        if buf.is_empty() {
                            buf.set_indent(depth * 4 + 4);
                        } else {
                            buf.break_line(depth * 4 + 4);
                        }
                    } else if is_clause_break(&upper, tokens, idx) {
                        if buf.is_empty() {
                            buf.set_indent(depth * 4);
                        } else {
                            buf.break_line(depth * 4);
                        }
                    }
                }
                let piece = if is_keyword { Piece::Keyword } else { Piece::Word };
                let space = prev.is_some_and(|p| needs_space(p, piece));
                buf.push(&text, space);
                prev = Some(piece);
                continue;
            }
            Token::Number(text) | Token::Str(text) | Token::QuotedIdent(text)
            | Token::Dollar(text) => {
                let space = prev.is_some_and(|p| needs_space(p, Piece::Value));
                buf.push(text, space);
                prev = Some(Piece::Value);
                continue;
            }
        }
    }
    buf.finish_line();
    buf.lines.join("\n")
}

fn flush_chunk(tokens: &[Token], out: &mut Vec<String>) {
    if tokens.is_empty() {
        return;
    }
    let has_code = tokens.iter().any(|token| !token.is_comment());
    let formatted = format_tokens(tokens);
    if formatted.is_empty() {
        return;
    }
    if !has_code {
        out.push(formatted);
        return;
    }
    if matches!(tokens.last(), Some(Token::LineComment(_))) {
        out.push(format!("{formatted}\n;"));
    } else {
        out.push(format!("{formatted};"));
    }
}

pub fn format_sql(sql: &str) -> String {
    let tokens = tokenize(sql);
    let mut chunks = Vec::new();
    let mut current = Vec::new();
    for token in tokens {
        if token == Token::Punct(';') {
            flush_chunk(&current, &mut chunks);
            current.clear();
        } else {
            current.push(token);
        }
    }
    flush_chunk(&current, &mut chunks);
    chunks.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messy_multi_statement_blob_formats_exactly() {
        let sql = "select  id,   name from   users where name = 'a;b' -- don't; break\n   and active = true;   insert into logs(msg) values ('x;y');";
        let expected = "SELECT id, name\nFROM users\nWHERE name = 'a;b' -- don't; break\nAND active = TRUE;\n\nINSERT INTO logs(msg) VALUES ('x;y');";
        assert_eq!(format_sql(sql), expected);
    }

    #[test]
    fn keywords_inside_strings_and_identifiers_stay_untouched() {
        let sql = "select 'select from where' as label, \"select\" from t where note = E'it\\'s from; select'";
        let expected = "SELECT 'select from where' AS label, \"select\"\nFROM t\nWHERE note = E'it\\'s from; select';";
        assert_eq!(format_sql(sql), expected);
    }

    #[test]
    fn dollar_quoted_bodies_stay_untouched() {
        let sql = "create function f() returns void language plpgsql as $$ begin\n  select   'x'; -- comment;\nend $$;\nselect 1;";
        let expected = "CREATE FUNCTION f() RETURNS void LANGUAGE plpgsql AS $$ begin\n  select   'x'; -- comment;\nend $$;\n\nSELECT 1;";
        assert_eq!(format_sql(sql), expected);
    }

    #[test]
    fn parenthesized_subquery_indents_four_spaces() {
        let sql = "select id from (select id, name from users where active = true) as u where u.id > 0";
        let expected = "SELECT id\nFROM (\n    SELECT id, name\n    FROM users\n    WHERE active = TRUE\n) AS u\nWHERE u.id > 0;";
        assert_eq!(format_sql(sql), expected);
    }

    #[test]
    fn formatter_is_idempotent() {
        let samples = [
            "select  id,   name from   users where name = 'a;b' -- don't; break\n   and active = true;   insert into logs(msg) values ('x;y');",
            "select id from (select id, name from users where active = true) as u where u.id > 0;",
            "create function f() returns void language plpgsql as $$ begin\n  select   'x'; -- comment;\nend $$; select 1;",
            "select a from t left join u on t.id = u.id where a >= 1 order by a limit 10 offset 2;",
            "select 'select from where' as label from t; /* block from where */ select 2;",
        ];
        for sample in samples {
            let once = format_sql(sample);
            let twice = format_sql(&once);
            assert_eq!(twice, once, "not idempotent for {sample:?}");
        }
    }
}
