use std::ops::ControlFlow;

use sqlparser::ast::*;
use sqlparser::dialect::OracleDialect;
use sqlparser::tokenizer::{Token, Tokenizer};

use crate::mapping::EntityMap;
use crate::query::*;
use crate::{ConvError, Mapping, Output};

/// (alias, entidad) visibles en la consulta.
type Scope<'m> = Vec<(String, &'m EntityMap)>;

fn lookup<'s, 'm>(scope: &'s Scope<'m>, alias: &str) -> Result<&'s (String, &'m EntityMap), ConvError> {
    scope
        .iter()
        .find(|(a, _)| a.eq_ignore_ascii_case(alias))
        .ok_or_else(|| ConvError::Mapping(format!("alias desconocido: {alias}")))
}

fn path(parts: &[&str]) -> Expr {
    Expr::CompoundIdentifier(parts.iter().map(|p| Ident::new(*p)).collect())
}

fn set_table(t: &mut TableFactor, names: &[&str], alias: &str) {
    if let TableFactor::Table { name, alias: a, .. } = t {
        *name = ObjectName(names.iter().map(|n| ObjectNamePart::Identifier(Ident::new(*n))).collect());
        *a = Some(TableAlias { explicit: false, name: Ident::new(alias), columns: vec![], at: None });
    }
}

fn join_on(op: &mut JoinOperator) -> Result<(&mut JoinConstraint, bool), ConvError> {
    use JoinOperator as J;
    match op {
        J::Join(c) | J::Inner(c) | J::CrossJoin(c) => Ok((c, false)),
        J::Left(c) | J::LeftOuter(c) => Ok((c, true)),
        _ => unsupported("RIGHT y FULL JOIN no existen en JPQL estándar; reescribe con LEFT JOIN"),
    }
}

/// Traduce las columnas/atributos de todas las cláusulas.
fn rewrite_exprs<F>(q: &mut Query, mut f: F) -> Result<(), ConvError>
where
    F: FnMut(&mut Expr) -> Result<(), ConvError>,
{
    let r = visit_expressions_mut(q, |e| match f(e) {
        Ok(()) => ControlFlow::Continue(()),
        Err(err) => ControlFlow::Break(err),
    });
    match r {
        ControlFlow::Break(e) => Err(e),
        ControlFlow::Continue(()) => Ok(()),
    }
}

fn select_aliases(s: &Select) -> Vec<String> {
    s.projection
        .iter()
        .filter_map(|i| match i {
            SelectItem::ExprWithAlias { alias, .. } => Some(alias.value.clone()),
            _ => None,
        })
        .collect()
}

pub(crate) fn sql_to_jpql(sql: &str, m: &Mapping) -> Result<Output, ConvError> {
    let mut q = parse_sql(sql)?;
    let mut warnings = Vec::new();
    crate::joins::make_explicit(&mut q, Some(m), &mut warnings)?;
    if q.limit_clause.is_some() || q.fetch.is_some() {
        return unsupported("paginación: usa setFirstResult / setMaxResults");
    }

    let select = select_mut(&mut q);
    if select.from.len() != 1 {
        return unsupported("SELECT sin FROM");
    }
    let mut scope: Scope = Vec::new();
    let twj = &select.from[0];
    for t in std::iter::once(&twj.relation).chain(twj.joins.iter().map(|j| &j.relation)) {
        let (parts, alias) = table_ref(t)?;
        scope.push((alias, m.by_table(parts.last().map_or("", |s| s))?));
    }
    let root = scope[0].clone();
    set_table(&mut select.from[0].relation, &[&root.1.name], &root.0);

    // Joins: si el ON es la FK de una relación, se usa la navegación JPQL.
    for (i, join) in select.from[0].joins.iter_mut().enumerate() {
        let (alias, entity) = scope[i + 1].clone();
        let (constraint, _) = join_on(&mut join.join_operator)?;
        let mut conds = Vec::new();
        if let JoinConstraint::On(e) = constraint {
            split_and(e.clone(), &mut conds);
        }
        let found = scope[..=i].iter().find_map(|(src, from)| {
            let fields = from
                .many_to_one
                .iter()
                .map(|r| &r.field)
                .chain(from.one_to_many.iter().map(|c| &c.field));
            fields.into_iter().find_map(|field| {
                let (target, pairs) = m.navigation(from, field).ok()?;
                if target.name != entity.name {
                    return None;
                }
                // Todas las columnas de la FK deben aparecer en el ON.
                let used: Option<Vec<usize>> = pairs
                    .iter()
                    .map(|(a, b)| conds.iter().position(|c| is_equality(c, (src, a), (&alias, b))))
                    .collect();
                Some((used?, src.clone(), field.clone()))
            })
        });
        if let Some((used, src, field)) = found {
            let mut pos = 0;
            conds.retain(|_| {
                pos += 1;
                !used.contains(&(pos - 1))
            });
            *constraint = and_all(conds).map_or(JoinConstraint::None, JoinConstraint::On);
            set_table(&mut join.relation, &[&src, &field], &alias);
        } else {
            set_table(&mut join.relation, &[&entity.name], &alias);
            warnings.push(format!(
                "join con {} sin relación mapeada: requiere Hibernate 5.1+ o EclipseLink",
                entity.name
            ));
        }
    }

    let single = scope.len() == 1;
    let aliases = select_aliases(select);
    for item in &mut select.projection {
        let star = match item {
            SelectItem::Wildcard(_) => Some(root.0.clone()),
            SelectItem::QualifiedWildcard(SelectItemQualifiedWildcardKind::ObjectName(n), _) => {
                Some(n.to_string())
            }
            _ => None,
        };
        if let Some(a) = star {
            if !single {
                warnings.push(format!("`*` convertido en la entidad `{a}`: revisa la proyección"));
            }
            *item = SelectItem::UnnamedExpr(Expr::Identifier(Ident::new(a)));
        }
    }

    rewrite_exprs(&mut q, |e| {
        match e {
            Expr::CompoundIdentifier(p) if p.len() == 2 => {
                let (alias, ent) = lookup(&scope, &p[0].value)?;
                let col = &p[1].value;
                if let Some(f) = ent.field(col) {
                    *e = attribute(alias, f);
                } else if let Some((r, referenced)) = ent.fk(col) {
                    let target = m.by_entity(&r.target)?;
                    let f = target.field(referenced).ok_or_else(|| {
                        ConvError::Mapping(format!("{} sin columna {referenced}", r.target))
                    })?;
                    *e = attribute(alias, &format!("{}.{f}", r.field));
                } else {
                    return Err(ConvError::Mapping(format!("columna sin atributo: {}.{col}", ent.table)));
                }
            }
            Expr::Identifier(id) => {
                let v = &id.value;
                if v.eq_ignore_ascii_case("ROWNUM") {
                    return unsupported("ROWNUM: usa setMaxResults");
                }
                if v.eq_ignore_ascii_case("SYSDATE") || v.eq_ignore_ascii_case("SYSTIMESTAMP") {
                    *id = Ident::new("CURRENT_TIMESTAMP");
                } else if scope.iter().any(|(a, _)| a == v) || aliases.contains(v) {
                    // alias de entidad (salida de `*`) o alias de proyección
                } else {
                    let owners: Vec<_> = scope.iter().filter(|(_, em)| em.field(v).is_some()).collect();
                    let [(alias, ent)] = owners[..] else {
                        return Err(ConvError::Mapping(format!("columna desconocida o ambigua: {v}")));
                    };
                    *e = attribute(alias, ent.field(v).unwrap_or_default());
                }
            }
            Expr::Function(f) => {
                if f.name.to_string().eq_ignore_ascii_case("NVL") {
                    f.name = ObjectName(vec![ObjectNamePart::Identifier(Ident::new("COALESCE"))]);
                }
                // COUNT(*) no existe en JPQL.
                if let FunctionArguments::List(list) = &mut f.args {
                    for a in &mut list.args {
                        if matches!(a, FunctionArg::Unnamed(FunctionArgExpr::Wildcard)) {
                            *a = FunctionArg::Unnamed(FunctionArgExpr::Expr(Expr::Identifier(Ident::new(&root.0))));
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(())
    })?;

    Ok(Output { text: q.to_string(), warnings })
}

/// `alias.id.pedidoId`
fn attribute(alias: &str, field: &str) -> Expr {
    let parts: Vec<&str> = std::iter::once(alias).chain(field.split('.')).collect();
    path(&parts)
}

/// ¿Es `c` la igualdad `a.col = b.col` (en cualquier orden)?
fn is_equality(c: &Expr, a: (&str, &str), b: (&str, &str)) -> bool {
    let is = |e: &Expr, (t, col): (&str, &str)| {
        matches!(e, Expr::CompoundIdentifier(p) if p.len() == 2
            && p[0].value.eq_ignore_ascii_case(t) && p[1].value.eq_ignore_ascii_case(col))
    };
    matches!(c, Expr::BinaryOp { left, op: BinaryOperator::Eq, right }
        if (is(left, a) && is(right, b)) || (is(left, b) && is(right, a)))
}

/// sqlparser no conoce `JOIN FETCH`: se elimina FETCH tras JOIN, usando tokens
/// para no tocar literales ni `FETCH FIRST`.
fn strip_fetch(jpql: &str) -> Result<(String, bool), ConvError> {
    let tokens = Tokenizer::new(&OracleDialect {}, jpql)
        .with_unescape(false)
        .tokenize()
        .map_err(|e| ConvError::Parse(e.to_string()))?;
    let mut out = String::new();
    let (mut after_join, mut removed) = (false, false);
    for t in tokens {
        let word = match &t {
            Token::Word(w) if w.quote_style.is_none() => Some(w.value.to_ascii_uppercase()),
            _ => None,
        };
        if after_join && word.as_deref() == Some("FETCH") {
            removed = true;
            after_join = false;
            continue;
        }
        if !matches!(t, Token::Whitespace(_)) {
            after_join = word.as_deref() == Some("JOIN");
        }
        out.push_str(&t.to_string());
    }
    Ok((out, removed))
}

pub(crate) fn jpql_to_sql(jpql: &str, m: &Mapping) -> Result<Output, ConvError> {
    let (text, fetched) = strip_fetch(jpql)?;
    let mut q = parse_sql(&text)?;
    let mut warnings = Vec::new();
    if fetched {
        warnings.push("JOIN FETCH: las columnas de la relación no se añaden al SELECT".into());
    }

    let select = select_mut(&mut q);
    if select.from.len() != 1 {
        return unsupported("varias raíces en FROM: conviértelas a JOIN");
    }
    let mut scope: Scope = Vec::new();
    let (parts, root_alias) = table_ref(&select.from[0].relation)?;
    let root = m.by_entity(parts.last().map_or("", |s| s))?;
    scope.push((root_alias.clone(), root));
    set_table(&mut select.from[0].relation, &[&root.table], &root_alias);

    for join in &mut select.from[0].joins {
        let (parts, alias) = table_ref(&join.relation)?;
        let (constraint, outer) = join_on(&mut join.join_operator)?;
        let mut conds = Vec::new();
        // Las condiciones ON del usuario se traducen después, con el resto.
        if let JoinConstraint::On(e) = constraint {
            split_and(e.clone(), &mut conds);
        }
        let entity = match parts.as_slice() {
            [src, field] => {
                let (src, from) = lookup(&scope, src)?.clone();
                let (target, pairs) = m.navigation(from, field)?;
                for (i, (own, other)) in pairs.iter().enumerate() {
                    conds.insert(i, Expr::BinaryOp {
                        left: Box::new(path(&[&alias, other])),
                        op: BinaryOperator::Eq,
                        right: Box::new(path(&[&src, own])),
                    });
                }
                target
            }
            [name] => m.by_entity(name)?,
            _ => return unsupported("rutas de join con más de un nivel"),
        };
        let cond = and_all(conds).ok_or_else(|| ConvError::Unsupported("join sin condición".into()))?;
        *constraint = JoinConstraint::On(cond);
        if !outer {
            join.join_operator = JoinOperator::Join(constraint.clone());
        }
        set_table(&mut join.relation, &[&entity.table], &alias);
        scope.push((alias, entity));
    }

    // `SELECT p` -> `SELECT p.*`
    for item in &mut select.projection {
        if let SelectItem::UnnamedExpr(Expr::Identifier(id)) = item {
            if scope.iter().any(|(a, _)| *a == id.value) {
                *item = SelectItem::QualifiedWildcard(
                    SelectItemQualifiedWildcardKind::ObjectName(ObjectName(vec![ObjectNamePart::Identifier(id.clone())])),
                    WildcardAdditionalOptions::default(),
                );
            }
        }
    }

    rewrite_exprs(&mut q, |e| {
        match e {
            Expr::CompoundIdentifier(p) if p.len() >= 2 => {
                let (alias, ent) = lookup(&scope, &p[0].value)?;
                let attr = p[1..].iter().map(|i| i.value.as_str()).collect::<Vec<_>>().join(".");
                if let Some(c) = ent.column(&attr) {
                    *e = path(&[alias, c]);
                } else if let Some(r) = ent.many_to_one.iter().find(|r| r.field == p[1].value) {
                    // `alias.relacion[.id...]` se resuelve con la FK, sin join.
                    let target = m.by_entity(&r.target)?;
                    let rest = p[2..].iter().map(|i| i.value.as_str()).collect::<Vec<_>>().join(".");
                    let fk = match (rest.is_empty(), r.join_columns.as_slice()) {
                        (true, [(own, _)]) => Some(own),
                        (false, pairs) => target
                            .column(&rest)
                            .and_then(|c| pairs.iter().find(|(_, pk)| pk.eq_ignore_ascii_case(c)))
                            .map(|(own, _)| own),
                        _ => None,
                    };
                    match fk {
                        Some(own) => *e = path(&[alias, own]),
                        None => return unsupported(format!("navegación implícita `{attr}`: declara el JOIN")),
                    }
                } else if p.len() > 2 || !ent.has_column(&attr) {
                    // has_column: columnas generadas al traducir los JOIN
                    return Err(ConvError::Mapping(format!("atributo desconocido: {}.{attr}", ent.name)));
                }
            }
            // COUNT(p) -> COUNT(p.<pk>) no se puede saber sin @Id: se usa *
            Expr::Function(f) if f.name.to_string().eq_ignore_ascii_case("COUNT") => {
                if let FunctionArguments::List(list) = &mut f.args {
                    let distinct = list.duplicate_treatment == Some(DuplicateTreatment::Distinct);
                    for a in &mut list.args {
                        if let FunctionArg::Unnamed(FunctionArgExpr::Expr(Expr::Identifier(id))) = a {
                            // COUNT(DISTINCT *) no es SQL válido.
                            if id.value == root_alias && distinct {
                                return unsupported("COUNT(DISTINCT entidad): usa COUNT(DISTINCT alias.id)");
                            }
                            if id.value == root_alias {
                                *a = FunctionArg::Unnamed(FunctionArgExpr::Wildcard);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(())
    })?;

    Ok(Output { text: q.to_string(), warnings })
}
