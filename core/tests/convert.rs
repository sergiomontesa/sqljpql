use sqljpql_core::*;

fn mapping() -> Mapping {
    Mapping::from_toml(include_str!("../../mapping.toml")).unwrap()
}

/// Compara ignorando el formato.
fn flat(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn comas_a_join() {
    let o = implicit_to_joins(
        "SELECT p.id FROM pedidos p, clientes c WHERE p.cliente_id = c.id AND p.total > 10",
        None,
    )
    .unwrap();
    assert_eq!(flat(&o.text), "SELECT p.id FROM pedidos p JOIN clientes c ON p.cliente_id = c.id WHERE p.total > 10");
}

#[test]
fn outer_oracle_con_filtro_en_on() {
    let o = implicit_to_joins(
        "SELECT * FROM clientes c, pedidos p WHERE p.cliente_id(+) = c.id AND p.total(+) > 10",
        None,
    )
    .unwrap();
    assert_eq!(flat(&o.text), "SELECT * FROM clientes c LEFT JOIN pedidos p ON p.cliente_id = c.id AND p.total > 10");
}

#[test]
fn tabla_opcional_primero_en_from() {
    let o = implicit_to_joins("SELECT * FROM pedidos p, clientes c WHERE p.cliente_id(+) = c.id", None).unwrap();
    assert_eq!(flat(&o.text), "SELECT * FROM clientes c LEFT JOIN pedidos p ON p.cliente_id = c.id");
}

#[test]
fn sin_condicion_avisa() {
    let o = implicit_to_joins("SELECT * FROM a, b", None).unwrap();
    assert!(o.text.contains("CROSS JOIN"));
    assert_eq!(o.warnings.len(), 1);
}

#[test]
fn sql_a_jpql() {
    let o = sql_to_jpql(
        "SELECT p.id, c.nombre FROM pedidos p, clientes c WHERE p.cliente_id = c.id AND total > :min ORDER BY p.fecha DESC",
        &mapping(),
    )
    .unwrap();
    assert_eq!(
        flat(&o.text),
        "SELECT p.id, c.nombre FROM Pedido p JOIN p.cliente c WHERE p.total > :min ORDER BY p.fecha DESC"
    );
}

#[test]
fn sql_a_jpql_count_y_fk() {
    let o = sql_to_jpql("SELECT COUNT(*) FROM pedidos p WHERE p.cliente_id = ?", &mapping()).unwrap();
    assert_eq!(flat(&o.text), "SELECT COUNT(p) FROM Pedido p WHERE p.cliente.id = ?");
}

#[test]
fn jpql_a_sql() {
    let o = jpql_to_sql(
        "SELECT p FROM Pedido p LEFT JOIN FETCH p.cliente c WHERE c.nombre LIKE :n AND p.cliente.id = 1",
        &mapping(),
    )
    .unwrap();
    assert_eq!(
        flat(&o.text),
        "SELECT p.* FROM PEDIDOS p LEFT JOIN CLIENTES c ON c.ID = p.CLIENTE_ID WHERE c.NOMBRE LIKE :n AND p.CLIENTE_ID = 1"
    );
}

#[test]
fn rechaza_lo_que_no_sabe() {
    let m = mapping();
    assert!(sql_to_jpql("SELECT * FROM otra", &m).is_err());
    assert!(sql_to_jpql("SELECT p.id FROM pedidos p WHERE ROWNUM < 2", &m).is_err());
    assert!(implicit_to_joins("SELECT * FROM a, b WHERE a.x IN (SELECT y FROM c)", None).is_err());
}

#[test]
fn formatea_jpql_con_fetch_y_parametros() {
    let out = format("select p, p.order from Pedido p left join fetch p.cliente c where p.total between :a and :b and (c.nombre like ?1 or p.id > -1)").unwrap();
    assert_eq!(out, "SELECT p,\n  p.order\nFROM Pedido p\n  LEFT JOIN FETCH p.cliente c\nWHERE p.total BETWEEN :a AND :b\n  AND (c.nombre LIKE ?1 OR p.id > -1)");
}

#[test]
fn formatea_oracle_con_subconsulta_y_comentarios() {
    let out = format("select /*+ FIRST_ROWS */ count(*) from a, b where a.id = b.id(+) and a.x in (select y from c) -- fin").unwrap();
    assert_eq!(out, "SELECT /*+ FIRST_ROWS */ count(*)\nFROM a,\n  b\nWHERE a.id = b.id(+)\n  AND a.x IN (\n    SELECT y\n    FROM c\n  ) -- fin");
    // Idempotente.
    assert_eq!(format(&out).unwrap(), out);
}

#[test]
fn count_distinct_de_entidad_da_error() {
    assert!(jpql_to_sql("SELECT COUNT(DISTINCT p) FROM Pedido p", &mapping()).is_err());
}
