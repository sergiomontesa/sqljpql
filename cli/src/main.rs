use clap::{Parser, Subcommand};
use std::{fs, io, process, io::Read};

use sqljpql_core::{Mapping, jpql_to_sql, sql_to_jpql};

#[derive(Parser)]
#[command(name = "sqljpql")]
#[command(about = "Conversor bidireccional SQL <-> JPQL", long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Convierte SQL a JPQL
    SqlToJpql {
        /// SQL a convertir (si no se provee, lee de stdin)
        #[arg(short = 'i', long = "input")]
        input: Option<String>,
        /// Archivo de mapeo JSON (opcional)
        #[arg(short = 'm', long = "mapping")]
        mapping: Option<String>,
    },
    /// Convierte JPQL a SQL
    JpqlToSql {
        /// JPQL a convertir (si no se provee, lee de stdin)
        #[arg(short = 'i', long = "input")]
        input: Option<String>,
        /// Archivo de mapeo JSON (opcional)
        #[arg(short = 'm', long = "mapping")]
        mapping: Option<String>,
    },
}

fn read_input(input: Option<String>) -> String {
    match input {
        Some(s) => s,
        None => {
            let mut buf = String::new();
            io::stdin()
                .read_to_string(&mut buf)
                .expect("Error leyendo de stdin");
            buf
        }
    }
}

fn load_mapping(path: Option<String>) -> Mapping {
    match path {
        Some(p) => {
            let data = fs::read_to_string(&p).expect(&format!("Error leyendo archivo de mapeo {}", p));
            serde_json::from_str(&data).expect("Error parseando JSON de mapeo")
        }
        None => Mapping::default(),
    }
}

fn main() {
    let cli = Cli::parse();
    match cli.command {
        Commands::SqlToJpql { input, mapping } => {
            let sql = read_input(input);
            let mapping = load_mapping(mapping);
            let result = sql_to_jpql(&sql, &mapping);
            match result {
                Ok(output) => println!("{}", output.text),
                Err(e) => {
                    eprintln!("Error: {}", e);
                    process::exit(1);
                }
            }
        }
        Commands::JpqlToSql { input, mapping } => {
            let jpql = read_input(input);
            let mapping = load_mapping(mapping);
            let result = jpql_to_sql(&jpql, &mapping);
            match result {
                Ok(output) => println!("{}", output.text),
                Err(e) => {
                    eprintln!("Error: {}", e);
                    process::exit(1);
                }
            }
        }
    }
}
