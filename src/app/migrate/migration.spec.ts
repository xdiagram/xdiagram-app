import { isWidening, renderMigration } from "./alter-sql";
import { describeOp, diffModels } from "./diff";
import { compareDbml, migrationSql, parseSchemaModel } from "./migration";

const BEFORE = `
Enum status { active
  inactive }
Table users {
  id int [pk, increment]
  email varchar(100) [not null, unique]
  nick varchar(50)
  st status [default: 'active']
  legacy text
  Indexes {
    nick [name: "users_nick_idx"]
  }
}
Table orders {
  id int [pk]
  user_id int
  total numeric(10,2)
}
Table old_stuff { id int [pk] }
Ref orders_user_id_fkey: orders.user_id > users.id
`;

const AFTER = `
Enum status { active
  inactive
  banned }
Table users {
  id int [pk, increment]
  email varchar(255) [not null, unique]
  nick varchar(50) [not null]
  st status [default: 'inactive']
  created_at timestamptz [default: \`now()\`]
  Indexes {
    (email, st) [unique, name: "users_email_st_key"]
  }
}
Table orders {
  id int [pk]
  user_id int
  total numeric(10,2) [check: \`total >= 0\`]
}
Table invoices {
  id int [pk]
  order_id int [not null, unique]
  amount numeric(10,2) [not null, default: 0]
}
Ref orders_user_id_fkey: orders.user_id > users.id [delete: cascade]
Ref: orders.id - invoices.order_id
`;

const opts = { source: "postgres" as const, fromLabel: "the database", toLabel: "my DBML", now: new Date("2026-12-04T00:00:00Z") };

describe("schema model", () => {
  it("reads keys, defaults, enums, indexes and the foreign key side", async () => {
    const m = await parseSchemaModel(AFTER);
    const users = m.tables.find((t) => t.id === "public.users")!;
    expect(users.primaryKey).toEqual(["id"]);
    expect(users.columns.find((c) => c.name === "st")).toMatchObject({ enumRef: "public.status", default: { kind: "string", value: "inactive" } });
    expect(users.columns.find((c) => c.name === "created_at")!.default).toEqual({ kind: "expression", value: "now()" });
    expect(users.indexes).toEqual([{ name: "users_email_st_key", unique: true, type: null, columns: [{ kind: "column", value: "email" }, { kind: "column", value: "st" }] }]);
    // One-to-one: like @dbml/core's SQL export, the first endpoint is referenced, the second holds the key.
    const oneToOne = m.refs.find((r) => r.from.table === "public.invoices")!;
    expect(oneToOne.to).toEqual({ table: "public.orders", columns: ["id"] });
    expect(m.enums[0].values).toEqual(["active", "inactive", "banned"]);
  });

  it("reads a composite primary key and marks views", async () => {
    const m = await parseSchemaModel(`
      Table m { a int
        b int
        indexes { (a, b) [pk, name: "m_pk"] } }
      Table v { a int }
      Metadata Table v { kind: 'view' }`);
    expect(m.tables[0]).toMatchObject({ primaryKey: ["a", "b"], primaryKeyName: "m_pk", indexes: [] });
    expect(m.tables[1].kind).toBe("view");
  });
});

describe("schema diff", () => {
  it("lists what changed", async () => {
    const { diff } = await compareDbml(BEFORE, AFTER);
    const lines = diff.ops.map(describeOp);
    expect(lines).toEqual(
      expect.arrayContaining([
        "Add value 'banned' to enum public.status",
        "Change column public.users.email: type varchar(100) → varchar(255)",
        "Change column public.users.nick: NOT NULL",
        "Change column public.users.st: default active → inactive",
        "Drop column public.users.legacy",
        "Add column public.users.created_at (timestamptz)",
        "Drop index users_nick_idx on public.users(nick)",
        "Add index users_email_st_key on public.users(email, st)",
        "Add check on public.orders.total: total >= 0",
        "Drop table public.old_stuff",
        "Create table public.invoices",
        "Drop foreign key public.orders(user_id) → public.users(id)",
        "Add foreign key public.orders(user_id) → public.users(id)",
        "Add foreign key public.invoices(order_id) → public.orders(id)",
      ]),
    );
    expect(lines).toHaveLength(14);
  });

  it("finds nothing between identical schemas", async () => {
    const { diff } = await compareDbml(AFTER, AFTER);
    expect(diff.ops).toEqual([]);
    expect(renderMigration(diff, { from: await parseSchemaModel(AFTER), to: await parseSchemaModel(AFTER) }, { ...opts, target: "postgres" }).sql).toContain("-- No differences.");
  });

  it("hints at renames and leaves views out", async () => {
    const { diff } = await compareDbml(
      `Table a { id int [pk]
        customer_id int }
       Table v { x int }
       Metadata Table v { kind: 'view' }`,
      `Table a { id int [pk]
        client_id int }
       Table v { x int
         y int }
       Metadata Table v { kind: 'view' }`,
    );
    expect(diff.hints).toEqual(["a.client_id looks like a rename of a.customer_id: the script drops and adds it, losing its data"]);
    expect(diff.views).toEqual(["public.v changed"]);
    expect(diff.ops.every((o) => !("table" in o) || o.table.id !== "public.v")).toBe(true);
  });
});

describe("migration SQL", () => {
  it("writes PostgreSQL in a working order", async () => {
    const c = await compareDbml(BEFORE, AFTER);
    const { sql, warnings } = migrationSql(c, { ...opts, target: "postgres" });
    const at = (s: string) => {
      const i = sql.indexOf(s);
      expect(i, s).toBeGreaterThan(-1);
      return i;
    };
    const dropFk = at(`ALTER TABLE "orders" DROP CONSTRAINT "orders_user_id_fkey";`);
    const dropIdx = at(`DROP INDEX IF EXISTS "users_nick_idx";`);
    const enumValue = at(`ALTER TYPE "status" ADD VALUE 'banned';`);
    const type = at(`ALTER TABLE "users" ALTER COLUMN "email" TYPE varchar(255) USING "email"::varchar(255);`);
    at(`ALTER TABLE "users" ALTER COLUMN "nick" SET NOT NULL;`);
    at(`ALTER TABLE "users" ALTER COLUMN "st" SET DEFAULT 'inactive';`);
    const dropCol = at(`ALTER TABLE "users" DROP COLUMN "legacy";`);
    const dropTable = at(`DROP TABLE "old_stuff";`);
    const create = at(`CREATE TABLE "invoices" (\n  "id" int NOT NULL,\n  "order_id" int NOT NULL,\n  "amount" numeric(10,2) NOT NULL DEFAULT 0,\n  PRIMARY KEY ("id"),\n  UNIQUE ("order_id")\n);`);
    const addCol = at(`ALTER TABLE "users" ADD COLUMN "created_at" timestamptz DEFAULT now();`);
    const addIdx = at(`CREATE UNIQUE INDEX "users_email_st_key" ON "users" ("email", "st");`);
    at(`ALTER TABLE "orders" ADD CHECK (total >= 0);`);
    const addFk = at(`ALTER TABLE "orders" ADD CONSTRAINT "orders_user_id_fkey" FOREIGN KEY ("user_id") REFERENCES "users" ("id") ON DELETE CASCADE;`);
    at(`ALTER TABLE "invoices" ADD FOREIGN KEY ("order_id") REFERENCES "orders" ("id");`);
    expect(dropFk).toBeLessThan(dropIdx);
    expect(dropIdx).toBeLessThan(enumValue);
    expect(enumValue).toBeLessThan(type);
    expect(type).toBeLessThan(dropCol);
    expect(dropCol).toBeLessThan(dropTable);
    expect(dropTable).toBeLessThan(create);
    expect(create).toBeLessThan(addCol);
    expect(addCol).toBeLessThan(addIdx);
    expect(addIdx).toBeLessThan(addFk);
    // varchar(100) → varchar(255) only widens: no warning.
    expect(warnings.some((w) => w.startsWith("users.email"))).toBe(false);
    expect(warnings).toEqual(
      expect.arrayContaining([
        "users.nick: NOT NULL fails if the column holds NULLs",
        "Dropping users.legacy deletes its data",
        "Dropping table old_stuff deletes its data",
      ]),
    );
    expect(sql).toContain("-- ⚠ Dropping table old_stuff deletes its data\nDROP TABLE");
    expect(sql.startsWith("-- PostgreSQL migration from the database to my DBML, generated by xdiagram on 2026-12-04")).toBe(true);
  });

  it("warns about type changes that are not widenings", () => {
    expect(isWidening("varchar(100)", "varchar(255)", "postgres")).toBe(true);
    expect(isWidening("varchar(100)", "text", "postgres")).toBe(true);
    expect(isWidening("int4", "int8", "postgres")).toBe(true);
    expect(isWidening("numeric(10,2)", "numeric(12,3)", "postgres")).toBe(true);
    expect(isWidening("varchar(255)", "varchar(100)", "postgres")).toBe(false);
    expect(isWidening("bigint", "int", "postgres")).toBe(false);
    expect(isWidening("numeric(10,2)", "numeric(10,3)", "postgres")).toBe(false);
    expect(isWidening("text", "int", "postgres")).toBe(false);
  });

  it("writes MySQL: MODIFY COLUMN, inline enums, named key drops", async () => {
    const c = await compareDbml(BEFORE, AFTER);
    const { sql } = migrationSql(c, { ...opts, source: "mysql", target: "mysql" });
    expect(sql).toContain("ALTER TABLE `orders` DROP FOREIGN KEY `orders_user_id_fkey`;");
    expect(sql).toContain("DROP INDEX `users_nick_idx` ON `users`;");
    expect(sql).toContain("ALTER TABLE `users` MODIFY COLUMN `email` varchar(255) NOT NULL;");
    expect(sql).toContain("ALTER TABLE `users` MODIFY COLUMN `st` enum('active', 'inactive', 'banned') DEFAULT 'inactive';");
    expect(sql).not.toContain("CREATE TYPE");
    expect(sql).not.toContain("ALTER TYPE");
  });

  it("rewrites MySQL enum columns when only the enum changed", async () => {
    const c = await compareDbml(
      "Enum e { a\n b }\nTable t { id int [pk]\n v e [not null] }",
      "Enum e { a\n b\n c }\nTable t { id int [pk]\n v e [not null] }",
    );
    expect(migrationSql(c, { ...opts, target: "mysql" }).sql).toContain("ALTER TABLE `t` MODIFY COLUMN `v` enum('a', 'b', 'c') NOT NULL;");
  });

  it("writes SQL Server: ALTER COLUMN with nullability, defaults by lookup, enums as checks", async () => {
    const c = await compareDbml(BEFORE, AFTER);
    const { sql } = migrationSql(c, { ...opts, source: "mssql", target: "mssql" });
    expect(sql).toContain("ALTER TABLE [users] ALTER COLUMN [email] varchar(255) NOT NULL;");
    expect(sql).toContain("ALTER TABLE [users] ALTER COLUMN [nick] varchar(50) NOT NULL;");
    expect(sql).toContain("SELECT name FROM sys.default_constraints WHERE parent_object_id = OBJECT_ID(N'[users]')");
    expect(sql).toMatch(/IF @c\d+ IS NOT NULL EXEC\(N'ALTER TABLE \[users\] DROP CONSTRAINT ' \+ QUOTENAME\(@c\d+\)\);/);
    expect(sql).toContain("ALTER TABLE [users] ADD DEFAULT N'inactive' FOR [st];");
    expect(sql).toContain("ALTER TABLE [users] ADD [created_at] timestamptz NULL DEFAULT now();");
    expect(sql).toContain("Enum status gained 'banned': update the CHECK constraints of its columns by hand");
  });

  it("converts types and defaults from another dialect", async () => {
    const c = await compareDbml("Table t { id int [pk] }", "Table t { id int [pk]\n at timestamptz [default: `now()`]\n ok bool [default: true] }");
    const { sql } = migrationSql(c, { ...opts, source: "postgres", target: "mssql" });
    expect(sql).toContain("ALTER TABLE [t] ADD [at] datetimeoffset NULL DEFAULT");
    expect(sql).toContain("ALTER TABLE [t] ADD [ok] bit NULL DEFAULT 1;");
  });

  it("names schemas other than the default, and drops unnamed keys by their default name", async () => {
    const c = await compareDbml(
      "Table s.a { id int [pk]\n b_id int }\nTable s.b { id int [pk] }\nRef: s.a.b_id > s.b.id",
      "Table s.a { id int [pk]\n b_id int }\nTable s.b { id int [pk] }",
    );
    const { sql } = migrationSql(c, { ...opts, target: "postgres" });
    expect(sql).toContain(`ALTER TABLE "s"."a" DROP CONSTRAINT IF EXISTS "a_b_id_fkey";`);
    expect(sql).toContain("has no name in the DBML; the default name is assumed.");
  });
});
