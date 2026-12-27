use std::path::Path;

use sqljpql_core::*;

fn mapping() -> Mapping {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/entities");
    let (m, warnings) = load_dir(&dir).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    // Lo que ve la aplicación es el TOML: comprobamos la ida y vuelta.
    Mapping::from_toml(&m.to_toml().unwrap()).unwrap()
}

fn flat(o: Output) -> String {
    o.text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn clave_compuesta_y_fk() {
    let out = sql_to_jpql("SELECT l.numero, l.importe FROM lineas l WHERE l.pedido_id = :p", &mapping()).unwrap();
    assert_eq!(flat(out), "SELECT l.id.numero, l.importe FROM Lineas l WHERE l.id.pedidoId = :p");
    let back = jpql_to_sql("SELECT l.id.numero FROM Lineas l WHERE l.pedidos.id = 1", &mapping()).unwrap();
    assert_eq!(flat(back), "SELECT l.NUMERO FROM LINEAS l WHERE l.PEDIDO_ID = 1");
}

#[test]
fn coleccion_one_to_many() {
    let sql = "SELECT c.nombre FROM clientes c, pedidos p WHERE p.cliente_id(+) = c.id";
    let jpql = flat(sql_to_jpql(sql, &mapping()).unwrap());
    assert_eq!(jpql, "SELECT c.nombre FROM Clientes c LEFT JOIN c.pedidoses p");
    let back = flat(jpql_to_sql(&jpql, &mapping()).unwrap());
    assert_eq!(back, "SELECT c.NOMBRE FROM CLIENTES c LEFT JOIN PEDIDOS p ON p.CLIENTE_ID = c.ID");
}

#[test]
fn join_de_dos_columnas() {
    let sql = "SELECT e.id FROM envios e, lineas l WHERE e.ped = l.pedido_id AND e.lin = l.numero";
    let jpql = flat(sql_to_jpql(sql, &mapping()).unwrap());
    assert_eq!(jpql, "SELECT e.id FROM Envios e JOIN e.lineas l");
    let back = flat(jpql_to_sql(&jpql, &mapping()).unwrap());
    assert_eq!(back, "SELECT e.ID FROM ENVIOS e JOIN LINEAS l ON l.PEDIDO_ID = e.PED AND l.NUMERO = e.LIN");
    // Con media FK no se puede usar la relación: join de entidad y aviso.
    let partial = sql_to_jpql("SELECT e.id FROM envios e JOIN lineas l ON e.ped = l.pedido_id", &mapping()).unwrap();
    assert!(partial.text.contains("JOIN Lineas l"));
    assert_eq!(partial.warnings.len(), 1);
}

#[test]
fn herencia_se_omite_con_aviso() {
    let (m, w) = from_sources(&[
        "@Entity @Table(name=\"A\") class A { @Id @Column(name=\"ID\") private long id; }",
        "@Entity class B extends A {}",
    ])
    .unwrap();
    assert_eq!(m.entities.len(), 1);
    assert!(w.iter().any(|w| w.contains("herencia")));
}
