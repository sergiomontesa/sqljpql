//! Formateador basado en tokens, válido para SQL y JPQL. No pasa por el AST:
//! así conserva comentarios, hints, JOIN FETCH y sintaxis no convertible.
use sqlparser::dialect::OracleDialect;
use sqlparser::tokenizer::{Token, Tokenizer, Whitespace};

use crate::ConvError;

const KEYWORDS: &[&str] = &[
    "ALL", "AND", "AS", "ASC", "BETWEEN", "BY", "CASE", "CONNECT", "CROSS", "DELETE", "DESC",
    "DISTINCT", "ELSE", "END", "EXISTS", "FETCH", "FROM", "FULL", "GROUP", "HAVING", "IN", "INNER",
    "INSERT", "INTERSECT", "INTO", "IS", "JOIN", "LEFT", "LIKE", "MINUS", "NOT", "NULL", "NULLS",
    "ON", "OR", "ORDER", "OUTER", "RIGHT", "SELECT", "SET", "START", "THEN", "UNION", "UPDATE",
    "VALUES", "WHEN", "WHERE", "WITH",
];

fn tokenize(src: &str) -> Result<Vec<Token>, ConvError> {
    Tokenizer::new(&OracleDialect {}, src)
        .with_unescape(false)
        .tokenize()
        .map_err(|e| ConvError::Parse(e.to_string()))
}

pub(crate) fn has_comments(src: &str) -> bool {
    tokenize(src).is_ok_and(|ts| ts.iter().any(is_comment))
}

fn is_comment(t: &Token) -> bool {
    matches!(
        t,
        Token::Whitespace(Whitespace::SingleLineComment { .. } | Whitespace::MultiLineComment(_))
    )
}

/// Un nivel por consulta o paréntesis.
struct Level {
    indent: usize,
    subquery: bool,
    clause: &'static str,
    between: bool,
}

fn newline(out: &mut String, indent: usize) {
    out.truncate(out.trim_end().len());
    if !out.is_empty() {
        out.push('\n');
        out.push_str(&"  ".repeat(indent));
    }
}

pub fn format(src: &str) -> Result<String, ConvError> {
    let tokens: Vec<Token> = tokenize(src)?
        .into_iter()
        .filter(|t| is_comment(t) || !matches!(t, Token::Whitespace(_)))
        .collect();
    // Palabra clave en la posición i; `p.order` o `:from` no lo son.
    let keyword = |i: usize| -> Option<&'static str> {
        let Some(Token::Word(w)) = tokens.get(i) else { return None };
        let qualified = (i > 0 && matches!(tokens[i - 1], Token::Period | Token::Colon))
            || matches!(tokens.get(i + 1), Some(Token::Period));
        if w.quote_style.is_some() || qualified {
            return None;
        }
        KEYWORDS.iter().copied().find(|k| w.value.eq_ignore_ascii_case(k))
    };

    let mut out = String::new();
    let mut levels = vec![Level { indent: 0, subquery: true, clause: "", between: false }];
    let mut glue = true; // sin espacio antes del siguiente token

    for (i, token) in tokens.iter().enumerate() {
        let kw = keyword(i);
        let prev_kw = i.checked_sub(1).and_then(keyword);
        let top = levels.last_mut().expect("siempre queda el nivel raíz");

        if is_comment(token) {
            if !glue {
                out.push(' ');
            }
            out.push_str(token.to_string().trim_end());
            if matches!(token, Token::Whitespace(Whitespace::SingleLineComment { .. })) {
                newline(&mut out, top.indent + 1);
                glue = true;
            } else {
                glue = false;
            }
            continue;
        }

        // Saltos de línea antes del token (solo dentro de consultas).
        let mut broke = false;
        if top.subquery {
            match kw {
                Some(k @ ("SELECT" | "FROM" | "WHERE" | "GROUP" | "HAVING" | "ORDER" | "UNION"
                | "INTERSECT" | "MINUS" | "CONNECT" | "START" | "SET" | "VALUES")) => {
                    // DELETE FROM y WITHIN GROUP (ORDER BY ...) no abren cláusula.
                    if !(k == "FROM" && prev_kw == Some("DELETE")) {
                        newline(&mut out, top.indent);
                        broke = true;
                    }
                    top.clause = k;
                }
                Some("JOIN" | "LEFT" | "RIGHT" | "FULL" | "INNER" | "CROSS") => {
                    let continues = matches!(
                        prev_kw,
                        Some("LEFT" | "RIGHT" | "FULL" | "INNER" | "CROSS" | "OUTER")
                    );
                    // LEFT(...) y RIGHT(...) son funciones.
                    if !continues && !matches!(tokens.get(i + 1), Some(Token::LParen)) {
                        newline(&mut out, top.indent + 1);
                        broke = true;
                        top.clause = "JOIN";
                    }
                }
                Some("BETWEEN") => top.between = true,
                Some("AND") if top.between => top.between = false,
                Some("AND" | "OR") => {
                    let extra = if top.clause == "JOIN" { 2 } else { 1 };
                    newline(&mut out, top.indent + extra);
                    broke = true;
                }
                _ => {}
            }
        }

        let outer_join_mark = matches!(token, Token::LParen)
            && matches!(tokens.get(i + 1), Some(Token::Plus))
            && matches!(tokens.get(i + 2), Some(Token::RParen));
        let is_call = matches!(token, Token::LParen)
            && i > 0
            && matches!(tokens[i - 1], Token::Word(_))
            && prev_kw.is_none_or(|k| matches!(k, "LEFT" | "RIGHT"));
        let no_space_before = matches!(token, Token::Comma | Token::Period | Token::RParen | Token::SemiColon)
            || outer_join_mark
            || is_call;

        if matches!(token, Token::RParen) && levels.len() > 1 {
            let closed = levels.pop().expect("hay más de un nivel");
            if closed.subquery {
                newline(&mut out, closed.indent - 1);
                broke = true;
            }
        }

        if !broke && !glue && !no_space_before {
            out.push(' ');
        }
        match kw {
            Some(k) => out.push_str(k),
            None => out.push_str(&token.to_string()),
        }

        // Unario: `= -1`, `(-x`, `, +2`.
        let unary = matches!(token, Token::Minus | Token::Plus)
            && (i == 0
                || prev_kw.is_some()
                || !matches!(
                    tokens[i - 1],
                    Token::Word(_) | Token::Number(..) | Token::RParen | Token::SingleQuotedString(_) | Token::Placeholder(_)
                ));
        glue = matches!(token, Token::LParen | Token::Period | Token::Colon) || unary;

        match token {
            Token::LParen => {
                let subquery = matches!(keyword(i + 1), Some("SELECT" | "WITH"));
                // La subconsulta sangra respecto a la línea donde se abre.
                let line = out.rsplit('\n').next().unwrap_or_default();
                let parent = if subquery {
                    (line.len() - line.trim_start().len()) / 2
                } else {
                    levels.last().expect("nivel raíz").indent
                };
                levels.push(Level {
                    indent: parent + usize::from(subquery),
                    subquery,
                    clause: "",
                    between: false,
                });
            }
            Token::Comma => {
                let top = levels.last().expect("nivel raíz");
                if top.subquery && matches!(top.clause, "SELECT" | "SET" | "FROM") {
                    newline(&mut out, top.indent + 1);
                    glue = true;
                }
            }
            _ => {}
        }
    }
    Ok(out.trim_end().to_string())
}
