use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use tree_sitter::{Node, Parser};

use crate::mapping::{Collection, EntityMap, Relation};
use crate::{ConvError, Mapping};

/// Anotación ya interpretada: `@Nombre(clave = valor)`.
#[derive(Debug, Clone, Default)]
struct Ann {
    name: String,
    args: HashMap<String, Value>,
}

#[derive(Debug, Clone)]
enum Value {
    Text(String),
    Ann(Ann),
    List(Vec<Value>),
}

impl Ann {
    fn text(&self, key: &str) -> Option<&str> {
        match self.args.get(key) {
            Some(Value::Text(t)) => Some(t),
            _ => None,
        }
    }

    /// Anotaciones anidadas, vengan sueltas o dentro de `{ ... }`.
    fn nested(&self, key: &str) -> Vec<&Ann> {
        match self.args.get(key) {
            Some(Value::Ann(a)) => vec![a],
            Some(Value::List(l)) => l
                .iter()
                .filter_map(|v| if let Value::Ann(a) = v { Some(a) } else { None })
                .collect(),
            _ => Vec::new(),
        }
    }
}

/// Atributo persistente, anotado en el campo o en el getter.
struct Member {
    name: String,
    type_name: String,
    /// `Set<Pedido>` -> `Pedido`
    element: Option<String>,
    anns: Vec<Ann>,
}

impl Member {
    fn ann(&self, name: &str) -> Option<&Ann> {
        self.anns.iter().find(|a| a.name == name)
    }
}

struct Class {
    name: String,
    folder: Option<String>,
    superclass: bool,
    anns: Vec<Ann>,
    members: Vec<Member>,
}

impl Class {
    fn ann(&self, name: &str) -> Option<&Ann> {
        self.anns.iter().find(|a| a.name == name)
    }
}

/// Mapeo y avisos: lo que no se entiende se omite y se informa, nunca se inventa.
pub fn load_dir(dir: &Path) -> Result<(Mapping, Vec<String>), ConvError> {
    let mut files = Vec::new();
    collect(dir, &mut files).map_err(|e| ConvError::Mapping(format!("{}: {e}", dir.display())))?;
    files.sort();
    let mut sources: Vec<(String, Option<String>)> = Vec::new();
    for f in &files {
        let text = std::fs::read(f).map_err(|e| ConvError::Mapping(format!("{}: {e}", f.display())))?;
        let folder = f
            .parent()
            .and_then(|p| p.strip_prefix(dir).ok())
            .map(|p| {
                let s = p.to_string_lossy().replace('\\', "/");
                if s.is_empty() {
                    dir.file_name().unwrap_or_default().to_string_lossy().to_string()
                } else {
                    s
                }
            })
            .or_else(|| dir.file_name().map(|n| n.to_string_lossy().to_string()));
        // Proyectos antiguos pueden estar en ISO-8859-1; los identificadores suelen ser ASCII.
        sources.push((String::from_utf8_lossy(&text).into_owned(), folder));
    }
    from_sources_with_folders(&sources)
}

fn collect(dir: &Path, out: &mut Vec<std::path::PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        // file_type no sigue enlaces simbólicos: evita ciclos.
        if entry.file_type()?.is_dir() {
            collect(&path, out)?;
        } else if path.extension().is_some_and(|e| e == "java") {
            out.push(path);
        }
    }
    Ok(())
}

pub fn from_sources<S: AsRef<str>>(sources: &[S]) -> Result<(Mapping, Vec<String>), ConvError> {
    let pairs: Vec<(String, Option<String>)> = sources.iter().map(|s| (s.as_ref().to_string(), None)).collect();
    from_sources_with_folders(&pairs)
}

fn from_sources_with_folders(sources: &[(String, Option<String>)]) -> Result<(Mapping, Vec<String>), ConvError> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_java::LANGUAGE.into())
        .map_err(|e| ConvError::Mapping(e.to_string()))?;

    let mut warnings = Vec::new();
    let mut classes = Vec::new();
    for (src, folder) in sources {
        let Some(tree) = parser.parse(src, None) else { continue };
        let root = tree.root_node();
        let mut cursor = root.walk();
        for node in root.named_children(&mut cursor) {
            if node.kind() != "class_declaration" {
                continue;
            }
            let mut class = read_class(node, src);
            class.folder = folder.clone();
            if node.has_error() {
                warnings.push(format!("{}: error de sintaxis, se omite", class.name));
            } else {
                classes.push(class);
            }
        }
    }

    let embeddables: HashMap<&str, &Class> = classes
        .iter()
        .filter(|c| c.ann("Embeddable").is_some())
        .map(|c| (c.name.as_str(), c))
        .collect();
    let entity_classes: Vec<&Class> = classes.iter().filter(|c| c.ann("Entity").is_some()).collect();
    // nombre de clase -> nombre de entidad
    let names: HashMap<&str, String> = entity_classes
        .iter()
        .map(|c| {
            let n = c.ann("Entity").and_then(|a| a.text("name")).unwrap_or(&c.name);
            (c.name.as_str(), n.to_string())
        })
        .collect();

    // Primera pasada: columnas y claves, necesarias para resolver las FK.
    let mut entities = Vec::new();
    for class in &entity_classes {
        if class.superclass || class.ann("Inheritance").is_some() {
            warnings.push(format!("{}: herencia no soportada, se omite", class.name));
            continue;
        }
        let mut entity = read_columns(class, &names[class.name.as_str()], &embeddables, &mut warnings);
        entity.folder = class.folder.clone();
        entities.push((*class, entity));
    }
    let primary_keys: HashMap<String, Vec<String>> = entities
        .iter()
        .map(|(_, e)| (e.name.clone(), e.id_columns.clone()))
        .collect();

    // Segunda pasada: relaciones.
    for (class, entity) in &mut entities {
        for m in &class.members {
            read_relation(m, entity, &names, &primary_keys, &mut warnings);
        }
    }

    let entities: Vec<EntityMap> = entities.into_iter().map(|(_, e)| e).collect();
    if entities.is_empty() {
        return Err(ConvError::Mapping("no se ha encontrado ninguna clase @Entity".into()));
    }
    Ok((Mapping { entities }, warnings))
}

fn read_columns(
    class: &Class,
    name: &str,
    embeddables: &HashMap<&str, &Class>,
    warnings: &mut Vec<String>,
) -> EntityMap {
    let table = match class.ann("Table").and_then(|a| a.text("name")) {
        Some(t) => unquote(t),
        None => {
            warnings.push(format!("{}: sin @Table(name), se asume la tabla {}", class.name, class.name));
            class.name.clone()
        }
    };
    let mut columns = BTreeMap::new();
    let mut id_columns = Vec::new();
    for m in &class.members {
        if m.ann("EmbeddedId").is_some() || m.ann("Embedded").is_some() {
            let Some(embeddable) = embeddables.get(m.type_name.as_str()) else {
                warnings.push(format!("{name}.{}: falta la clase @Embeddable {}", m.name, m.type_name));
                continue;
            };
            let overrides: HashMap<&str, String> = m
                .anns
                .iter()
                .flat_map(|a| match a.name.as_str() {
                    "AttributeOverrides" => a.nested("value"),
                    "AttributeOverride" => vec![a],
                    _ => Vec::new(),
                })
                .filter_map(|o| Some((o.text("name")?, column_name(o.nested("column").first()?)?)))
                .collect();
            for inner in &embeddable.members {
                let column = overrides
                    .get(inner.name.as_str())
                    .cloned()
                    .or_else(|| inner.ann("Column").and_then(column_name))
                    .unwrap_or_else(|| inner.name.clone());
                if m.ann("EmbeddedId").is_some() {
                    id_columns.push(column.clone());
                }
                columns.insert(column, format!("{}.{}", m.name, inner.name));
            }
            continue;
        }
        let relation = ["ManyToOne", "OneToOne", "OneToMany", "ManyToMany", "Transient"];
        if relation.iter().any(|a| m.ann(a).is_some()) {
            continue;
        }
        let column = m.ann("Column").and_then(column_name).unwrap_or_else(|| {
            warnings.push(format!("{name}.{}: sin @Column(name), se usa el nombre del atributo", m.name));
            m.name.clone()
        });
        if m.ann("Id").is_some() {
            id_columns.push(column.clone());
        }
        columns.insert(column, m.name.clone());
    }
    EntityMap {
        name: name.to_string(),
        table,
        folder: None,
        id_columns,
        columns,
        many_to_one: Vec::new(),
        one_to_many: Vec::new(),
    }
}

fn read_relation(
    m: &Member,
    entity: &mut EntityMap,
    names: &HashMap<&str, String>,
    primary_keys: &HashMap<String, Vec<String>>,
    warnings: &mut Vec<String>,
) {
    let label = format!("{}.{}", entity.name, m.name);
    if m.ann("ManyToMany").is_some() {
        warnings.push(format!("{label}: @ManyToMany no soportado"));
    } else if let Some(one_to_many) = m.ann("OneToMany") {
        let target = m.element.as_deref().and_then(|t| names.get(t));
        match (target, one_to_many.text("mappedBy")) {
            (Some(target), Some(mapped_by)) => entity.one_to_many.push(Collection {
                field: m.name.clone(),
                target: target.clone(),
                mapped_by: mapped_by.to_string(),
            }),
            _ => warnings.push(format!("{label}: @OneToMany sin mappedBy o sin tipo conocido")),
        }
    } else if let Some(to_one) = m.ann("ManyToOne").or_else(|| m.ann("OneToOne")) {
        // El lado inverso de un @OneToOne no tiene FK.
        if to_one.text("mappedBy").is_some() {
            return;
        }
        let Some(target) = names.get(m.type_name.as_str()) else {
            warnings.push(format!("{label}: entidad destino {} no encontrada", m.type_name));
            return;
        };
        let target_pk = primary_keys.get(target).map(Vec::as_slice).unwrap_or_default();
        let declared: Vec<&Ann> = m
            .anns
            .iter()
            .flat_map(|a| match a.name.as_str() {
                "JoinColumns" => a.nested("value"),
                "JoinColumn" => vec![a],
                _ => Vec::new(),
            })
            .collect();
        let pairs: Option<Vec<(String, String)>> = declared
            .iter()
            .map(|j| {
                let referenced = j.text("referencedColumnName").map(unquote).or_else(|| {
                    // Sin referencedColumnName solo es inequívoco con clave simple.
                    match (declared.len(), target_pk) {
                        (1, [pk]) => Some(pk.clone()),
                        _ => None,
                    }
                });
                Some((column_name(j)?, referenced?))
            })
            .collect();
        match pairs {
            Some(p) if !p.is_empty() => entity.many_to_one.push(Relation {
                field: m.name.clone(),
                target: target.clone(),
                join_columns: p,
            }),
            _ => warnings.push(format!("{label}: no se pueden determinar las columnas del join")),
        }
    }
}

fn column_name(a: &Ann) -> Option<String> {
    a.text("name").map(unquote)
}

/// Hibernate admite `` `Nombre` `` y "\"Nombre\"" para identificadores sensibles.
fn unquote(s: &str) -> String {
    s.trim_matches(|c| matches!(c, '`' | '"' | '\\')).to_string()
}

fn text<'a>(n: Node, src: &'a str) -> &'a str {
    &src[n.byte_range()]
}

fn children(n: Node<'_>) -> Vec<Node<'_>> {
    let mut cursor = n.walk();
    n.named_children(&mut cursor).collect()
}

/// Último segmento de un nombre cualificado.
fn simple(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name).trim()
}

fn annotations(decl: Node, src: &str) -> Vec<Ann> {
    children(decl)
        .into_iter()
        .filter(|c| c.kind() == "modifiers")
        .flat_map(children)
        .filter(|c| matches!(c.kind(), "annotation" | "marker_annotation"))
        .map(|c| annotation(c, src))
        .collect()
}

fn annotation(n: Node, src: &str) -> Ann {
    let name = n.child_by_field_name("name").map(|c| simple(text(c, src))).unwrap_or_default();
    let mut ann = Ann { name: name.to_string(), args: HashMap::new() };
    for arg in n.child_by_field_name("arguments").map(children).unwrap_or_default() {
        if arg.kind() == "element_value_pair" {
            if let (Some(k), Some(v)) = (arg.child_by_field_name("key"), arg.child_by_field_name("value")) {
                ann.args.insert(text(k, src).to_string(), value(v, src));
            }
        } else if !arg.kind().contains("comment") {
            ann.args.insert("value".to_string(), value(arg, src));
        }
    }
    ann
}

fn value(n: Node, src: &str) -> Value {
    match n.kind() {
        "annotation" | "marker_annotation" => Value::Ann(annotation(n, src)),
        "element_value_array_initializer" => {
            Value::List(children(n).into_iter().map(|c| value(c, src)).collect())
        }
        "string_literal" => {
            let t = text(n, src);
            Value::Text(t.get(1..t.len() - 1).unwrap_or_default().to_string())
        }
        _ => Value::Text(text(n, src).to_string()),
    }
}

fn read_class(node: Node, src: &str) -> Class {
    let name = node.child_by_field_name("name").map(|n| text(n, src)).unwrap_or_default();
    let mut fields = Vec::new();
    let mut getters = Vec::new();
    for item in node.child_by_field_name("body").map(children).unwrap_or_default() {
        let modifiers = children(item)
            .into_iter()
            .find(|c| c.kind() == "modifiers")
            .map(|c| text(c, src))
            .unwrap_or_default();
        let is_static = modifiers.split_whitespace().any(|w| w == "static" || w == "transient");
        let (Some(ty), false) = (item.child_by_field_name("type"), is_static) else { continue };
        let ident = match item.kind() {
            "field_declaration" => item.child_by_field_name("declarator").and_then(|d| d.child_by_field_name("name")),
            "method_declaration" => item.child_by_field_name("name"),
            _ => None,
        };
        let Some(ident) = ident.map(|i| text(i, src)) else { continue };
        let generic = ty.kind() == "generic_type";
        let raw = text(ty, src);
        let member = |name: String| Member {
            name,
            type_name: simple(raw.split('<').next().unwrap_or(raw)).to_string(),
            element: generic.then(|| {
                simple(raw.split_once('<').map_or("", |(_, r)| r.trim_end_matches('>'))).to_string()
            }),
            anns: annotations(item, src),
        };
        if item.kind() == "field_declaration" {
            fields.push(member(ident.to_string()));
        } else if let Some(property) = property_name(ident) {
            let no_params = item.child_by_field_name("parameters").is_some_and(|p| p.named_child_count() == 0);
            if no_params {
                getters.push(member(property));
            }
        }
    }
    // Acceso por propiedad (lo habitual en Hibernate Tools) o por campo, según dónde estén las anotaciones.
    let mapped = |m: &Member| m.anns.iter().any(|a| a.name != "Override");
    let by_property = getters.iter().any(mapped);
    let members = if by_property { getters } else { fields };
    Class {
        name: name.to_string(),
        folder: None,
        superclass: node.child_by_field_name("superclass").is_some(),
        anns: annotations(node, src),
        // Un getter sin anotar puede ser un método auxiliar: no se asume persistente.
        members: members.into_iter().filter(|m| !by_property || mapped(m)).collect(),
    }
}

/// `getClienteId` -> `clienteId`; sigue la regla de JavaBeans (`getURL` -> `URL`).
fn property_name(method: &str) -> Option<String> {
    let rest = method.strip_prefix("get").or_else(|| method.strip_prefix("is"))?;
    let mut chars = rest.chars();
    let first = chars.next().filter(|c| c.is_uppercase())?;
    if chars.clone().next().is_some_and(char::is_uppercase) {
        return Some(rest.to_string());
    }
    Some(first.to_lowercase().chain(chars).collect())
}
