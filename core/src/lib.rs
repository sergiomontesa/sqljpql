//! Conversión SQL <-> JPQL y de joins implícitos a explícitos.
//! Alcance: un único SELECT sin subconsultas ni UNION. Lo no soportado
//! devuelve error: es preferible a generar una consulta que cambie resultados.
mod entities;
mod format;
mod joins;
mod jpql;
pub mod mapping;
mod query;

pub use entities::{from_sources, load_dir};
pub use format::format;
pub use mapping::Mapping;

#[derive(Debug, thiserror::Error)]
pub enum ConvError {
    #[error("error de sintaxis: {0}")]
    Parse(String),
    #[error("no soportado: {0}")]
    Unsupported(String),
    #[error("mapeo: {0}")]
    Mapping(String),
}

/// Consulta convertida y avisos que conviene revisar.
#[derive(Debug)]
pub struct Output {
    pub text: String,
    pub warnings: Vec<String>,
}

/// `FROM a, b WHERE ...` (incluido `(+)` de Oracle) -> `FROM a JOIN b ON ...`.
/// El mapeo es opcional y solo sirve para cualificar columnas sin alias.
pub fn implicit_to_joins(sql: &str, mapping: Option<&Mapping>) -> Result<Output, ConvError> {
    let mut q = query::parse_sql(sql)?;
    let mut warnings = Vec::new();
    joins::make_explicit(&mut q, mapping, &mut warnings)?;
    finish(sql, Output { text: q.to_string(), warnings })
}

pub fn sql_to_jpql(sql: &str, mapping: &Mapping) -> Result<Output, ConvError> {
    finish(sql, jpql::sql_to_jpql(sql, mapping)?)
}

pub fn jpql_to_sql(jpql: &str, mapping: &Mapping) -> Result<Output, ConvError> {
    finish(jpql, jpql::jpql_to_sql(jpql, mapping)?)
}

/// Formatea el resultado y avisa de lo que se pierde al pasar por el AST.
fn finish(source: &str, mut out: Output) -> Result<Output, ConvError> {
    out.text = format::format(&out.text)?;
    if format::has_comments(source) {
        out.warnings.push("los comentarios y hints no se conservan al convertir".into());
    }
    Ok(out)
}
