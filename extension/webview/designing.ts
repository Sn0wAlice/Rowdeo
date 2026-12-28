// What the form of a table holds, and what it says once it ran. Drawn by `design.ts`.

import type {
  Design,
  DesignColumn,
  DesignDraft,
  DesignPart,
  IndexFix,
  PartKind,
  Reshaped,
  TableEditor,
} from "../src/messages.ts";

/** A column of the form, by its key, so that it can change its name. Otherwise the name of one that
 * the form does not show. */
export type Ref = number | string;

export interface FormColumn {
  key: number;
  /** Its place in the table as it was read. */
  was: number | null;
  field: DesignColumn;
}

export interface FormPart {
  key: number;
  was: number | null;
  /** Its own columns are below. */
  part: DesignPart;
  columns: { ref: Ref; descending: boolean }[];
  others: Ref[];
}

export interface Form {
  /** Of the table. */
  path: string[];
  columns: FormColumn[];
  parts: FormPart[];
  /** Never used twice. */
  next: number;
}

export const isSame = (a: string[], b: string[]): boolean =>
  a.length === b.length && a.every((name, index) => name === b[index]);

export function formOf({ columns, parts }: Design, path: string[]): Form {
  const known = columns.map((field, key) => ({ key, was: key, field: { ...field } }));
  const ref = (name: string): Ref => known.find(({ field }) => field.name === name)?.key ?? name;
  return {
    path,
    columns: known,
    parts: parts.map((part, was) => ({
      key: known.length + was,
      was,
      part: { ...part },
      columns: part.columns.map(({ name, descending }) => ({ ref: ref(name), descending })),
      others: part.others.map((name) => (isSame(part.to, path) ? ref(name) : name)),
    })),
    next: known.length + parts.length,
  };
}

/** The name of a column now. Empty when it is gone, or not chosen yet. */
export function nameOf({ columns }: Form, ref: Ref): string {
  return typeof ref === "string" ? ref : (columns.find(({ key }) => key === ref)?.field.name ?? "");
}

/** A column that is gone keeps its place, so that the driver says which part misses it. */
export function draftOf(form: Form, original: Design): DesignDraft {
  const named = (ref: Ref): string =>
    nameOf(form, ref) || (typeof ref === "number" ? (original.columns[ref]?.name ?? "") : "");
  return {
    columns: form.columns.map(({ was, field }) => ({ was, ...field })),
    parts: form.parts.map(({ was, part, columns, others }) => ({
      was,
      ...part,
      columns: columns.map(({ ref, descending }) => ({ name: named(ref), descending })),
      others: others.map(named),
    })),
  };
}

export function isChanged(form: Form, original: Design): boolean {
  const before = draftOf(formOf(original, form.path), original);
  return JSON.stringify(draftOf(form, original)) !== JSON.stringify(before);
}

export function withColumn(form: Form, { types }: TableEditor): Form {
  const field: DesignColumn = {
    name: "",
    typeName: types[0] ?? "",
    nullable: true,
    default: null,
    automatic: false,
    computed: null,
    other: null,
  };
  const column = { key: form.next, was: null, field };
  return { ...form, columns: [...form.columns, column], next: form.next + 1 };
}

export function withPart(form: Form, kind: PartKind, { methods }: TableEditor): Form {
  const isCheck = kind === "check";
  const isForeign = kind === "foreign";
  const added: FormPart = {
    key: form.next,
    was: null,
    part: {
      kind,
      name: "",
      columns: [],
      unique: false,
      method: kind === "index" ? (methods[0] ?? "") : "",
      to: [],
      others: [],
      onDelete: "",
      onUpdate: "",
      expression: "",
      fixed: null,
    },
    columns: isCheck ? [] : [{ ref: "", descending: false }],
    others: isForeign ? [""] : [],
  };
  return { ...form, parts: [...form.parts, added], next: form.next + 1 };
}

/** The form without an index, or with a new one. Undefined when it is not there any more. */
export function withFix(form: Form, fix: IndexFix, editor: TableEditor): Form | undefined {
  if (fix.type === "drop") {
    const isIt = ({ part }: FormPart): boolean => part.kind === "index" && part.name === fix.name;
    const parts = form.parts.filter((own) => !isIt(own));
    return parts.length < form.parts.length ? { ...form, parts } : undefined;
  }
  const next = withPart(form, "index", editor);
  const added = next.parts.at(-1);
  if (added) {
    added.part.name = fix.name;
    added.columns = fix.columns.map((name) => ({
      ref: form.columns.find(({ field }) => field.name === name)?.key ?? name,
      descending: false,
    }));
  }
  return next;
}

/** The form as a draft of the same table. A column that stays keeps its key, which is its place. */
export function withDraft(form: Form, draft: DesignDraft): Form {
  let { next } = form;
  const columns = draft.columns.map(({ was, ...field }) => ({ key: was ?? next++, was, field }));
  const ref = (name: string): Ref => columns.find(({ field }) => field.name === name)?.key ?? name;
  const parts = draft.parts.map(({ was, ...part }) => ({
    key: next++,
    was,
    part,
    columns: part.columns.map(({ name, descending }) => ({ ref: ref(name), descending })),
    others: part.others.map((name) => (isSame(part.to, form.path) ? ref(name) : name)),
  }));
  return { ...form, columns, parts, next };
}

/** The kinds that can be added now: a table has one primary key, a collection one rule. */
export function addable(form: Form, editor: TableEditor, create: boolean): PartKind[] {
  const has = (kind: PartKind): boolean => form.parts.some(({ part }) => part.kind === kind);
  return (create ? editor.create : editor.alter).filter(
    (kind) => !has(kind) || !(kind === "primary" || (kind === "check" && !editor.columns)),
  );
}

export function kindName(kind: PartKind, { columns }: Pick<TableEditor, "columns">): string {
  switch (kind) {
    case "primary":
      return "Primary key";
    case "unique":
      return "Unique key";
    case "foreign":
      return "Foreign key";
    case "check":
      return columns ? "Check" : "Validation rule";
    case "index":
      return "Index";
  }
}

const statements = (count: number): string =>
  count === 1 ? "1 statement" : `${String(count)} statements`;

/** Before it runs: whether an error leaves the table half changed. */
export function promise(count: number, allOrNothing: boolean): string {
  if (allOrNothing) {
    return "All or nothing: after an error, everything is as it was.";
  }
  return `Not all or nothing: the ${statements(count)} run one after the other, and after an error, those already done stay.`;
}

/** What happened comes first, then what is there now. */
export function outcome(
  { applied, error, lost }: Reshaped,
  ran: string[],
  allOrNothing: boolean,
  success: string,
): string {
  if (error === null) {
    return success;
  }
  if (lost) {
    // The error says to look.
    return error;
  }
  if (allOrNothing || applied === 0) {
    return `${error}\nNothing was done: everything is as it was.`;
  }
  const done = ran.slice(0, applied).join("\n");
  return `${error}\n${String(applied)} of ${statements(ran.length)} ran before that, and what they did stays:\n${done}`;
}
