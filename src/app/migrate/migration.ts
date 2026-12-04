/** DBML texts → schema models → diff → migration script. */
import { loadDbmlCore } from "../core/dbml";
import { stripRecords } from "../export/sql-ddl";
import { renderMigration, type Migration, type MigrationOptions } from "./alter-sql";
import { diffModels, type SchemaDiff } from "./diff";
import { buildSchemaModel, type NormalizedDatabase, type SchemaModel } from "./schema-model";

/** The model of a DBML text; throws when it does not parse. */
export async function parseSchemaModel(dbml: string): Promise<SchemaModel> {
  const { Parser } = await loadDbmlCore();
  const db = new Parser().parse(stripRecords(dbml), "dbmlv2");
  return buildSchemaModel(db.normalize() as unknown as NormalizedDatabase);
}

export interface Comparison {
  from: SchemaModel;
  to: SchemaModel;
  diff: SchemaDiff;
}

export async function compareDbml(from: string, to: string): Promise<Comparison> {
  const parse = async (text: string, side: string) => {
    try {
      return await parseSchemaModel(text);
    } catch {
      throw new Error(`The ${side} schema has DBML errors; fix them first.`);
    }
  };
  const [a, b] = await Promise.all([parse(from, "“From”"), parse(to, "“To”")]);
  return { from: a, to: b, diff: diffModels(a, b) };
}

export function migrationSql(c: Comparison, opts: MigrationOptions): Migration {
  return renderMigration(c.diff, { from: c.from, to: c.to }, opts);
}
