/** An identifier quoted for a SQL dialect: `name`, [name] or "name" (quotes inside doubled). */
export function quoteIdent(name: string, dialect: string): string {
  if (dialect === "mysql") return `\`${name.replace(/`/g, "``")}\``;
  if (dialect === "mssql") return `[${name.replace(/]/g, "]]")}]`;
  return `"${name.replace(/"/g, '""')}"`;
}
