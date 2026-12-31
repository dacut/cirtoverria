//! `cva-admin`: looks after the catalog of a shared server.

use {
    cva_admin::{Arguments, Command, USAGE, arguments, run},
    cva_catalog_postgres::PostgresCatalog,
    std::{env, process::ExitCode},
};

/// The environment variable with the URL of the database.
const CATALOG: &str = "CVA_CATALOG";

async fn carry_out(arguments: Arguments) -> Result<String, String> {
    let Arguments { catalog, schema, dsql, command } = arguments;
    let url = catalog.or_else(|| env::var(CATALOG).ok());
    let url = url.ok_or(format!("where the catalog is, is missing: use --catalog or {CATALOG}"))?;
    let failed = |error| format!("{error}");
    let catalog = PostgresCatalog::connect_to(&url, &schema, dsql).await.map_err(failed)?;
    if command == Command::Tables {
        catalog.update_tables().await.map_err(failed)?;
        return Ok(format!("The tables in the schema {schema} are up to date."));
    }
    let not_ready = |error| format!("{error}\nMake or update the tables first: cva-admin tables");
    catalog.check().await.map_err(not_ready)?;
    run(&catalog, &command).await
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let line: Result<Vec<String>, _> = env::args_os().skip(1).map(|a| a.into_string()).collect();
    let line = line.map_err(|argument| format!("not Unicode: {}", argument.display()));
    let arguments = match line.and_then(|line| arguments(line.into_iter())) {
        Ok(Some(arguments)) => arguments,
        Ok(None) => {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            eprintln!("{error}\n\nFor how to use this: cva-admin --help");
            return ExitCode::from(2);
        }
    };
    match carry_out(arguments).await {
        Ok(done) => {
            println!("{done}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
