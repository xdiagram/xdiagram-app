//! Migration files: what they name is history (or the schema's definition), not code that runs
//! against the table, so their usages are `migration`.

/// Folders that hold migrations in the common tools (Flyway, Liquibase, Prisma, Django, Alembic,
/// EF Core, Rails, Knex, TypeORM…).
const FOLDERS: [&str; 8] = ["migrations", "migration", "migrate", "changelog", "changelogs", "liquibase", "flyway", "alembic"];

/// Whether a file (path relative to the linked folder, `/`-separated) is a migration.
pub fn is_migration(rel: &str) -> bool {
    let lower = rel.to_ascii_lowercase();
    let mut parts: Vec<&str> = lower.split('/').collect();
    let file = parts.pop().unwrap_or_default();
    if parts.iter().any(|p| FOLDERS.contains(p)) {
        return true;
    }
    // Flyway: V1__init.sql, V2_1__add.sql, R__views.sql, U3__undo.sql.
    let flyway = file.ends_with(".sql")
        && file.contains("__")
        && (file.starts_with("r__") || (file.starts_with(['v', 'u']) && file[1..].split("__").next().is_some_and(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit() || c == '_' || c == '.'))));
    flyway || file.contains("changelog") || file.contains(".migration.")
}

#[cfg(test)]
mod tests {
    use super::is_migration;

    #[test]
    fn recognises_migrations() {
        for path in ["db/migrations/0001_init.py", "prisma/migrations/2024_x/migration.sql", "src/Migrations/2024_Init.cs", "sql/V2_1__add_users.sql", "R__views.sql", "db/changelog/master.xml", "src/db/1700000-AddUsers.migration.ts"] {
            assert!(is_migration(path), "{path}");
        }
        for path in ["src/users/service.ts", "schema.sql", "V2.sql", "docs/very__odd.sql", "app/models.py"] {
            assert!(!is_migration(path), "{path}");
        }
    }
}
