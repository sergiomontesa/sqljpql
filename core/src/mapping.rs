use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::ConvError;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Mapping {
    #[serde(rename = "entity")]
    pub entities: Vec<EntityMap>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntityMap {
    pub name: String,
    pub table: String,
    /// Carpeta o proyecto de origen (relativa al directorio de carga).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// Columnas de la clave primaria.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub id_columns: Vec<String>,
    /// columna -> atributo (`id.pedidoId` en claves compuestas)
    pub columns: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub many_to_one: Vec<Relation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub one_to_many: Vec<Collection>,
}

/// @ManyToOne u @OneToOne propietario.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Relation {
    pub field: String,
    pub target: String,
    /// Pares [columna propia, columna referenciada].
    pub join_columns: Vec<(String, String)>,
}

/// @OneToMany(mappedBy = ...)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Collection {
    pub field: String,
    pub target: String,
    pub mapped_by: String,
}

impl Mapping {
    pub fn from_toml(src: &str) -> Result<Self, ConvError> {
        toml::from_str(src).map_err(|e| ConvError::Mapping(e.to_string()))
    }

    pub fn to_toml(&self) -> Result<String, ConvError> {
        toml::to_string(self).map_err(|e| ConvError::Mapping(e.to_string()))
    }

    /// Carga un mapeo desde JSON
    pub fn from_json(src: &str) -> Result<Self, ConvError> {
        serde_json::from_str(src).map_err(|e| ConvError::Mapping(e.to_string()))
    }

    /// Serializa el mapeo a JSON
    pub fn to_json(&self) -> Result<String, ConvError> {
        serde_json::to_string_pretty(self).map_err(|e| ConvError::Mapping(e.to_string()))
    }

    pub(crate) fn by_table(&self, table: &str) -> Result<&EntityMap, ConvError> {
        let mut found = self.entities.iter().filter(|e| e.table.eq_ignore_ascii_case(table));
        match (found.next(), found.next()) {
            (Some(e), None) => Ok(e),
            (None, _) => Err(ConvError::Mapping(format!("tabla sin entidad: {table}"))),
            _ => Err(ConvError::Mapping(format!("varias entidades para la tabla {table}"))),
        }
    }

    /// Los nombres de entidad JPQL distinguen mayúsculas.
    pub(crate) fn by_entity(&self, name: &str) -> Result<&EntityMap, ConvError> {
        self.entities
            .iter()
            .find(|e| e.name == name)
            .ok_or_else(|| ConvError::Mapping(format!("entidad desconocida: {name}")))
    }

    /// Pares (columna en `from`, columna en el destino) de una relación o colección.
    pub(crate) fn navigation(
        &self,
        from: &EntityMap,
        field: &str,
    ) -> Result<(&EntityMap, Vec<(String, String)>), ConvError> {
        if let Some(r) = from.many_to_one.iter().find(|r| r.field == field) {
            return Ok((self.by_entity(&r.target)?, r.join_columns.clone()));
        }
        let missing = || ConvError::Mapping(format!("relación no mapeada: {}.{field}", from.name));
        let c = from.one_to_many.iter().find(|c| c.field == field).ok_or_else(missing)?;
        let target = self.by_entity(&c.target)?;
        // La FK está en el destino: se invierten los pares.
        let owner = target.many_to_one.iter().find(|r| r.field == c.mapped_by).ok_or_else(missing)?;
        let pairs = owner.join_columns.iter().map(|(fk, pk)| (pk.clone(), fk.clone())).collect();
        Ok((target, pairs))
    }
}

impl EntityMap {
    pub(crate) fn field(&self, column: &str) -> Option<&str> {
        self.columns
            .iter()
            .find(|(c, _)| c.eq_ignore_ascii_case(column))
            .map(|(_, f)| f.as_str())
    }

    pub(crate) fn column(&self, field: &str) -> Option<&str> {
        self.columns.iter().find(|(_, f)| *f == field).map(|(c, _)| c.as_str())
    }

    pub(crate) fn has_column(&self, column: &str) -> bool {
        self.field(column).is_some() || self.fk(column).is_some()
    }

    /// Relación que usa la columna como FK y la columna a la que apunta.
    pub(crate) fn fk(&self, column: &str) -> Option<(&Relation, &str)> {
        self.many_to_one.iter().find_map(|r| {
            r.join_columns
                .iter()
                .find(|(c, _)| c.eq_ignore_ascii_case(column))
                .map(|(_, pk)| (r, pk.as_str()))
        })
    }
}
