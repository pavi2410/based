//! Which column each value of an `INSERT … VALUES` goes to (no UI, no database).

use std::ops::Range;

use based_core::EngineKind;
use sqlparser::ast::{Insert, SetExpr, Statement, TableObject};
use sqlparser::keywords::Keyword;
use sqlparser::parser::Parser;
use sqlparser::tokenizer::Token;

use crate::sql::{dialect, split_statements, token_ranges};

/// More labels than this help nobody and slow the editor down (bulk inserts).
const MAX_HINTS: usize = 2_000;

/// The column a value is inserted into, at the value's first byte in the script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertHint {
    pub offset: usize,
    pub column: String,
}

/// One hint per value of each `INSERT … VALUES` statement in `script`.
///
/// Columns come from the statement's own list, else from `table_columns`, which
/// gets the table name as written. A statement that does not parse has no hints.
pub fn insert_hints(
    script: &str,
    engine: EngineKind,
    table_columns: impl Fn(&str) -> Option<Vec<String>>,
) -> Vec<InsertHint> {
    let mut out = Vec::new();
    for stmt in split_statements(script, engine) {
        let text = &script[stmt.clone()];
        let Some(insert) = parse_insert(text, engine) else {
            continue;
        };
        let Some(columns) = insert_columns(&insert, &table_columns) else {
            continue;
        };
        for row in value_starts(text, engine) {
            for (start, column) in row.into_iter().zip(&columns) {
                if out.len() == MAX_HINTS {
                    return out;
                }
                out.push(InsertHint {
                    offset: stmt.start + start,
                    column: column.clone(),
                });
            }
        }
    }
    out
}

/// `text` as an `INSERT` whose rows are written out in a `VALUES` list.
fn parse_insert(text: &str, engine: EngineKind) -> Option<Insert> {
    // Most statements are not inserts; skip parsing those.
    if !text.to_ascii_lowercase().contains("values") {
        return None;
    }
    let statements = Parser::parse_sql(dialect(engine).as_ref(), text).ok()?;
    let Ok([Statement::Insert(insert)]) = <[Statement; 1]>::try_from(statements) else {
        return None;
    };
    let source = insert.source.as_ref()?;
    matches!(&*source.body, SetExpr::Values(v) if !v.value_keyword).then_some(insert)
}

fn insert_columns(
    insert: &Insert,
    table_columns: impl Fn(&str) -> Option<Vec<String>>,
) -> Option<Vec<String>> {
    if insert.columns.is_empty() {
        let TableObject::TableName(name) = &insert.table else {
            return None;
        };
        return table_columns(&name.to_string());
    }
    insert
        .columns
        .iter()
        .map(|c| Some(c.0.last()?.as_ident()?.value.clone()))
        .collect()
}

/// Where each value starts, row by row, in a statement known to parse.
///
/// Read off the tokens: the parser's spans leave out signs, casts and parentheses.
fn value_starts(text: &str, engine: EngineKind) -> Vec<Vec<usize>> {
    let mut rows = Vec::new();
    let mut depth = 0usize;
    let mut in_values = false;
    let mut value_next = false;
    for (token, Range { start, .. }) in token_ranges(text, engine) {
        if matches!(token, Token::Whitespace(_)) {
            continue;
        }
        if !in_values {
            match &token {
                Token::LParen => depth += 1,
                Token::RParen => depth = depth.saturating_sub(1),
                Token::Word(w) if depth == 0 && w.keyword == Keyword::VALUES => in_values = true,
                _ => {}
            }
            continue;
        }
        if depth == 0 {
            match token {
                Token::LParen => {
                    rows.push(Vec::new());
                    depth = 1;
                    value_next = true;
                }
                Token::Comma => {}
                // `ON CONFLICT`, `RETURNING`, …
                _ => break,
            }
            continue;
        }
        if value_next && token != Token::RParen {
            if let Some(row) = rows.last_mut() {
                row.push(start);
            }
            value_next = false;
        }
        match token {
            Token::LParen | Token::LBracket | Token::LBrace => depth += 1,
            Token::RParen | Token::RBracket | Token::RBrace => depth -= 1,
            Token::Comma if depth == 1 => value_next = true,
            _ => {}
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `script` with each hint written in place.
    fn hinted(script: &str, engine: EngineKind) -> String {
        let users = |name: &str| {
            (name == "users").then(|| ["id", "email", "active"].map(String::from).to_vec())
        };
        let mut out = script.to_string();
        for hint in insert_hints(script, engine, users).iter().rev() {
            out.insert_str(hint.offset, &format!("{}: ", hint.column));
        }
        out
    }

    fn pg(script: &str) -> String {
        hinted(script, EngineKind::Postgres)
    }

    #[test]
    fn labels_each_row_with_the_listed_columns() {
        assert_eq!(
            pg("INSERT INTO t (email, \"Is Active\") VALUES ('a@b.c', true),\n  ('é', false)"),
            "INSERT INTO t (email, \"Is Active\") VALUES (email: 'a@b.c', Is Active: true),\n  (email: 'é', Is Active: false)"
        );
    }

    #[test]
    fn uses_the_table_columns_without_a_list() {
        assert_eq!(
            pg("INSERT INTO users VALUES (1, 'a')"),
            "INSERT INTO users VALUES (id: 1, email: 'a')"
        );
        let unknown = "INSERT INTO other VALUES (1, 'a')";
        assert_eq!(pg(unknown), unknown);
    }

    #[test]
    fn a_label_sits_before_the_whole_expression() {
        assert_eq!(
            pg("INSERT INTO t (a, b, c, d) VALUES (-1, (2 + 3), ARRAY[1, 2], coalesce(x, 'y, z'))"),
            "INSERT INTO t (a, b, c, d) VALUES (a: -1, b: (2 + 3), c: ARRAY[1, 2], d: coalesce(x, 'y, z'))"
        );
        assert_eq!(
            pg("INSERT INTO t (a, b) VALUES (/* n */ CAST(1 AS int), '1'::int)"),
            "INSERT INTO t (a, b) VALUES (/* n */ a: CAST(1 AS int), b: '1'::int)"
        );
    }

    #[test]
    fn stops_at_the_clauses_after_the_rows() {
        assert_eq!(
            pg("INSERT INTO t (a) VALUES (1) ON CONFLICT (a) DO UPDATE SET a = (2) RETURNING (a)"),
            "INSERT INTO t (a) VALUES (a: 1) ON CONFLICT (a) DO UPDATE SET a = (2) RETURNING (a)"
        );
    }

    #[test]
    fn broken_statements_lose_only_their_own_hints() {
        assert_eq!(
            pg("INSERT INTO t (a) VALUES (1; INSERT INTO t (a) VALUES (2)"),
            "INSERT INTO t (a) VALUES (1; INSERT INTO t (a) VALUES (a: 2)"
        );
    }

    #[test]
    fn other_statements_have_no_hints() {
        for sql in [
            "SELECT * FROM (VALUES (1, 2)) v",
            "INSERT INTO t (a) SELECT 1",
            "INSERT INTO t DEFAULT VALUES",
            "UPDATE t SET a = 1",
        ] {
            assert_eq!(pg(sql), sql);
        }
    }

    #[test]
    fn sqlite_insert_or_replace() {
        assert_eq!(
            hinted(
                "INSERT OR REPLACE INTO t (a) VALUES (?1)",
                EngineKind::SQLite
            ),
            "INSERT OR REPLACE INTO t (a) VALUES (a: ?1)"
        );
    }

    #[test]
    fn bulk_inserts_are_capped() {
        let rows = vec!["(1, 2)"; MAX_HINTS].join(", ");
        let sql = format!("INSERT INTO t (a, b) VALUES {rows}");
        assert_eq!(
            insert_hints(&sql, EngineKind::SQLite, |_| None).len(),
            MAX_HINTS
        );
    }
}
