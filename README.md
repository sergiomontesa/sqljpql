# sqljpql Studio

Conversor bidireccional **SQL ↔ JPQL** para **Jakarta EE 10**, transformador de joins implícitos (`FROM a, b` y sintaxis `(+)` de Oracle) a `JOIN ... ON ...`, y formateador SQL/JPQL con interfaz de escritorio estilo VS Code escrita en Rust (`gpui-kit`).

---

## Características principales

- **Conversión SQL ↔ JPQL** (`sqljpql-core`):
  - Traduce tablas, columnas, claves primarias/compuestas (`@EmbeddedId`) y relaciones (`@ManyToOne`, `@OneToOne`, `@OneToMany`).
  - Convierte joins implícitos con comas y outer joins `(+)` de Oracle a `JOIN` / `LEFT JOIN`.
  - Formateador basado en tokens (`sqlparser`) que conserva comentarios, *hints*, `JOIN FETCH`, subconsultas y `UNION`.
- **Interfaz de escritorio** (`sqljpql-app`):
  - **Menús completos**: `File` (Nuevo Workspace, Abrir Workspace desde fichero, Añadir carpeta al Workspace, Salvar Workspace como, Abrir recientes, Importar/Exportar mapeo JSON, Salir), `Editar` (Deshacer, Rehacer, Cortar, Copiar, Pegar, Seleccionar todo, Buscar), `Consulta`, `Ver`, `Tema` y `Configuración`, `Ayuda` (Bienvenido, About).
  - **Explorador de Workspace**: agrupa entidades por proyecto, muestra columnas con icono de llave para Primary Key y su atributo JPQL, filtro en tiempo real, botón y menú contextual (clic derecho) para quitar proyectos, detección de entidades duplicadas con selector de proyecto por defecto (`★`), y carga asíncrona con indicador de progreso.
  - **Visor de código Java**: al seleccionar una entidad muestra su `.java` coloreado en el panel inferior y permite alternar con la clase `@EmbeddedId` si tiene PK compuesta.
  - **Editores SQL/JPQL**: coloreado de sintaxis (`tree-sitter-sql` / `tree-sitter-java`), layouts horizontal/vertical/enfoque, botón de intercambio entre paneles y formateo independiente de origen y resultado.
  - **Temas y configuración persistente**: VS Code Dark+, One Dark, Dracula, Nord, VS Code Light+, Solarized Light, selector de fuente, tamaño, números de línea y ajuste de línea.

---

## Requisitos y ejecución

### Linux (Debian/Ubuntu)
```bash
sudo apt install libxkbcommon-dev libxkbcommon-x11-dev
```

### Comandos principales
```bash
# Ejecutar tests del núcleo
cargo test

# Compilar y lanzar la aplicación en modo release
./sqljpql_run.sh          # Linux / macOS / MSYS2
```
En Windows también puedes hacer doble clic en `sqljpql_run.bat` o ejecutar:
```powershell
.\sqljpql_run.bat
```

---

## Límites actuales del conversor (`sqljpql-core`)

- La conversión admite **un único `SELECT`** (sin subconsultas, `UNION` ni `WITH`; el formateador sí los admite).
- Entidades soportadas: `@ManyToOne`, `@OneToOne`, `@OneToMany(mappedBy)` y `@EmbeddedId` (se omiten con aviso `@ManyToMany`, herencia y `@MappedSuperclass`).
- No convierte `RIGHT`/`FULL JOIN` hacia JPQL ni paginación/`ROWNUM`.
- La conversión no conserva comentarios ni *hints* (el formateador sí).
- `(+)` de Oracle: conviene revisar siempre el resultado comparando filas en base de datos.

---

## Distribución y GitHub Releases

Para generar instaladores y publicarlos en GitHub Releases (`.github/workflows/release.yml`) al crear un tag `v*.*.*`:
- **Windows**: `target\release\sqljpql-app.exe` (o instalador Inno Setup desde `distribucion_windows\sqljpql_setup.iss`).
- **Linux**: binario `target/release/sqljpql-app` empaquetado en `.tar.gz` junto a `distribucion_linux/install.sh`.
