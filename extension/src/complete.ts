// What to suggest at a place of a SQL file, and where the name at that place is defined. No editor
// here: this is tested alone.
// It reads the text just enough to know which tables a statement names. It never decides what may
// run.

import type { Node, Syntax } from "./messages.ts";

/** What is known of a database. */
export interface Catalog {
  syntax: Syntax;
  /** Path of the node where tables are looked for when they are named alone. */
  location: string[];
  /** Children of a node of the tree. Empty when they are not known. */
  children: (path: string[]) => Promise<Node[]>;
}

export interface Suggestion {
  kind: "column" | "table" | "view" | "container" | "alias" | "value" | "keyword" | "function";
  label: string;
  insert: string;
  /** The type of a column. */
  detail?: string;
  /** Where it comes from, when that is not obvious. */
  from?: string;
}

export interface Suggestions {
  /** What they replace. */
  start: number;
  end: number;
  items: Suggestion[];
}

interface Token {
  kind: "word" | "name" | "text" | "comment" | "number" | "symbol";
  /** Without its quotes for a name. */
  text: string;
  start: number;
  end: number;
  /** Its last quote is there. */
  closed: boolean;
}

/** A table that a statement reads or writes. */
interface Reference {
  path: string[];
  alias: string | undefined;
  /** Where its path starts, among the tokens. */
  first: number;
  /** Where its alias is, among the tokens. */
  aliasAt: number | undefined;
}

// Those after which a name is not an alias, and which need quotes as names.
const KEYWORDS = `ALL ALTER AND AS ASC BEGIN BETWEEN BY CASE CHECK COMMIT CONSTRAINT CREATE CROSS
  DEFAULT DELETE DESC DISTINCT DROP ELSE END EXCEPT EXISTS EXPLAIN FALSE FOREIGN FROM FULL GROUP
  HAVING IN INDEX INNER INSERT INTERSECT INTO IS JOIN KEY LEFT LIKE LIMIT NATURAL NOT NULL OFFSET
  ON OR ORDER OUTER OVER PARTITION PRIMARY REFERENCES RIGHT ROLLBACK SELECT SET TABLE THEN TRUE
  UNION UNIQUE UPDATE USING VALUES VIEW WHEN WHERE WITH`.split(/\s+/);
const FUNCTIONS = `ABS AVG CAST COALESCE CONCAT COUNT LENGTH LOWER MAX MIN NULLIF REPLACE ROUND
  ROW_NUMBER SUBSTRING SUM TRIM UPPER`.split(/\s+/);
const RESERVED = new Set(KEYWORDS);
/** Words of one database or another that also end the name of a table. */
const NOT_ALIASES = new Set(
  "ARRAY FETCH FINAL FOR FORCE FORMAT IGNORE LATERAL OPTION PIVOT PREWHERE QUALIFY RETURNING SAMPLE SETTINGS STRAIGHT_JOIN TABLESAMPLE UNPIVOT USE WINDOW".split(
    " ",
  ),
);
/** Other names that one server or another does not read without quotes. */
const QUOTED = new Set(
  `ANALYZE ANY BOTH CHANGE COLLATE COLUMN CONDITION CONVERT CURRENT_DATE CURRENT_TIME
  CURRENT_TIMESTAMP CURRENT_USER DATABASE DESCRIBE DIV DO EMPTY GRANT GROUPS INITIALLY INTERVAL KEYS
  KILL LAG LEAD LEADING LINES LOAD LOCALTIME LOCK MATCH MOD OPTION PLACING RANGE RANK READ RECURSIVE
  RELEASE RENAME REPEAT REPLACE REQUIRE REVOKE ROW ROWS SCHEMA SESSION_USER SHOW SIMILAR SOME SQL
  SYMMETRIC SYSTEM TO TRAILING TRIGGER UNLOCK USAGE USER VARIADIC VERBOSE WHILE WRITE XOR`.split(
    /\s+/,
  ),
);
/** Those that only SQL Server does not read. */
const BRACKETED = new Set(
  `ADD AUTHORIZATION BACKUP BREAK BROWSE BULK CASCADE CHECKPOINT CLOSE CLUSTERED COALESCE COMPUTE
  CONTAINS CONTAINSTABLE CONTINUE CURRENT CURSOR DBCC DEALLOCATE DECLARE DENY DISTRIBUTED DOUBLE
  ERRLVL ESCAPE EXEC EXECUTE EXIT EXTERNAL FILE FILLFACTOR FREETEXT FREETEXTTABLE FUNCTION GOTO
  HOLDLOCK IDENTITY IDENTITY_INSERT IDENTITYCOL IF LINENO MERGE NATIONAL NOCHECK NONCLUSTERED
  NULLIF OF OFF OFFSETS OPEN OPENDATASOURCE OPENQUERY OPENROWSET OPENXML PERCENT PIVOT PLAN PRINT
  PROC PROCEDURE PUBLIC RAISERROR READTEXT RECONFIGURE REPLICATION RESTORE RESTRICT RETURN REVERT
  ROWCOUNT ROWGUIDCOL RULE SAVE SEMANTICKEYPHRASETABLE SEMANTICSIMILARITYDETAILSTABLE
  SEMANTICSIMILARITYTABLE SETUSER SHUTDOWN STATISTICS SYSTEM_USER TEXTSIZE TOP TRAN TRANSACTION
  TRUNCATE TRY_CONVERT TSEQUAL UNPIVOT UPDATETEXT VARYING WAITFOR WRITETEXT`.split(/\s+/),
);
const BEFORE_TABLE = new Set(["FROM", "JOIN", "UPDATE", "INTO", "TABLE"]);
/** `UPDATE ONLY t`, `DROP TABLE IF EXISTS t`. */
const SKIPPED = new Set(["ONLY", "LATERAL", "IF", "NOT", "EXISTS"]);
const RELATIONS = new Set(["table", "view", "materializedView"]);

const same = (a: string, b: string): boolean => a.toLowerCase() === b.toLowerCase();
const is = (token: Token | undefined, ...texts: string[]): boolean =>
  token !== undefined &&
  (token.kind === "word" || token.kind === "symbol") &&
  texts.includes(token.text.toUpperCase());
const isName = (token: Token | undefined): token is Token =>
  token?.kind === "name" || token?.kind === "word";

/** What ends a name that `quote` starts. */
const closing = (quote: string): string => (quote === "[" ? "]" : quote);

export function tokenize(sql: string, syntax: Syntax): Token[] {
  const escape = syntax.backslashEscapes ? String.raw`\\[\s\S]|[^'\\]+` : "[^']+";
  const text = `'(?:${escape}|'')*(?<text>'|$)`;
  // Where names take `, " goes around texts.
  const quoted = (quote: string): string => {
    const [first, last] = quote === "[" ? ["\\[", "\\]"] : [quote, quote];
    return `${first}(?:[^${last}]+|${last}${last})*(?:${last}|$)`;
  };
  // Elsewhere, [ is for arrays.
  const names = ["`", '"', ...(syntax.quote === "[" ? ["["] : [])];
  const parts = [
    String.raw`(?<space>\s+)`,
    `(?<comment>--[^\\n]*${syntax.hashComments ? "|#[^\\n]*" : ""}|/\\*[\\s\\S]*?(?:\\*/|$))`,
    String.raw`(?<word>[\p{L}_][\p{L}\p{N}_$]*)`,
    String.raw`(?<number>\d[\p{L}\p{N}_.]*)`,
    text,
    `(?<name>${names.map(quoted).join("|")})`,
    String.raw`(?<dollar>\$(?<tag>\w*)\$[\s\S]*?(?:\$\k<tag>\$|$))`,
    `(?<symbol><>|!=|<=|>=|==|::|[\\s\\S])`,
  ];
  const tokens: Token[] = [];
  for (const match of sql.matchAll(new RegExp(parts.join("|"), "gu"))) {
    const { space, comment, word, number, name, dollar, symbol } = match.groups ?? {};
    const [whole] = match;
    const [start, end] = [match.index, match.index + whole.length];
    const add = (kind: Token["kind"], text = whole, closed = true): void => {
      tokens.push({ kind, text, start, end, closed });
    };
    if (space !== undefined) {
      continue;
    } else if (comment !== undefined) {
      add("comment", whole, whole.startsWith("/*") && whole.length > 3 && whole.endsWith("*/"));
    } else if (word !== undefined) {
      add("word");
    } else if (number !== undefined) {
      add("number");
    } else if (name !== undefined) {
      const quote = whole.charAt(0);
      const last = closing(quote);
      // Those inside go by two: an even number of them means that the last one is missing.
      const closed = whole.slice(1).split(last).length % 2 === 0;
      const inside = whole.slice(1, closed ? -1 : undefined).replaceAll(last + last, last);
      add(quote === '"' && syntax.quote === "`" ? "text" : "name", inside, closed);
    } else if (symbol !== undefined) {
      add("symbol");
    } else {
      add("text", whole, dollar !== undefined || match.groups?.text === "'");
    }
  }
  return tokens;
}

/** The statement around `at`. In SQL Server, `GO` alone on its line ends one too. */
function statementAt(sql: string, tokens: Token[], at: number, { quote }: Syntax): Token[] {
  const isGo = ({ start, end }: Token): boolean =>
    /(^|\n)[ \t]*$/.test(sql.slice(0, start)) &&
    /^[ \t]*(\d+[ \t]*)?(--|\r?\n|$)/.test(sql.slice(end));
  const isEnd = (token: Token): boolean =>
    is(token, ";") || (quote === "[" && is(token, "GO") && isGo(token));
  const start = tokens.findLastIndex((token) => isEnd(token) && token.end <= at) + 1;
  const length = tokens.slice(start).findIndex(isEnd);
  return tokens.slice(start, length < 0 ? undefined : start + length);
}

/** `a.b.c` from `index` on. */
function pathAt(tokens: Token[], index: number): string[] {
  const path: string[] = [];
  for (let at = index; isName(tokens[at]); at += 2) {
    path.push(tokens[at]?.text ?? "");
    if (!is(tokens[at + 1], ".")) {
      break;
    }
  }
  return path;
}

/** `a.b.c` that ends at `index`, included. */
function pathBefore(tokens: Token[], index: number): string[] {
  const path: string[] = [];
  for (let at = index; isName(tokens[at]); at -= 2) {
    path.unshift(tokens[at]?.text ?? "");
    if (!is(tokens[at - 1], ".")) {
      break;
    }
  }
  return path;
}

// ponytail: the tables of a subquery and those around it are not told apart. Follow the
// parentheses if the extra columns get in the way.
function references(tokens: Token[]): Reference[] {
  const found: Reference[] = [];
  tokens.forEach((token, index) => {
    if (token.kind !== "word" || !BEFORE_TABLE.has(token.text.toUpperCase())) {
      return;
    }
    for (let at = index + 1; ; at++) {
      while (tokens[at]?.kind === "word" && SKIPPED.has(tokens[at]?.text.toUpperCase() ?? "")) {
        at++;
      }
      const path = pathAt(tokens, at);
      const [first] = path;
      if (first === undefined || (tokens[at]?.kind === "word" && isKeyword(first))) {
        return;
      }
      const start = at;
      at += path.length * 2 - 1;
      if (is(tokens[at], "AS")) {
        at++;
      }
      const next = tokens[at];
      const named = isName(next) && (next.kind === "name" || !isKeyword(next.text));
      found.push({
        path,
        alias: named ? next.text : undefined,
        first: start,
        aliasAt: named ? at : undefined,
      });
      if (named) {
        at++;
      }
      if (!is(tokens[at], ",") || !is(token, "FROM")) {
        return;
      }
    }
  });
  return found;
}

const isKeyword = (word: string): boolean =>
  RESERVED.has(word.toUpperCase()) || NOT_ALIASES.has(word.toUpperCase());

/** Names given by `WITH a AS (...), b AS (...)`. */
function named(tokens: Token[]): Token[] {
  if (!is(tokens[0], "WITH")) {
    return [];
  }
  return tokens.filter((token, i) => {
    const [as, next] = [tokens[i + 1], tokens[i + 2]];
    return isName(token) && is(as, "AS") && is(next, "(", "MATERIALIZED", "NOT");
  });
}

/** A table is expected after `before`. */
function wantsTable(before: Token[]): boolean {
  let at = before.length - 1;
  while (before[at]?.kind === "word" && SKIPPED.has(before[at]?.text.toUpperCase() ?? "")) {
    at--;
  }
  const last = before[at];
  if (last?.kind === "word" && BEFORE_TABLE.has(last.text.toUpperCase())) {
    return true;
  }
  if (!is(last, ",")) {
    return false;
  }
  // `FROM a, b x, `: only names since FROM.
  const start = before.findLastIndex(
    (token) => token.kind === "word" && !is(token, "AS") && isKeyword(token.text),
  );
  return (
    is(before[start], "FROM") &&
    before.slice(start + 1).every((token) => isName(token) || is(token, ",", "."))
  );
}

/** The column that `before` compares with what comes next: `a.b =`, `b IN ('x',`. */
function compared(before: Token[]): string[] {
  let at = before.length - 1;
  if (is(before[at], "=", "==", "<>", "!=")) {
    return pathBefore(before, at - 1);
  }
  while (before[at]?.kind === "text" || is(before[at], ",")) {
    at--;
  }
  if (!is(before[at], "(") || !is(before[at - 1], "IN")) {
    return [];
  }
  return pathBefore(before, is(before[at - 2], "NOT") ? at - 3 : at - 2);
}

/** Values of an enum, from its type: `enum('a', 'b')`, `Nullable(Enum8('a' = 1))`. */
export function enumValues(type: string, syntax: Syntax): string[] {
  const start = /\benum\d*\s*\(/i.exec(type);
  if (!start) {
    return [];
  }
  return tokenize(type.slice(start.index), syntax)
    .filter(({ kind }) => kind === "text")
    .map(({ text }) => {
      const inside = text.slice(1, -1).replaceAll("''", "'");
      return syntax.backslashEscapes ? inside.replace(/\\(.)/gs, "$1") : inside;
    });
}

function quoteText(text: string, { backslashEscapes }: Syntax): string {
  const escaped = backslashEscapes ? text.replaceAll("\\", "\\\\") : text;
  return `'${escaped.replaceAll("'", "''")}'`;
}

const find = (nodes: Node[], name: string): Node | undefined =>
  nodes.find((node) => node.name === name) ?? nodes.find((node) => same(node.name, name));

/** The tables that can be named alone, what holds the others, and how to find any of them. */
async function places({ location, children }: Catalog): Promise<{
  tables: Node[];
  containers: Node[];
  /** Other databases, whose tables need their three names. */
  databases: Node[];
  /** Path of the schema or the database that a name leads to. */
  enter: (path: string[]) => Promise<string[] | undefined>;
  locate: (path: string[]) => Promise<string[] | undefined>;
}> {
  // Schemas or databases are next to the place where tables are looked for, or right there when
  // none was chosen.
  const here = await children(location);
  const tables = here.filter(({ kind }) => RELATIONS.has(kind));
  const isContainer = ({ kind }: Node): boolean => kind === "database" || kind === "schema";
  const root = here.some(isContainer) ? location : location.slice(0, -1);
  const containers =
    location.length === 0 && tables.length > 0 ? [] : (await children(root)).filter(isContainer);
  // Where there are schemas, a query may also name what is in the other databases.
  const databases =
    root.length > 0
      ? (await children([])).filter(({ kind, name }) => kind === "database" && name !== root[0])
      : [];

  const enter = async (path: string[]): Promise<string[] | undefined> => {
    const [last = "", first] = [path.at(-1), path.at(-2)];
    const other = find(databases, first ?? last);
    if (first !== undefined && other) {
      const schema = find(await children([other.name]), last);
      return schema && [other.name, schema.name];
    }
    const own = find(containers, last);
    return own ? [...root, own.name] : other && first === undefined ? [other.name] : undefined;
  };

  /** Path of a table in the tree, from the way it is written. */
  const locate = async (path: string[]): Promise<string[] | undefined> => {
    const name = path.at(-1) ?? "";
    // The database may be written too, where there are schemas.
    const [parent, extra] = [path.at(-2), path.at(-3)];
    if (extra !== undefined && !same(extra, root.at(-1) ?? "") && !find(databases, extra)) {
      return undefined;
    }
    if (parent === undefined) {
      const table = find(tables, name);
      return table && [...location, table.name];
    }
    const inside = await enter(extra === undefined ? [parent] : [extra, parent]);
    const table = inside && find(await children(inside), name);
    return table && [...inside, table.name];
  };
  return { tables, containers, databases, enter, locate };
}

export async function complete(sql: string, at: number, catalog: Catalog): Promise<Suggestions> {
  const { syntax, children } = catalog;
  const tokens = tokenize(sql, syntax);
  const nothing = { start: at, end: at, items: [] };
  // What is not closed goes on to the end of the file, or of the line for `--`.
  const inside = tokens.find(
    (token) => token.start < at && (at < token.end || (at === token.end && !token.closed)),
  );
  if (inside?.kind === "comment") {
    return nothing;
  }
  // What is being typed. Right after a word, it is still that word.
  const typed =
    inside?.kind === "text"
      ? inside
      : tokens.find((token) => isName(token) && token.start < at && at <= token.end);
  const statement = statementAt(sql, tokens, at, syntax).filter(({ kind }) => kind !== "comment");
  const others = statement.filter((token) => token !== typed);
  const before = others.filter(({ end }) => end <= at);
  const start = typed?.start ?? at;
  // A quote just opened pairs with the next one of the file: replacing up to there would eat code.
  const rest = sql.slice(at, typed?.end);
  const end =
    typed?.kind !== "word" && /^[\p{L}\p{N}_$-]*['"`\]]$/u.test(rest) ? at + rest.length : at;

  const quote = (name: string): string => {
    const plain = syntax.foldsCase ? /^[a-z_][a-z0-9_]*$/ : /^[A-Za-z_][A-Za-z0-9_]*$/;
    const last = closing(syntax.quote);
    return plain.test(name) &&
      !isKeyword(name) &&
      !QUOTED.has(name.toUpperCase()) &&
      !(syntax.quote === "[" && BRACKETED.has(name.toUpperCase())) &&
      typed?.kind !== "name"
      ? name
      : syntax.quote + name.replaceAll(last, last + last) + last;
  };

  const { tables, containers, databases, enter, locate } = await places(catalog);
  const withs = named(others).map(({ text }) => text);
  const columnsOf = async (path: string[]): Promise<Node[]> => {
    if (path.length === 1 && withs.some((name) => same(name, path[0] ?? ""))) {
      return [];
    }
    const table = await locate(path);
    return table ? children(table) : [];
  };
  const used = references(others);
  const nameOf = ({ path, alias }: Reference): string => alias ?? path.at(-1) ?? "";

  const column = (node: Node, prefix = "", from = ""): Suggestion => ({
    kind: "column",
    label: prefix + node.name,
    insert: (prefix && `${quote(prefix.slice(0, -1))}.`) + quote(node.name),
    ...(node.detail !== null && { detail: node.detail }),
    ...(from !== "" && { from }),
  });
  const relation = ({ kind, name }: Node): Suggestion => ({
    kind: kind === "table" ? "table" : "view",
    label: name,
    insert: quote(name),
  });
  const container = ({ name }: Node): Suggestion => ({
    kind: "container",
    label: name,
    insert: `${quote(name)}.`,
  });
  const reply = (items: Suggestion[]): Suggestions => ({ start, end, items });

  // The values of an enum, after a comparison.
  const against = compared(before);
  if (against.length > 0) {
    const name = against.at(-1) ?? "";
    const owner = against.slice(0, -1);
    const among = used.filter((one) => owner.length === 0 || same(nameOf(one), owner.at(-1) ?? ""));
    const known = await Promise.all(among.map(({ path }) => columnsOf(path)));
    const type = known.map((nodes) => find(nodes, name)?.detail).find(Boolean) ?? "";
    const values = enumValues(type, syntax);
    if (values.length > 0) {
      const items = values.map((value) => ({
        kind: "value" as const,
        label: value,
        insert: quoteText(value, syntax),
        from: name,
      }));
      return reply(items);
    }
  }
  if (typed?.kind === "text") {
    return nothing;
  }

  const forTable = wantsTable(before.slice(0, tableStart(before)));
  if (is(before.at(-1), ".")) {
    const owner = pathBefore(before, before.length - 2);
    const [only = ""] = owner;
    const reference = used.find((one) => same(nameOf(one), only));
    if (owner.length === 1 && reference && !forTable) {
      const nodes = await columnsOf(reference.path);
      if (nodes.length > 0) {
        return reply(nodes.map((node) => column(node)));
      }
    }
    const inside = owner.length <= 2 ? await enter(owner) : undefined;
    if (inside) {
      const nodes = await children(inside);
      const schemas = nodes.filter(({ kind }) => kind === "schema").map(container);
      return reply([...nodes.filter(({ kind }) => RELATIONS.has(kind)).map(relation), ...schemas]);
    }
    return reply(forTable ? [] : (await columnsOf(owner)).map((node) => column(node)));
  }
  // `1.` or `a.*`, and what follows a number.
  if (tokens.some(({ kind, end }) => kind === "number" && end === at)) {
    return nothing;
  }

  if (forTable) {
    const common = withs.map((name) => ({
      kind: "alias" as const,
      label: name,
      insert: quote(name),
    }));
    return reply([
      ...common,
      ...tables.map(relation),
      ...[...containers, ...databases].map(container),
    ]);
  }

  const known = await Promise.all(used.map(({ path }) => columnsOf(path)));
  const times = new Map<string, number>();
  for (const { name } of known.flat()) {
    times.set(name, (times.get(name) ?? 0) + 1);
  }
  const columns = used.flatMap((one, index) =>
    (known[index] ?? []).map((node) => {
      // In several tables: the server would not know which one.
      const shared = (times.get(node.name) ?? 0) > 1;
      return column(node, shared ? `${nameOf(one)}.` : "", one.path.at(-1));
    }),
  );
  if (typed?.kind === "name") {
    return reply([...columns, ...tables.map(relation)]);
  }
  const aliases = used.map((one) => ({
    kind: "alias" as const,
    label: nameOf(one),
    insert: `${quote(nameOf(one))}.`,
  }));
  // As the user writes them.
  const small = typed !== undefined && typed.text === typed.text.toLowerCase();
  const word = (text: string): string => (small ? text.toLowerCase() : text);
  const words = KEYWORDS.map((text) => ({
    kind: "keyword" as const,
    label: word(text),
    insert: word(text),
  }));
  const functions = FUNCTIONS.map((text) => ({
    kind: "function" as const,
    label: word(text),
    insert: word(text),
  }));
  return reply([...columns, ...unique(aliases), ...functions, ...words]);
}

/** Where the path that ends `before` with a dot starts; its end without one. */
function tableStart(before: Token[]): number {
  let at = before.length;
  while (is(before[at - 1], ".") && isName(before[at - 2])) {
    at -= 2;
  }
  return at;
}

const unique = (items: Suggestion[]): Suggestion[] =>
  items.filter(({ label }, i) => items.findIndex((item) => item.label === label) === i);

/** Where a name is defined: in the file, or a table of the tree. */
export type Definition = { start: number; end: number } | { path: string[] };

/** What each token is in, from the outside in: parentheses, and sides of a UNION. */
function scopes(tokens: Token[]): number[][] {
  let around = [-1];
  return tokens.map((token, index) => {
    if (is(token, ")") && around.length > 1) {
      around = around.slice(0, -1);
    }
    const mine = around;
    if (is(token, "(")) {
      around = [...around, index];
    } else if (is(token, "UNION", "EXCEPT", "INTERSECT", "MINUS")) {
      // Elsewhere, EXCEPT leaves columns out: `* EXCEPT (a)`.
      const next = tokens.slice(index + 1).find((one) => !is(one, "ALL", "DISTINCT", "("));
      if (is(next, "SELECT", "WITH", "VALUES")) {
        around = [...around.slice(0, -1), index];
      }
    }
    return mine;
  });
}

/** Where the name at `at` is defined: the alias, the `WITH` or the table. Not for columns. */
export async function define(
  sql: string,
  at: number,
  catalog: Catalog,
): Promise<Definition | undefined> {
  const { syntax } = catalog;
  const statement = statementAt(sql, tokenize(sql, syntax), at, syntax);
  const tokens = statement.filter(({ kind }) => kind !== "comment");
  const index = tokens.findIndex(
    (token) => isName(token) && token.start <= at && at <= token.end && token.closed,
  );
  const token = tokens[index];
  if (!token) {
    return undefined;
  }
  const inFile = ({ start, end }: Token): Definition => ({ start, end });
  const table = async (path: string[]): Promise<Definition | undefined> => {
    const [only = ""] = path;
    const common = path.length === 1 && named(tokens).find(({ text }) => same(text, only));
    if (common) {
      return inFile(common);
    }
    const found = await (await places(catalog)).locate(path);
    return found && { path: found };
  };

  const used = references(tokens);
  const path = pathBefore(tokens, index);
  const first = index - (path.length - 1) * 2;
  const isLast = !is(tokens[index + 1], ".");
  const isReference = used.some((one) => one.first === first);
  if (isReference || is(tokens[first - 1], "REFERENCES", "VIEW")) {
    const found = isLast ? await table(path) : undefined;
    // `UPDATE u SET ... FROM users u`: an alias may stand where a table does.
    if (found || path.length > 1) {
      return found;
    }
  }
  if (path.length === 1) {
    const around = scopes(tokens);
    const mine = around[index] ?? [];
    const visible = used.flatMap(({ alias, aliasAt }) => {
      const declared = tokens[aliasAt ?? -1];
      const scope = around[aliasAt ?? -1] ?? [];
      const seen = scope.every((one, depth) => one === mine[depth]);
      return declared && alias !== undefined && same(alias, token.text) && seen
        ? [{ declared, depth: scope.length }]
        : [];
    });
    const [nearest] = visible.sort((a, b) => b.depth - a.depth);
    if (nearest) {
      return inFile(nearest.declared);
    }
  }
  // `users.id`, `shop.orders.id`: the table goes by its own name.
  const owner = used.find(({ path: whole, alias }) => {
    const end = whole.slice(-path.length);
    return (
      alias === undefined &&
      end.length === path.length &&
      end.every((name, i) => same(name, path[i] ?? ""))
    );
  });
  return owner && !isLast ? table(owner.path) : undefined;
}
