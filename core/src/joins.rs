use std::collections::BTreeSet;
use std::ops::ControlFlow;

use sqlparser::ast::*;

use crate::query::*;
use crate::{ConvError, Mapping};

struct Pred {
    expr: Expr,
    tables: BTreeSet<usize>,
    /// Tabla marcada con (+): la que puede no tener filas.
    optional: Option<usize>,
}

pub(crate) fn make_explicit(
    q: &mut Query,
    mapping: Option<&Mapping>,
    warnings: &mut Vec<String>,
) -> Result<(), ConvError> {
    let select = select_mut(q);
    let has_plus = select.selection.as_ref().is_some_and(contains_plus);
    if select.from.len() < 2 {
        return if has_plus { unsupported("(+) sin varias tablas en FROM") } else { Ok(()) };
    }
    if select.from.iter().any(|t| !t.joins.is_empty()) {
        return unsupported("mezcla de comas y JOIN en el mismo FROM");
    }

    let mut tables = Vec::new();
    for t in &select.from {
        let (parts, alias) = table_ref(&t.relation)?;
        tables.push((parts.last().cloned().unwrap_or_default(), alias));
    }

    let mut conjuncts = Vec::new();
    if let Some(w) = select.selection.take() {
        split_and(w, &mut conjuncts);
    }

    let mut preds = Vec::new();
    let mut filters = Vec::new();
    for mut expr in conjuncts {
        let (refs, plus, unqualified) = analyze(&mut expr, &tables, mapping)?;
        if plus.len() > 1 {
            return unsupported(format!("(+) en dos tablas a la vez: {expr}"));
        }
        let optional = plus.first().copied();
        if unqualified && optional.is_some() {
            return unsupported(format!("columna sin alias junto a (+): {expr}"));
        }
        if unqualified {
            warnings.push(format!("columna sin alias, se deja en WHERE: {expr}"));
            filters.push(expr);
        } else if refs.len() > 1 || optional.is_some() {
            // Los filtros `col(+) = valor` deben ir en el ON, no en WHERE.
            preds.push(Pred { expr, tables: refs, optional });
        } else {
            filters.push(expr);
        }
    }

    let optionals: BTreeSet<usize> = preds.iter().filter_map(|p| p.optional).collect();
    let start = (0..tables.len())
        .find(|i| !optionals.contains(i))
        .ok_or_else(|| ConvError::Unsupported("ciclo de outer joins".into()))?;

    let mut placed = BTreeSet::from([start]);
    let mut pending: Vec<usize> = (0..tables.len()).filter(|&i| i != start).collect();
    let mut joins = Vec::new();

    while !pending.is_empty() {
        // Una tabla es unible si algún predicado queda completo al añadirla.
        let ready = |i: usize| {
            let mine: Vec<&Pred> = preds.iter().filter(|p| p.tables.contains(&i)).collect();
            let complete = |p: &&Pred| p.tables.iter().all(|t| *t == i || placed.contains(t));
            if optionals.contains(&i) {
                // Todas sus condiciones (+) deben poder ir en su ON.
                mine.iter().filter(|p| p.optional == Some(i)).all(complete)
            } else {
                mine.iter().any(|p| p.optional.is_none() && complete(p))
            }
        };
        let pos = match pending.iter().position(|&i| ready(i)) {
            Some(p) => p,
            None => match pending.iter().position(|i| !optionals.contains(i)) {
                Some(p) => p,
                None => return unsupported("no se puede ordenar los outer joins"),
            },
        };
        let idx = pending.remove(pos);
        placed.insert(idx);

        let outer = optionals.contains(&idx);
        let (now, later): (Vec<Pred>, Vec<Pred>) = preds
            .into_iter()
            .partition(|p| p.tables.iter().all(|t| placed.contains(t)));
        preds = later;

        let mut on = Vec::new();
        for p in now {
            // En un LEFT JOIN, un predicado sin (+) filtra el resultado: va a WHERE.
            if outer == (p.optional == Some(idx)) {
                on.push(p.expr);
            } else if p.optional.is_none() {
                filters.push(p.expr);
            } else {
                return unsupported(format!("(+) incoherente: {}", p.expr));
            }
        }

        let mut relation = select.from[idx].relation.clone();
        drop_as(&mut relation);
        let join_operator = match and_all(on) {
            Some(e) if outer => JoinOperator::Left(JoinConstraint::On(e)),
            Some(e) => JoinOperator::Join(JoinConstraint::On(e)),
            None => {
                warnings.push(format!("sin condición para {}: CROSS JOIN", tables[idx].1));
                JoinOperator::CrossJoin(JoinConstraint::None)
            }
        };
        joins.push(Join { relation, global: false, join_operator });
    }

    let mut first = select.from[start].relation.clone();
    drop_as(&mut first);
    select.from = vec![TableWithJoins { relation: first, joins }];
    select.selection = and_all(filters);
    Ok(())
}

fn contains_plus(e: &Expr) -> bool {
    visit_expressions(e, |x| match x {
        Expr::OuterJoin(_) => ControlFlow::Break(()),
        _ => ControlFlow::Continue(()),
    })
    .is_break()
}

/// Devuelve tablas referenciadas, tablas con (+) y si hay columnas sin resolver.
/// De paso cualifica columnas (con el mapeo) y elimina las marcas (+).
fn analyze(
    expr: &mut Expr,
    tables: &[(String, String)],
    mapping: Option<&Mapping>,
) -> Result<(BTreeSet<usize>, BTreeSet<usize>, bool), ConvError> {
    let find = |alias: &str| tables.iter().position(|(_, a)| a.eq_ignore_ascii_case(alias));
    let mut unqualified = false;

    let _ = visit_expressions_mut(expr, |e| {
        if let Expr::Identifier(id) = e {
            let owners: Vec<&(String, String)> = tables
                .iter()
                .filter(|(t, _)| {
                    mapping
                        .and_then(|m| m.by_table(t).ok())
                        .is_some_and(|em| em.has_column(&id.value))
                })
                .collect();
            let pseudo = ["SYSDATE", "SYSTIMESTAMP", "ROWNUM", "USER"]
                .iter()
                .any(|p| id.value.eq_ignore_ascii_case(p));
            if let [(_, alias)] = owners[..] {
                *e = Expr::CompoundIdentifier(vec![Ident::new(alias), id.clone()]);
            } else if !pseudo {
                unqualified = true;
            }
        }
        ControlFlow::<()>::Continue(())
    });

    let mut refs = BTreeSet::new();
    let mut plus = BTreeSet::new();
    let _ = visit_expressions(expr, |e| {
        match e {
            Expr::CompoundIdentifier(p) if p.len() >= 2 => {
                refs.extend(find(&p[p.len() - 2].value));
            }
            Expr::OuterJoin(inner) => {
                if let Expr::CompoundIdentifier(p) = inner.as_ref() {
                    plus.extend(find(&p[p.len() - 2].value));
                } else {
                    unqualified = true;
                }
            }
            _ => {}
        }
        ControlFlow::<()>::Continue(())
    });

    let _ = visit_expressions_mut(expr, |e| {
        if let Expr::OuterJoin(inner) = e {
            *e = (**inner).clone();
        }
        ControlFlow::<()>::Continue(())
    });
    Ok((refs, plus, unqualified))
}
