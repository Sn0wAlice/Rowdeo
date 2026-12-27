// What to suggest at a place of a MongoDB file, and which collection is named there. No editor
// here: this is tested alone.
// It reads the text just enough to know what is open around the cursor. The sidecar reads the
// statement for good when it runs.

import type { Catalog, Suggestion, Suggestions } from "./complete.ts";

interface Token {
  kind: "word" | "text" | "comment" | "other" | "symbol";
  /** With its quotes. */
  text: string;
  start: number;
  end: number;
  closed: boolean;
}

const words = (text: string): string[] => text.split(/\s+/);

const ON_DATABASE = words("getCollection getSiblingDB aggregate");
const ON_COLLECTION = words(
  "find findOne aggregate countDocuments estimatedDocumentCount distinct explain",
);
const WRITES = words("insertOne insertMany updateOne updateMany replaceOne deleteOne deleteMany");
const OPERATORS = words(
  "$set $unset $inc $mul $min $max $rename $currentDate $setOnInsert $push $addToSet $pull $pop",
);
const AFTER_FIND = words(
  "sort limit skip projection hint collation min max maxTimeMS comment allowDiskUse count explain",
);
const AFTER_AGGREGATE = words("hint collation maxTimeMS comment explain");
const VALUES = words(
  "ObjectId ISODate NumberLong NumberInt NumberDecimal Double UUID BinData Timestamp RegExp MinKey MaxKey true false null",
);
const LOGIC = words("$and $or $nor $expr $text $where $jsonSchema $comment");
const TESTS = words(
  "$eq $ne $gt $gte $lt $lte $in $nin $exists $type $regex $options $not $elemMatch $all $size $mod",
);
const STAGES = words(
  `$match $group $project $sort $limit $skip $unwind $lookup $set $addFields $unset $count $facet
  $bucket $bucketAuto $sortByCount $replaceRoot $replaceWith $sample $unionWith $graphLookup
  $setWindowFields $densify $fill $geoNear $redact $collStats $indexStats $documents $out $merge`,
);
const EXPRESSIONS = words(
  `$sum $avg $min $max $first $last $push $addToSet $count $cond $ifNull $switch $eq $ne $gt $gte
  $lt $lte $and $or $not $in $add $subtract $multiply $divide $mod $round $abs $ceil $floor $concat
  $toLower $toUpper $substrCP $split $trim $strLenCP $regexMatch $replaceAll $dateTrunc
  $dateToString $dateAdd $dateDiff $year $month $dayOfMonth $hour $arrayElemAt $size $filter $map
  $reduce $slice $isArray $mergeObjects $objectToArray $arrayToObject $getField $literal $type
  $toString $toInt $toLong $toDouble $toDecimal $toDate $toObjectId $convert`,
);
const OPTIONS: Record<string, string[]> = {
  $lookup: words("from localField foreignField let pipeline as"),
  $graphLookup: words("from startWith connectFromField connectToField as maxDepth depthField"),
  $unionWith: words("coll pipeline"),
  $unwind: words("path includeArrayIndex preserveNullAndEmptyArrays"),
};
/** Fields whose value is the name of a collection. */
const PLACES = new Set(["from", "coll"]);
const NESTED = new Set(["$and", "$or", "$nor"]);

function tokenize(text: string): Token[] {
  const parts = [
    String.raw`(?<comment>//[^\n]*|/\*[\s\S]*?(?:\*/|$))`,
    String.raw`(?<text>"(?:\\.|[^"\\\n])*(?:"|(?=\n)|$)|'(?:\\.|[^'\\\n])*(?:'|(?=\n)|$)|${"`"}(?:\\[\s\S]|[^${"`"}\\])*(?:${"`"}|$))`,
    String.raw`(?<other>/(?:\\.|\[(?:\\.|[^\]\\\n])*\]|[^/\\\n[])+/[a-z]*|\d[\p{L}\p{N}_.]*)`,
    String.raw`(?<word>[\p{L}_$][\p{L}\p{N}_$]*)`,
    String.raw`(?<symbol>\S)`,
  ];
  const tokens: Token[] = [];
  for (const match of text.matchAll(new RegExp(parts.join("|"), "gu"))) {
    const [whole] = match;
    const kinds = ["comment", "text", "other", "word", "symbol"] as const;
    const kind = kinds.find((name) => match.groups?.[name] !== undefined) ?? "symbol";
    const closed =
      kind === "text"
        ? whole.length > 1 && whole.endsWith(whole.charAt(0))
        : kind !== "comment" || whole.endsWith("*/");
    const { index: start } = match;
    tokens.push({ kind, text: whole, start, end: start + whole.length, closed });
  }
  return tokens;
}

/** Without its quotes. Escapes stay as they are: names that need them are not completed. */
const inside = ({ kind, text, closed }: Token): string =>
  kind === "text" ? text.slice(1, closed ? -1 : undefined) : text;

/** From the last `db` that starts a statement. */
function statementOf(tokens: Token[]): Token[] {
  const start = tokens.findLastIndex(({ kind, text }, i) => {
    const before = tokens[i - 1]?.text ?? "";
    return kind === "word" && text === "db" && ![".", ":", ","].includes(before);
  });
  const end = tokens.findLastIndex(({ text }) => text === ";");
  return start > end ? tokens.slice(start) : [];
}

interface Chain {
  database: string | undefined;
  collection: string | undefined;
  /** The calls after the collection, the last one first. */
  calls: string[];
}

/** What is open around the end of a statement, from the outside in. */
interface Open {
  bracket: string;
  /** The field or the call it is the value of. */
  owner: string;
  /** How many commas it holds so far. */
  commas: number;
}

function read(statement: Token[]): { chain: Chain; open: Open[] } {
  const chain: Chain = { database: undefined, collection: undefined, calls: [] };
  const names: string[] = [];
  const open: Open[] = [];
  statement.forEach((token, i) => {
    const [before, last] = [statement[i - 2], statement[i - 1]];
    if (token.kind === "symbol" && "([{".includes(token.text)) {
      const isField = last?.text === ":" && before !== undefined;
      const isCall = token.text === "(" && last?.kind === "word";
      open.push({
        bracket: token.text,
        owner: isField ? inside(before) : isCall ? last.text : "",
        commas: 0,
      });
      if (isCall && open.length === 1 && !ON_DATABASE.slice(0, 2).includes(last.text)) {
        // The name of a call is not one of a collection.
        if (names.at(-1) === last.text) {
          names.pop();
        }
        chain.calls.unshift(last.text);
      }
    } else if (token.kind === "symbol" && ")]}".includes(token.text)) {
      open.pop();
    } else if (token.text === ",") {
      const around = open.at(-1);
      if (around) {
        around.commas += 1;
      }
    } else if (open.length === 0 && token.kind === "word" && last?.text === ".") {
      // The one being typed after a dot is not known yet.
      if (chain.calls.length === 0 && !ON_DATABASE.slice(0, 2).includes(token.text)) {
        names.push(token.text);
      }
    } else if (open.length === 1 && token.kind === "text" && chain.calls.length === 0) {
      const [around] = open;
      if (around?.owner === "getSiblingDB") {
        chain.database = inside(token);
      } else if (around?.owner === "getCollection" || around?.bracket === "[") {
        names.push(inside(token));
      }
    }
  });
  chain.collection = names.length > 0 ? names.join(".") : undefined;
  return { chain, open };
}

const isPlain = (name: string): boolean => /^[A-Za-z_][A-Za-z0-9_]*$/.test(name);

/** Paths in the tree. Without a database, `db` is the one of the connection. */
function pathOf({ location }: Catalog, database?: string, collection?: string): string[] {
  const root = database === undefined ? location : [database];
  return collection === undefined ? root : [...root, collection];
}

export async function completeMongodb(
  text: string,
  at: number,
  catalog: Catalog,
): Promise<Suggestions> {
  const nothing: Suggestions = { start: at, end: at, items: [] };
  const all = tokenize(text);
  const current = all.find(
    ({ start, end, closed }) => start < at && (at < end || (at === end && !closed)),
  );
  if (current?.kind === "comment") {
    return nothing;
  }
  const typed =
    current?.kind === "text"
      ? current
      : all.find(({ kind, start, end }) => kind === "word" && start < at && at <= end);
  if (!typed && all.some(({ kind, start, end }) => kind === "other" && start < at && at <= end)) {
    return nothing;
  }
  const isText = typed?.kind === "text";
  const before = statementOf(
    all.filter((token) => token.kind !== "comment" && token !== typed && token.end <= at),
  );
  const start = typed?.start ?? at;
  // A quote just opened pairs with the next one of the line: only a name goes with it.
  const rest = isText ? /^[\p{L}\p{N}_$. -]*["'`]/u.exec(text.slice(at, typed.end)) : null;
  const reply = (items: Suggestion[]): Suggestions => ({
    start,
    end: at + (rest?.[0].length ?? 0),
    items,
  });
  const { chain, open } = read(before);
  const last = before.at(-1)?.text ?? "";
  if (open.length === 0 && last !== ".") {
    // A statement starts a line, or follows the end of another one.
    const starts = /(^|[\n;])\s*$/.test(text.slice(0, start));
    return isText || !starts ? nothing : reply([{ kind: "keyword", label: "db", insert: "db." }]);
  }
  const { children } = catalog;
  // The quote that the user chose.
  const mark = isText ? typed.text.charAt(0) : '"';
  const quoted = (name: string): string =>
    mark + name.replaceAll("\\", "\\\\").replaceAll(mark, `\\${mark}`) + mark;
  const named = (kind: Suggestion["kind"], names: string[], after = ""): Suggestion[] =>
    names.map((label) => ({
      kind,
      label,
      insert: isText ? quoted(label) : label + after,
    }));

  const databases = async (): Promise<Suggestion[]> =>
    named(
      "container",
      (await children([])).map(({ name }) => name),
    );
  const collections = async (alone: boolean): Promise<Suggestion[]> => {
    const nodes = await children(pathOf(catalog, chain.database));
    return nodes
      .filter(({ kind }) => kind === "table" || kind === "view")
      .map(({ kind, name }) => ({
        kind: kind === "view" ? "view" : "table",
        label: name,
        insert: !alone
          ? quoted(name)
          : // Those of the database itself come first in the shell.
            name.split(".").every(isPlain) && !ON_DATABASE.includes(name)
            ? name
            : `getCollection(${quoted(name)})`,
      }));
  };
  const fields = async (prefix = ""): Promise<Suggestion[]> => {
    if (chain.collection === undefined) {
      return [];
    }
    const nodes = await children(pathOf(catalog, chain.database, chain.collection));
    return nodes
      .filter(({ kind }) => kind === "column")
      .map(({ name, detail }) => ({
        kind: "column",
        label: prefix + name,
        insert: isText || prefix || !isPlain(name) ? quoted(prefix + name) : name,
        ...(detail !== null && { detail }),
      }));
  };

  const [outer] = open;
  const around = open.at(-1);
  if (!outer || !around) {
    const [call] = chain.calls;
    if (call !== undefined) {
      const next = chain.calls.includes("find")
        ? AFTER_FIND
        : chain.calls.includes("aggregate")
          ? AFTER_AGGREGATE
          : call === "explain"
            ? ON_COLLECTION.filter((name) => name !== "explain")
            : WRITES.includes(call)
              ? []
              : ["explain"];
      return reply(named("function", next, "("));
    }
    if (chain.collection !== undefined) {
      // `db.a.b` may be the collection `a.b`.
      const start = `${chain.collection}.`;
      const longer = (await collections(false)).filter(({ label }) => label.startsWith(start));
      const names = longer.map((one) => {
        const label = one.label.slice(start.length);
        return { ...one, label, insert: label };
      });
      return reply([
        ...named("function", [...ON_COLLECTION, ...WRITES], "("),
        ...names.filter(({ label }) => label.split(".").every(isPlain)),
      ]);
    }
    const own = chain.database === undefined ? ON_DATABASE : ["getCollection", "aggregate"];
    return reply([...(await collections(true)), ...named("function", own, "(")]);
  }

  if (chain.calls.length === 0) {
    if (!isText) {
      return nothing;
    }
    return reply(around.owner === "getSiblingDB" ? await databases() : await collections(false));
  }

  const [call = ""] = chain.calls;
  const inPipeline = call === "aggregate";
  const isKey = around.bracket === "{" && (last === "{" || last === ",");
  if (isKey) {
    const owners = open.map(({ owner }) => owner);
    // The stage that holds the cursor, if any.
    const stage = owners.findLast((owner) => STAGES.includes(owner) && owner !== "$facet") ?? "";
    const isFilter = inPipeline
      ? stage === "$match"
      : (call === "find" ||
          call === "findOne" ||
          call === "countDocuments" ||
          call === "distinct" ||
          /^(update|replace|delete)/.test(call)) &&
        outer.commas === (call === "distinct" ? 1 : 0);
    if (inPipeline && around.owner === "" && open.at(-2)?.bracket === "[") {
      const list = open.at(-2)?.owner ?? "";
      const holder = open.at(-3);
      const isStage = open.length === 3 || list === "pipeline" || holder?.owner === "$facet";
      if (isStage) {
        return reply(named("keyword", STAGES));
      }
    }
    if (owners.includes("$expr")) {
      return reply(named("function", EXPRESSIONS));
    }
    if (isFilter) {
      const list = open.at(-2);
      const isObject =
        around.owner === "" || around.owner === "$match" || around.owner === "$elemMatch";
      const isLogic = list?.bracket === "[" && NESTED.has(list.owner);
      if (isObject || isLogic) {
        return reply([...(await fields()), ...named("keyword", LOGIC)]);
      }
      return reply(named("keyword", TESTS));
    }
    if (inPipeline) {
      const options = OPTIONS[around.owner];
      if (options) {
        return reply(named("keyword", options));
      }
      return reply([...(await fields()), ...named("function", EXPRESSIONS)]);
    }
    if (call.startsWith("update") && outer.commas === 1) {
      const isOperator = open.length === 3 && around.owner.startsWith("$");
      return reply(
        open.length === 2 ? named("keyword", OPERATORS) : isOperator ? await fields() : [],
      );
    }
    const inList = call === "insertMany" && open.length === 3 && open[1]?.bracket === "[";
    const place = WRITES.includes(call) ? (call === "insertOne" ? 0 : 1) : outer.commas;
    const isDocument = open.length === 2 && outer.commas === place;
    return reply(isDocument || inList ? await fields() : []);
  }

  const owner = last === ":" ? inside(before.at(-2) ?? { ...nowhere }) : "";
  if (isText) {
    if (inPipeline && (PLACES.has(owner) || owner === "$unionWith")) {
      return reply(await collections(false));
    }
    if (call === "distinct" && around === outer && outer.commas === 0) {
      return reply(await fields());
    }
    if (inPipeline && (inside(typed).startsWith("$") || owner === "localField")) {
      return reply(await fields(owner === "localField" ? "" : "$"));
    }
    return nothing;
  }
  // A value.
  return last === ":" || last === "," || last === "[" || last === "("
    ? reply(named("function", VALUES))
    : nothing;
}

const nowhere: Token = { kind: "other", text: "", start: 0, end: 0, closed: true };

/** The path of the collection whose name is at `at`. */
export async function defineMongodb(
  text: string,
  at: number,
  catalog: Catalog,
): Promise<{ path: string[] } | undefined> {
  const all = tokenize(text).filter(({ kind }) => kind !== "comment");
  const index = all.findIndex(
    ({ kind, start, end }) => (kind === "word" || kind === "text") && start <= at && at <= end,
  );
  const token = all[index];
  if (!token) {
    return undefined;
  }
  const statement = statementOf(all.slice(0, index + 1));
  const { chain, open } = read(statement);
  const before = statement.at(-2)?.text;
  const holder = inside(statement.at(-3) ?? nowhere);
  const isPlace =
    token.kind === "text" &&
    chain.calls.length > 0 &&
    before === ":" &&
    (PLACES.has(holder) || holder === "$unionWith");
  const isCollection =
    chain.calls.length === 0 &&
    open.at(-1)?.owner !== "getSiblingDB" &&
    // In `db.a.b`, on any of the two.
    chain.collection !== undefined;
  if (!isPlace && !isCollection) {
    return undefined;
  }
  let name = isPlace ? inside(token) : (chain.collection ?? "");
  const nodes = await catalog.children(pathOf(catalog, chain.database));
  const has = (wanted: string): boolean =>
    nodes.some((node) => node.kind !== "database" && node.name === wanted);
  for (let next = index + 1; !isPlace && !has(name) && all[next]?.text === "."; next += 2) {
    name += `.${all[next + 1]?.text ?? ""}`;
  }
  return has(name) ? { path: pathOf(catalog, chain.database, name) } : undefined;
}
