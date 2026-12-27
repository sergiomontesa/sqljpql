# sqljpql

Conversor SQL <-> JPQL, comas -> JOIN (incluido `(+)` de Oracle) y formateador.

    sudo apt install libxkbcommon-dev libxkbcommon-x11-dev   # solo Linux (Debian/Ubuntu)
    cargo test                                               # núcleo, sin dependencias gráficas
    cargo run --release -p sqljpql-app                       # aplicación

## Mapeo
"Cargar entidades…" lee la carpeta con los `.java` de Hibernate Tools y rellena el mapeo.
Revisa los avisos: lo que no se entiende se omite.

## Límites actuales
- Solo un SELECT: sin subconsultas, UNION ni WITH al convertir (formatear sí admite todo).
- Entidades: `@ManyToOne`, `@OneToOne`, `@OneToMany(mappedBy)` y `@EmbeddedId`.
  Sin `@ManyToMany`, herencia ni `@MappedSuperclass`.
- Sin RIGHT/FULL JOIN hacia JPQL; sin paginación ni ROWNUM.
- Convertir no conserva comentarios ni hints (formatear sí).
- `(+)`: revisa siempre el resultado comparando filas en la base de datos.
