import assert from "node:assert/strict";
import { test } from "node:test";
import type { Design, DesignColumn, DesignPart, TableEditor } from "../src/messages.ts";
import {
  addable,
  draftOf,
  formOf,
  isChanged,
  nameOf,
  outcome,
  promise,
  withColumn,
  withDraft,
  withFix,
  withPart,
} from "../webview/designing.ts";

const column = (name: string): DesignColumn => ({
  name,
  typeName: "int",
  nullable: false,
  default: null,
  automatic: false,
  computed: null,
  other: null,
});
const part = (own: Partial<DesignPart>): DesignPart => ({
  kind: "index",
  name: "",
  columns: [],
  unique: false,
  method: "",
  to: [],
  others: [],
  onDelete: "",
  onUpdate: "",
  expression: "",
  fixed: null,
  ...own,
});
const on = (...names: string[]): DesignPart["columns"] =>
  names.map((name) => ({ name, descending: false }));

const path = ["shop", "staff"];
const design: Design = {
  columns: [column("id"), column("boss"), column("team")],
  parts: [
    part({ kind: "primary", columns: on("id") }),
    part({ kind: "foreign", columns: on("boss"), to: path, others: ["id"] }),
    part({ kind: "foreign", columns: on("team"), to: ["shop", "teams"], others: ["id"] }),
  ],
};
const editor: TableEditor = {
  columns: true,
  nullable: true,
  automatic: true,
  automaticLater: false,
  create: ["primary", "unique", "check", "index"],
  alter: ["index"],
  uniqueIndex: true,
  descending: true,
  methods: ["btree"],
  rules: [],
  types: ["integer"],
};

test("a form that nobody touched changes nothing", () => {
  const form = formOf(design, path);
  assert.equal(isChanged(form, design), false);
  assert.deepEqual(
    draftOf(form, design).columns.map(({ was }) => was),
    [0, 1, 2],
  );
});

test("a new name goes to the keys of the table, and not to those of the others", () => {
  const form = formOf(design, path);
  const [id] = form.columns;
  assert.ok(id);
  id.field.name = "number";
  const { parts } = draftOf(form, design);
  assert.deepEqual(parts[0]?.columns, on("number"));
  assert.deepEqual(parts[1]?.others, ["number"]);
  assert.deepEqual(parts[2]?.others, ["id"]);
  assert.equal(isChanged(form, design), true);
  // What was read did not move.
  assert.equal(design.columns[0]?.name, "id");
});

test("a key still names a column that is gone", () => {
  const form = formOf(design, path);
  form.columns.splice(1, 1);
  assert.deepEqual(draftOf(form, design).parts[1]?.columns, on("boss"));
  assert.equal(nameOf(form, 1), "");
});

test("adds columns and parts under keys of their own", () => {
  let form = withPart(withColumn(formOf(design, path), editor), "index", editor);
  form = withPart(form, "foreign", editor);
  const keys = [...form.columns, ...form.parts].map(({ key }) => key);
  assert.equal(new Set(keys).size, keys.length);
  const draft = draftOf(form, design);
  assert.equal(draft.columns.at(-1)?.was, null);
  assert.equal(draft.columns.at(-1)?.typeName, "integer");
  assert.equal(draft.parts.at(-2)?.method, "btree");
  // Nothing is chosen yet, and the driver says so.
  assert.deepEqual(draft.parts.at(-1)?.columns, on(""));
});

test("offers one primary key, and only what can still be added", () => {
  const form = formOf(design, path);
  assert.deepEqual(addable(form, editor, true), ["unique", "check", "index"]);
  assert.deepEqual(addable(form, editor, false), ["index"]);
  const ruled = formOf({ columns: [], parts: [part({ kind: "check" })] }, path);
  const documents: TableEditor = { ...editor, columns: false, alter: ["check", "index"] };
  assert.deepEqual(addable(ruled, documents, false), ["index"]);
});

test("says exactly what stayed after an error", () => {
  const ran = ["A", "B", "C"];
  const failed = { applied: 2, error: "No.", lost: false };
  assert.equal(outcome({ applied: 3, error: null, lost: false }, ran, false, "Done."), "Done.");
  assert.equal(
    outcome(failed, ran, false, ""),
    "No.\n2 of 3 statements ran before that, and what they did stays:\nA\nB",
  );
  const nothing = "No.\nNothing was done: everything is as it was.";
  assert.equal(outcome(failed, ran, true, ""), nothing);
  assert.equal(outcome({ ...failed, applied: 0 }, ran, false, ""), nothing);
  // Nobody knows: no promise is made.
  assert.equal(outcome({ ...failed, applied: 0, lost: true }, ran, true, ""), "No.");
  assert.match(promise(3, false), /^Not all or nothing: the 3 statements/);
});

test("a form can begin with a change to its indexes", () => {
  const index = part({ name: "x", columns: on("id") });
  const design = { columns: [column("id")], parts: [index] };
  const form = formOf(design, path);
  const without = withFix(form, { type: "drop", name: "x" }, editor);
  assert.deepEqual(without && draftOf(without, design).parts, []);
  assert.equal(withFix(form, { type: "drop", name: "y" }, editor), undefined);
  const more = withFix(form, { type: "add", name: "z", columns: ["id"] }, editor);
  assert.deepEqual(more && draftOf(more, design).parts[1], {
    was: null,
    ...part({ name: "z", method: "btree", columns: on("id") }),
  });
});

test("a draft fills the form, and comes out as it was", () => {
  const design = {
    columns: [column("id"), column("a"), column("b")],
    parts: [part({ name: "x", columns: on("a") })],
  };
  const draft = {
    columns: [
      { was: 0, ...column("id") },
      { was: 2, ...column("b"), typeName: "bigint" },
      { was: null, ...column("n") },
    ],
    parts: [
      { was: null, ...part({ name: "y", columns: on("b", "n") }) },
      { was: null, ...part({ kind: "foreign", columns: on("n"), to: path, others: ["id"] }) },
      { was: null, ...part({ kind: "foreign", columns: on("n"), to: ["o"], others: ["far"] }) },
    ],
  };
  const form = withDraft(formOf(design, path), draft);
  assert.deepEqual(
    form.columns.map(({ key }) => key),
    [0, 2, 4],
  );
  assert.deepEqual(draftOf(form, design), draft);
});
