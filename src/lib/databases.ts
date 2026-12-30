import type { DbKind, SavedDatabase } from "./types";

interface About {
  label: string;
  port: number;
  /** The program that runs on the server. */
  client: string;
  /** What the field for the database is called there. */
  database: string;
  example: string;
  /** The user of the server that may usually open it without a password of its own. */
  system: string;
  needsName: boolean;
  tls: boolean;
}

export const KINDS: Record<DbKind, About> = {
  mysql: { label: "MySQL", port: 3306, client: "mysql", database: "Database", example: "shop", system: "root", needsName: true, tls: false },
  postgres: { label: "PostgreSQL", port: 5432, client: "psql", database: "Database", example: "shop", system: "postgres", needsName: false, tls: false },
  mongodb: { label: "MongoDB", port: 27017, client: "mongosh", database: "Database", example: "shop", system: "root", needsName: true, tls: true },
  cassandra: { label: "Cassandra", port: 9042, client: "cqlsh", database: "Keyspace", example: "shop", system: "root", needsName: true, tls: true },
  redis: { label: "Redis", port: 6379, client: "redis-cli", database: "Database number", example: "0", system: "root", needsName: false, tls: true },
};

export const newDatabase = (hostId: string): SavedDatabase => ({
  id: "", hostId, name: "", kind: "mysql", host: "localhost", port: 0, username: "", database: "", authDatabase: "", tls: false, signIn: "password", runAs: "", container: "", hasSavedPassword: false,
});

/** Who opens what, in a few words: "MySQL as app". */
export function about(d: SavedDatabase): string {
  const who = d.signIn === "system" ? d.runAs : d.signIn === "password" ? d.username : "";
  return `${KINDS[d.kind].label}${who ? ` as ${who}` : ""}`;
}

/** Where it is, if that is not simply the server itself. */
export function whereabouts(d: SavedDatabase): string {
  if (d.container) return `in ${d.container}`;
  const port = d.port && d.port !== KINDS[d.kind].port ? `:${d.port}` : "";
  return d.host !== "localhost" || port ? `at ${d.host}${port}` : "";
}

/** A port on this Mac for a database there. Not the usual one, which a database on this Mac may be using. */
export function portHere(there: number, taken: number[]): number {
  let n = there <= 55_535 ? there + 10_000 : there;
  while (taken.includes(n)) n++;
  return n;
}
