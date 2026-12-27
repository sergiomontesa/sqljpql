//! Utilidades comunes sobre el AST de sqlparser.
use std::ops::ControlFlow;

use sqlparser::ast::*;
use sqlparser::dialect::OracleDialect;
use sqlparser::parser::Parser;

use crate::ConvError;

pub(crate) fn unsupported<T>(what: impl Into<String>) -> Result<T, ConvError> {
    Err(ConvError::Unsupported(what.into()))
}

pub(crate) fn parse_sql(sql: &str) -> Result<Query, ConvError> {
    let mut stmts = Parser::parse_sql(&OracleDialect {}, sql)
        .map_err(|e| ConvError::Parse(e.to_string()))?;
    if stmts.len() != 1 {
        return unsupported("se espera una única sentencia");
    }
    match stmts.remove(0) {
        Statement::Query(q) => {
            check_single_select(&q)?;
            Ok(*q)
        }
        _ => unsupported("solo se convierten sentencias SELECT"),
    }
}

/// Rechaza CTE, UNION y subconsultas, que tienen su propio ámbito de alias.
fn check_single_select(q: &Query) -> Result<(), ConvError> {
    if q.with.is_some() || !matches!(*q.body, SetExpr::Select(_)) {
        return unsupported("WITH, UNION y similares");
    }
    if q.visit(&mut QueryCounter(0)).is_break() {
        return unsupported("subconsultas");
    }
    Ok(())
}

/// Se detiene al encontrar una segunda consulta anidada.
struct QueryCounter(usize);

impl Visitor for QueryCounter {
    type Break = ();

    fn pre_visit_query(&mut self, _: &Query) -> ControlFlow<()> {
        self.0 += 1;
        if self.0 > 1 { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
    }
}

pub(crate) fn select_mut(q: &mut Query) -> &mut Select {
    match q.body.as_mut() {
        SetExpr::Select(s) => s,
        _ => unreachable!("validado en check_single_select"),
    }
}

/// Nombre simple de tabla y alias (si no hay alias, el propio nombre).
pub(crate) fn table_ref(t: &TableFactor) -> Result<(Vec<String>, String), ConvError> {
    match t {
        TableFactor::Table { name, alias, args: None, .. } => {
            let parts: Vec<String> = name
                .0
                .iter()
                .filter_map(|p| p.as_ident().map(|i| i.value.clone()))
                .collect();
            let alias = alias
                .as_ref()
                .map(|a| a.name.value.clone())
                .or_else(|| parts.last().cloned())
                .ok_or_else(|| ConvError::Unsupported("tabla sin nombre".into()))?;
            Ok((parts, alias))
        }
        _ => unsupported("tablas derivadas y funciones de tabla en FROM"),
    }
}

/// Oracle no admite `AS` en alias de tabla y JPQL no lo necesita.
pub(crate) fn drop_as(t: &mut TableFactor) {
    if let TableFactor::Table { alias: Some(a), .. } = t {
        a.explicit = false;
    }
}

pub(crate) fn and_all(mut parts: Vec<Expr>) -> Option<Expr> {
    if parts.is_empty() {
        return None;
    }
    // Un OR suelto necesita paréntesis al combinarlo con AND.
    if parts.len() > 1 {
        for p in &mut parts {
            if matches!(p, Expr::BinaryOp { op: BinaryOperator::Or, .. }) {
                *p = Expr::Nested(Box::new(p.clone()));
            }
        }
    }
    parts.into_iter().reduce(|l, r| Expr::BinaryOp {
        left: Box::new(l),
        op: BinaryOperator::And,
        right: Box::new(r),
    })
}

pub(crate) fn split_and(e: Expr, out: &mut Vec<Expr>) {
    match e {
        Expr::BinaryOp { left, op: BinaryOperator::And, right } => {
            split_and(*left, out);
            split_and(*right, out);
        }
        other => out.push(other),
    }
}
